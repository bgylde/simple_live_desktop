//! 普通列表按滚动窗口查开播。筛选在播时只保存每批的命中位，不长期持有所有头像和房间。
use super::super::*;
use super::probe::{Key, Pool, Reply, Status};
use crate::actions::Action;
use gpui::{Div, div};
use simple_live_sites::{AccountHub, AccountSession, SiteId};
use simple_live_store::{LibraryPage, Room};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

const CACHE_SIZE: usize = (WINDOW_BATCHES + 1) * LIBRARY_PAGE_SIZE;
const CACHE_TTL: Duration = Duration::from_secs(90);
// 超过 CACHE_TTL 后会重新查询，期间及查询失败时继续显示上次确认的状态，直至此时限。
const KNOWN_TTL: Duration = Duration::from_secs(30 * 60);
// 60 条按 250ms 间隔发起通常需要至少 15 秒。单个站点慢响应不能无限拖住排序。
const BATCH_TIMEOUT: Duration = Duration::from_secs(30);
type Rows = Vec<(Room, Option<String>)>;

fn eligible(page: &Page, offline: bool, covered: bool) -> bool {
    *page == Page::Favorites && !offline && !covered
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Command {
    Live,
    NextBatch,
    Stop,
    All,
    TogglePreview,
}

struct Scan {
    back: u32,
    total: usize,
    version: u64,
    checked: usize,
    unknown: usize,
    hits: usize,
    masks: Vec<u64>,
}

impl Scan {
    fn new(back: u32, total: usize, version: u64) -> Self {
        Self {
            back,
            total,
            version,
            checked: 0,
            unknown: 0,
            hits: 0,
            masks: Vec::new(),
        }
    }

    fn next(&self) -> Option<u32> {
        (self.checked < self.total).then_some((self.checked / LIBRARY_PAGE_SIZE) as u32 + 1)
    }

    fn progress(&self) -> String {
        let mut text = format!("已查 {}/{}", self.checked, self.total);
        if self.unknown > 0 {
            text.push_str(&format!(" · {} 个状态未知", self.unknown));
        }
        text
    }

    fn accepts(&self, page: &LibraryPage) -> bool {
        Some(page.number) == self.next()
            && page.total == self.total
            && page.favorite_version == Some(self.version)
    }

    fn append(&mut self, rows: Rows, labels: &[Status]) {
        const { assert!(LIBRARY_PAGE_SIZE <= u64::BITS as usize) };
        // 每检查 60 间仅保留 8 字节命中位图。取消时不提交未完成的批次。
        self.checked += rows.len();
        let mut mask = 0;
        for (i, status) in labels.iter().enumerate() {
            match status {
                Status::Live => {
                    mask |= 1u64 << i;
                    self.hits += 1;
                }
                Status::Unknown | Status::Pending => self.unknown += 1,
                Status::Offline => {}
            }
        }
        self.masks.push(mask);
    }

    fn window(&self, number: u32, batches: usize) -> Matches {
        let number = number.min(
            (self
                .hits
                .div_ceil(LIBRARY_PAGE_SIZE)
                .saturating_sub(batches)
                + 1) as u32,
        );
        let start = (number as usize - 1) * LIBRARY_PAGE_SIZE;
        let mut skip = start;
        let mut offsets = Vec::new();
        for (batch, mask) in self.masks.iter().enumerate() {
            let count = mask.count_ones() as usize;
            if skip >= count {
                skip -= count;
                continue;
            }
            let mut bits = *mask;
            while bits != 0 && offsets.len() < batches * LIBRARY_PAGE_SIZE {
                if skip == 0 {
                    offsets.push(batch * LIBRARY_PAGE_SIZE + bits.trailing_zeros() as usize);
                } else {
                    skip -= 1;
                }
                bits &= bits - 1;
            }
            if offsets.len() == batches * LIBRARY_PAGE_SIZE {
                break;
            }
        }
        Matches {
            version: self.version,
            number,
            total: self.hits,
            offsets,
        }
    }
}

pub(crate) struct Matches {
    version: u64,
    number: u32,
    total: usize,
    offsets: Vec<usize>,
}

impl Matches {
    pub(crate) fn read(self, db: Database, stop: &AtomicBool) -> Result<Entries, String> {
        let db = db.lock().map_err(|_| "本地数据库不可用")?;
        let valid =
            || !stop.load(Ordering::Acquire) && db.favorite_version().ok() == Some(self.version);
        if !valid() {
            return Err("关注已变化".into());
        }
        let mut rows = Vec::with_capacity(self.offsets.len());
        let mut wanted = self.offsets.iter().copied().peekable();
        while let Some(&start) = wanted.peek() {
            if stop.load(Ordering::Acquire) {
                return Err("已取消".into());
            }
            let rooms = db
                .favorites(start, LIBRARY_PAGE_SIZE)
                .map_err(|_| "读取关注失败")?;
            if rooms.is_empty() {
                return Err("关注已变化".into());
            }
            for (i, mut room) in rooms.into_iter().enumerate() {
                if wanted.peek() == Some(&(start + i)) {
                    room.title = String::new();
                    room.cover = String::new();
                    rows.push((room, None));
                    wanted.next();
                }
            }
        }
        let mut entries = self.entries(rows);
        entries.load_favorite_tags(&db, stop)?;
        if !valid() {
            return Err("关注已变化".into());
        }
        Ok(entries)
    }

    fn entries(&self, rows: Rows) -> Entries {
        let last = self.number + rows.len().div_ceil(LIBRARY_PAGE_SIZE).saturating_sub(1) as u32;
        Entries {
            library: Some(LibraryPage {
                number: self.number,
                total: self.total,
                rows,
                favorite_version: Some(self.version),
            }),
            more: (last as usize) < self.total.div_ceil(LIBRARY_PAGE_SIZE),
            last_page: last,
            ..Default::default()
        }
    }
}

/// 查询时间与确认时间分开记录。失败只推迟重试，不抹掉上次确认的开播状态。
struct Seen {
    tried: Option<Instant>,
    known: Option<(Instant, Status)>,
    preview: Option<simple_live_sites::FollowPreview>,
}

impl Seen {
    fn fresh(&self, now: Instant) -> bool {
        self.tried
            .is_some_and(|time| now.saturating_duration_since(time) < CACHE_TTL)
    }

    fn known(&self, now: Instant) -> Option<Status> {
        self.known
            .filter(|(time, _)| now.saturating_duration_since(*time) < KNOWN_TTL)
            .map(|(_, status)| status)
    }
}

fn room_key(room: &Room) -> Option<Key> {
    Some(Key {
        site: platform(&room.site)?,
        id: room.id.clone(),
    })
}

#[derive(Default)]
pub(crate) struct Favorites {
    pub(super) menu: Option<super::menu::Flyout>,
    pending: Pending,
    pool: Option<Pool>,
    douyin_session: Option<AccountSession>,
    cache: HashMap<Key, Seen>,
    labels: Vec<Status>,
    scan: Option<Scan>,
    stopped: bool,
    focus: usize,
    // 本轮检查的起点。补查只处理起点时已过期的房间，每间每轮至多查询一次。
    cycle: Option<Instant>,
    backfill: bool,
    refresh_page: bool,
    last_refresh: Option<Instant>,
    // 仅显式窗口验收时在内存保留排序前的键，输出只使用位置序号。
    trace_order: Option<Vec<(String, String)>>,
}

impl Favorites {
    pub(crate) fn live_status_snapshot(&self) -> HashMap<(String, String), bool> {
        let now = Instant::now();
        self.cache
            .iter()
            .filter_map(|(key, seen)| {
                let status = seen.known(now)?;
                let site = SITES.get(key.site)?.0.to_owned();
                match status {
                    Status::Live => Some(((site, key.id.clone()), true)),
                    Status::Offline => Some(((site, key.id.clone()), false)),
                    _ => None,
                }
            })
            .collect()
    }

    pub(super) fn preview(&self, room: &Room) -> Option<&simple_live_sites::FollowPreview> {
        let key = room_key(room)?;
        let seen = self.cache.get(&key)?;
        seen.known(Instant::now())?;
        seen.preview.as_ref()
    }
    pub(crate) fn cancel(&mut self) {
        self.pending.cancel();
        self.trace_order = None;
        self.mark_unfinished();
    }

    fn mark_unfinished(&mut self) {
        for status in &mut self.labels {
            if *status == Status::Pending {
                *status = Status::Unknown;
            }
        }
    }

    pub(crate) fn reset(&mut self) {
        self.menu = None;
        self.cancel();
        self.labels.clear();
        self.scan = None;
        self.stopped = false;
        self.focus = 0;
        self.backfill = false;
        self.refresh_page = false;
    }

    pub(crate) fn checked_count(&self) -> usize {
        self.scan.as_ref().map_or(0, |s| s.checked)
    }

    pub(crate) fn checking(&self) -> bool {
        self.pending.busy()
    }

    pub(crate) fn scanning(&self) -> bool {
        self.scan.is_some()
    }

    pub(crate) fn matches(&self, first: u32, batches: usize) -> Option<Matches> {
        self.scan.as_ref().map(|scan| scan.window(first, batches))
    }

    pub(super) fn focus_batch(&mut self, load: Load, top: usize, count: usize) {
        let index = match load {
            Load::Later => count.saturating_sub(1),
            Load::Earlier => 0,
            Load::Replace => top.min(count.saturating_sub(1)),
        };
        self.focus = index / LIBRARY_PAGE_SIZE * LIBRARY_PAGE_SIZE;
    }

    pub(crate) fn keep_checking(&self, old: Option<&LibraryPage>, new: &LibraryPage) -> bool {
        self.pending.busy()
            && !self.scanning()
            && old.is_some_and(|page| {
                page.number == new.number
                    && page.total == new.total
                    // 已完成的批次可能做过在播优先重排，取库顺序不再相同。
                    && page.rows.len() == new.rows.len()
                    && page.favorite_version.is_some()
                    && page.favorite_version == new.favorite_version
            })
    }

    fn begin_refresh(&mut self, now: Instant) -> bool {
        if self
            .last_refresh
            .is_some_and(|time| now.saturating_duration_since(time) < Duration::from_secs(1))
        {
            return false;
        }
        self.last_refresh = Some(now);
        // 本页仍在检查时只重新读库。未变的列表沿用原来的任务和截止时间。
        if !self.pending.busy() || self.scanning() {
            self.reset();
            self.refresh_page = true;
        }
        true
    }

    pub(crate) fn shortcut(&self) -> Command {
        match &self.scan {
            None => Command::Live,
            Some(scan) if scan.next().is_some() => Command::NextBatch,
            Some(_) => Command::All,
        }
    }

    pub(crate) fn empty_message(&self) -> &'static str {
        if self.pending.busy() {
            "正在检查本批关注…"
        } else if self.scan.as_ref().is_some_and(|scan| scan.next().is_some()) {
            "向下滚动继续检查"
        } else if self.scan.as_ref().is_some_and(|scan| scan.unknown > 0) {
            "未查到在播房间"
        } else {
            "暂无在播房间"
        }
    }

    pub(super) fn status(&self, index: usize) -> Status {
        if self.scanning() {
            Status::Live
        } else {
            self.labels.get(index).copied().unwrap_or(Status::Unknown)
        }
    }

    /// 卡片显示的状态。重新查询期间沿用上次结果，从未查过的排队房间显示为查询中。
    pub(super) fn shown(&self, index: usize, room: &Room) -> Status {
        let status = self.status(index);
        if matches!(status, Status::Live | Status::Offline) {
            return status;
        }
        let seen = room_key(room).and_then(|key| self.cache.get(&key));
        match seen.and_then(|seen| seen.known(Instant::now())) {
            Some(known) => known,
            None if seen.is_none() && self.pending.busy() => Status::Pending,
            None => status,
        }
    }

    /// 检查开始前先按上次确认的状态标注，使重新进入页面时顺序保持稳定。
    fn recall(&mut self, rows: &Rows, now: Instant) {
        self.labels = rows
            .iter()
            .map(|(room, _)| {
                room_key(room)
                    .and_then(|key| self.cache.get(&key)?.known(now))
                    .unwrap_or(Status::Unknown)
            })
            .collect();
    }

    /// 换批会取消前一批的在途查询，当前批完成后需继续补查已加载的其余房间。
    fn unfinished(&self, rows: &Rows) -> bool {
        let Some(cycle) = self.cycle else {
            return false;
        };
        !self.stopped
            && !self.scanning()
            && rows
                .iter()
                .filter_map(|(room, _)| room_key(room))
                .any(|key| {
                    valid_room(&key.id) && !self.cache.get(&key).is_some_and(|s| s.fresh(cycle))
                })
    }

    pub(super) fn report_visible_order(&mut self, list: &LibraryPage) {
        if self.pending.busy() {
            return;
        }
        let Some(before) = self.trace_order.take() else {
            return;
        };
        let mut slots = Vec::with_capacity(list.rows.len());
        for (i, (room, _)) in list.rows.iter().enumerate() {
            let Some(slot) = before
                .iter()
                .position(|(s, id)| s == &room.site && id == &room.id)
            else {
                return;
            };
            let state = match self.status(i) {
                Status::Live => 'L',
                Status::Offline => 'O',
                Status::Unknown => 'U',
                Status::Pending => 'P',
            };
            slots.push(format!("{slot}{state}"));
        }
        println!("favorites_check displayed={}", slots.join(","));
    }

    fn sync_douyin_session(&mut self, hub: &AccountHub) {
        let current = hub.session(SiteId::Douyin);
        // 账号中心会在切换或退出时撤销旧会话，不能再沿用原账号或游客的查询结果。
        if self.douyin_session.is_some() != current.is_some()
            || self.douyin_session.as_ref().is_some_and(|s| !s.is_active())
        {
            self.cache
                .retain(|key, _| SITES[key.site].0 != SiteId::Douyin.as_str());
        }
        self.douyin_session = current;
    }

    fn plan(&mut self, rows: &Rows, now: Instant) -> Vec<(usize, Key)> {
        self.cache
            .retain(|_, seen| seen.fresh(now) || seen.known(now).is_some());
        self.labels.clear();
        let refresh = std::mem::take(&mut self.refresh_page);
        let backfill = std::mem::take(&mut self.backfill);
        let mut requests = vec![];
        for (index, (room, _)) in rows.iter().enumerate() {
            let Some(key) = room_key(room) else {
                self.labels.push(Status::Unknown);
                continue;
            };
            let active = if backfill {
                requests.len() < LIBRARY_PAGE_SIZE
            } else {
                self.scanning() || (self.focus..self.focus + LIBRARY_PAGE_SIZE).contains(&index)
            };
            if refresh
                && active
                && let Some(seen) = self.cache.get_mut(&key)
            {
                seen.tried = None;
            }
            let seen = self.cache.get(&key);
            if !seen.is_some_and(|seen| seen.fresh(now))
                && active
                && !self.stopped
                && valid_room(&key.id)
            {
                self.labels.push(Status::Pending);
                requests.push((index, key));
            } else {
                self.labels.push(
                    seen.and_then(|seen| seen.known(now))
                        .unwrap_or(Status::Unknown),
                );
            }
        }
        requests
    }

    fn current(&self, token: &Arc<AtomicBool>) -> bool {
        !token.load(Ordering::Acquire)
            && self
                .pending
                .0
                .as_ref()
                .is_some_and(|p| Arc::ptr_eq(p, token))
    }

    fn record(&mut self, token: &Arc<AtomicBool>, reply: Reply) -> bool {
        if !self.current(token) {
            return false;
        }
        if self.trace_order.is_some() {
            println!("favorites_check reply={}", reply.index);
        }
        self.labels[reply.index] = self.remember_preview(reply.key, reply.status, reply.preview);
        true
    }

    #[cfg(test)]
    fn remember(&mut self, key: Key, status: Status) -> Status {
        self.remember_preview(key, status, None)
    }

    /// 返回应显示的状态。查询失败时沿用仍在时限内的上次结果。
    fn remember_preview(
        &mut self,
        key: Key,
        status: Status,
        preview: Option<simple_live_sites::FollowPreview>,
    ) -> Status {
        let now = Instant::now();
        let (known, saved_preview) = match status {
            Status::Live | Status::Offline => (Some((now, status)), preview),
            Status::Unknown | Status::Pending => {
                let prev = self.cache.get(&key);
                (
                    prev.and_then(|seen| seen.known),
                    prev.and_then(|seen| seen.preview.clone()),
                )
            }
        };
        if self.cache.len() >= CACHE_SIZE
            && !self.cache.contains_key(&key)
            && let Some(oldest) = self
                .cache
                .iter()
                .min_by_key(|(_, seen)| seen.tried)
                .map(|(key, _)| key.clone())
        {
            self.cache.remove(&oldest);
        }
        let seen = Seen {
            tried: Some(now),
            known,
            preview: saved_preview,
        };
        let shown = seen.known(now).unwrap_or(Status::Unknown);
        self.cache.insert(key, seen);
        shown
    }

    fn complete(&mut self, rows: &Rows) {
        self.pending.cancel();
        // 超时余项也记为已查询，窗口反复激活不会再自动提交同批慢请求。
        for (index, (room, _)) in rows.iter().enumerate() {
            if self.labels.get(index) == Some(&Status::Pending)
                && let Some(key) = room_key(room)
            {
                self.labels[index] = self.remember_preview(key, Status::Unknown, None);
            }
        }
    }
}

fn prioritize(rows: &mut Rows, labels: &mut Vec<Status>, selected: Option<usize>) -> Option<usize> {
    // 在途响应按原下标回填，尚未完成的槽位必须固定。先整理相邻缓存命中，
    // 全部返回后按已加载窗口整体稳定排序，不能让前一批离线房间挡住后续在播。
    let mut ranked: Vec<_> = rows.drain(..).zip(labels.drain(..)).enumerate().collect();
    for chunk in ranked.split_mut(|(_, (_, status))| *status == Status::Pending) {
        chunk.sort_by_key(|(_, (_, status))| *status != Status::Live);
    }
    let mut next = None;
    for (old, (row, status)) in ranked {
        if Some(old) == selected {
            next = Some(rows.len());
        }
        rows.push(row);
        labels.push(status);
    }
    next
}

impl Home {
    pub(crate) fn refresh_library(&mut self, cx: &mut Context<Self>) {
        if self.page.library() && (self.loading.busy() || self.editing_list) {
            return;
        }
        if self.page == Page::Favorites {
            let back = self.favorites.scan.as_ref().map(|s| s.back);
            if !self.favorites.begin_refresh(Instant::now()) {
                return;
            }
            if let Some(number) = back {
                self.number = number;
                self.selected = None;
                self.entries = Entries::default();
                self.scroll = Default::default();
            }
        }
        self.refresh(cx);
    }

    fn fixture_favorites(&self) -> bool {
        cfg!(feature = "ui-checks")
            && self.catalog.fixture
            && self.offline
            && std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_FAVORITES_OFFLINE")
                .is_some_and(|v| v == "1")
    }

    pub(crate) fn favorite_command(&mut self, command: Command, cx: &mut Context<Self>) {
        if command == Command::TogglePreview {
            self.prefs.favorite_preview_cards = !self.prefs.favorite_preview_cards;
            let value = if self.prefs.favorite_preview_cards {
                "1"
            } else {
                "0"
            };
            self.save_setting("favorite_preview_cards", value, cx);
            self.scroll = Default::default();
            cx.notify();
            return;
        }
        if !eligible(
            &self.page,
            self.offline && !self.fixture_favorites(),
            self.offair.is_some(),
        ) || self.editing_list
        {
            return;
        }
        match command {
            Command::Live if !self.favorites.scanning() && !self.loading.busy() => {
                let Some(list) = &self.entries.library else {
                    return;
                };
                let Some(version) = list.favorite_version else {
                    return;
                };
                self.favorites.reset();
                self.favorites.scan = Some(Scan::new(self.number, list.total, version));
                self.number = 1;
                self.selected = None;
                self.scroll = Default::default();
                self.entries = self.favorites.matches(1, 1).unwrap().entries(vec![]);
                self.check_batch(cx);
            }
            Command::NextBatch if !self.favorites.pending.busy() && !self.loading.busy() => {
                self.check_batch(cx)
            }
            Command::Stop if self.favorites.pending.busy() => {
                self.favorites.cancel();
                if !self.favorites.scanning() {
                    self.favorites.stopped = true;
                    let view = self.library_view();
                    self.recall_page();
                    self.restore_library_view(view, 0, false, cx);
                } else {
                    self.favorites.labels.clear();
                }
            }
            Command::All => {
                if let Some(scan) = &self.favorites.scan {
                    self.number = scan.back;
                    self.load(cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn check_batch(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.favorites.scan.as_ref().and_then(Scan::next) else {
            return;
        };
        let db = self.db.clone();
        let token = self.favorites.pending.begin();
        let stop = token.clone();
        cx.spawn(async move |this, cx| {
            let page = cx
                .background_executor()
                .spawn(async move {
                    let db = db.lock().ok()?;
                    if stop.load(Ordering::Acquire) {
                        return None;
                    }
                    db.library_page(false, index, LIBRARY_PAGE_SIZE).ok()
                })
                .await;
            let _ = this.update(cx, |h, cx| {
                if !h.favorites.current(&token) {
                    return;
                }
                let Some(scan) = h.favorites.scan.as_ref() else {
                    return;
                };
                match page {
                    Some(list) if scan.accepts(&list) => {
                        h.check_favorites(Some(list.rows), cx);
                    }
                    _ => h.invalidate_scan(cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn check_favorites(&mut self, batch: Option<Rows>, cx: &mut Context<Self>) {
        // 离线像素验收只替换开播查询。数据库读取、跨批掩码、排序和滚动沿用实际路径。
        #[cfg(feature = "ui-checks")]
        if self.fixture_favorites()
            && self.page == Page::Favorites
            && self.offair.is_none()
            && let Some(list) = &self.entries.library
        {
            let rows = batch.as_ref().unwrap_or(&list.rows);
            self.favorites.labels = rows
                .iter()
                .map(|(room, _)| {
                    if room.id.starts_with("fixture-live-") {
                        Status::Live
                    } else {
                        Status::Offline
                    }
                })
                .collect();
            self.finish_checks(batch, cx);
            return;
        }
        if !eligible(&self.page, self.offline, self.offair.is_some()) {
            return;
        }
        let Some(list) = &self.entries.library else {
            return;
        };
        let rows = batch.as_ref().unwrap_or(&list.rows);
        let token = self.favorites.pending.begin();
        self.favorites.sync_douyin_session(&self.account.hub);
        // 补查沿用本轮起点判断是否过期，长列表不会在检查途中再次过期而循环查询。
        let now = match self.favorites.cycle {
            Some(cycle) if self.favorites.backfill => cycle,
            _ => Instant::now(),
        };
        self.favorites.cycle = Some(now);
        let jobs = self.favorites.plan(rows, now);
        self.favorites.trace_order = None;
        if jobs.is_empty() {
            self.finish_checks(batch, cx);
            return;
        }
        if self.favorites.pool.is_none() {
            self.favorites.pool = Pool::new(self.account.hub.clone());
        }
        let Some(pool) = &self.favorites.pool else {
            self.finish_checks(batch, cx);
            return;
        };
        if batch.is_none()
            && std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_FAVORITES").is_some_and(|v| v == "1")
        {
            self.favorites.trace_order = Some(
                rows.iter()
                    .map(|(r, _)| (r.site.clone(), r.id.clone()))
                    .collect(),
            );
            let slots: Vec<_> = jobs.iter().map(|(slot, _)| slot.to_string()).collect();
            println!("favorites_check queued={}", slots.join(","));
        }
        let mut replies = pool.submit(jobs, token.clone());
        if batch.is_none() && rows.len() > LIBRARY_PAGE_SIZE {
            self.prioritize_page();
        }
        let mut timeout = cx.background_executor().timer(BATCH_TIMEOUT);
        cx.spawn(async move |this, cx| {
            while let Some(first) = tokio::select! {
                biased;
                reply = replies.recv() => reply,
                _ = &mut timeout => None,
            } {
                let keep = this.update(cx, |h, cx| {
                    for reply in
                        std::iter::once(first).chain(std::iter::from_fn(|| replies.try_recv().ok()))
                    {
                        if !h.favorites.record(&token, reply) {
                            return false;
                        }
                    }
                    cx.notify();
                    true
                });
                if !matches!(keep, Ok(true)) {
                    return;
                }
            }
            let _ = this.update(cx, |h, cx| {
                if h.favorites.current(&token) {
                    let view = batch.is_none().then(|| h.library_view());
                    h.finish_checks(batch, cx);
                    if let Some(view) = view {
                        h.restore_library_view(view, 0, false, cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn invalidate_scan(&mut self, cx: &mut Context<Self>) {
        if let Some(scan) = &self.favorites.scan {
            self.number = scan.back;
            self.notice = Some("关注列表已变化或暂时不可用，请重新检查".into());
            self.load(cx);
        }
    }

    fn finish_checks(&mut self, batch: Option<Rows>, cx: &mut Context<Self>) {
        let Some(rows) = batch else {
            if let Some(list) = &self.entries.library {
                self.favorites.complete(&list.rows);
            }
            self.prioritize_page();
            if !self.fixture_favorites()
                && let Some(list) = &self.entries.library
                && self.favorites.unfinished(&list.rows)
            {
                self.favorites.backfill = true;
                self.check_favorites(None, cx);
            }
            return;
        };
        self.favorites.complete(&rows);
        // HTTP 期间不持有数据库锁。即使总数没变，替换一条关注也可能使整页边界移位。
        let db = self.db.clone();
        let token = self.favorites.pending.begin();
        cx.spawn(async move |this, cx| {
            let version = cx
                .background_executor()
                .spawn(async move { db.lock().ok()?.favorite_version().ok() })
                .await;
            let _ = this.update(cx, |h, cx| {
                if !h.favorites.pending.finish(&token) {
                    return;
                }
                if let Some(scan) = &mut h.favorites.scan
                    && Some(scan.version) == version
                {
                    scan.append(rows, &h.favorites.labels);
                    h.favorites.labels.clear();
                    h.request_entries(Load::Later, cx);
                } else {
                    h.invalidate_scan(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn recall_page(&mut self) {
        if let Some(list) = &self.entries.library {
            self.favorites.recall(&list.rows, Instant::now());
        }
        self.prioritize_page();
    }

    fn prioritize_page(&mut self) {
        if let Some(list) = &mut self.entries.library
            && list.rows.len() == self.favorites.labels.len()
        {
            self.selected = prioritize(&mut list.rows, &mut self.favorites.labels, self.selected);
        }
    }

    pub(crate) fn favorite_tools(&self, width: f32, cx: &Context<Self>) -> Div {
        let status = &self.favorites;
        let compact = width < 560.;
        let live_shortcut = if cfg!(target_os = "macos") {
            "Meta+L"
        } else {
            "Control+L"
        };
        let p = self.palette;
        let tool = |label, icon, action, shortcut| {
            let selected = self.navigation.matches(&action);
            self.button(label, label, action, cx)
                .aria_keyshortcuts(shortcut)
                .bg(p.surface)
                .border_1()
                .border_color(if selected { p.accent } else { p.line })
                .when(compact, |el| {
                    el.w(px(32.))
                        .px_0()
                        .tooltip(move |_, cx| cx.new(|_| simple_live_fluent::Tip(label)).into())
                })
                .child(simple_live_fluent::glyph(icon, 14.))
                .when(!compact, |el| el.child(label))
        };
        let mut bar = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(24.))
                            .line_height(px(32.))
                            .child("我的关注"),
                    )
                    .when_some(status.scan.as_ref(), |title, scan| {
                        title.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(p.dim)
                                .child(scan.progress()),
                        )
                    })
                    .when(status.scan.is_none() && status.checking(), |title| {
                        title.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(p.dim)
                                .child("正在更新开播状态…"),
                        )
                    }),
            );
        let preview_label = if self.prefs.favorite_preview_cards {
            "列表视图"
        } else {
            "预览卡片"
        };
        let preview_icon = if self.prefs.favorite_preview_cards {
            "\u{e8fd}"
        } else {
            "\u{f0e2}"
        };
        bar = bar.child(tool(
            preview_label,
            preview_icon,
            Action::Favorites(Command::TogglePreview),
            "",
        ));
        if let Some(scan) = &status.scan {
            bar = bar.child(
                tool(
                    "全部关注",
                    "\u{e8b1}",
                    Action::Favorites(Command::All),
                    "Escape",
                )
                .aria_description(scan.progress()),
            );
            if !status.checking() && scan.next().is_some() {
                bar = bar.child(tool(
                    "继续检查",
                    "\u{e70d}",
                    Action::Favorites(Command::NextBatch),
                    live_shortcut,
                ));
            }
        } else if (!self.offline || self.fixture_favorites())
            && self
                .entries
                .library
                .as_ref()
                .is_some_and(|l| l.total > LIBRARY_PAGE_SIZE)
        {
            bar = bar.child(tool(
                "筛选在播",
                "\u{e71c}",
                Action::Favorites(Command::Live),
                live_shortcut,
            ));
        }
        if status.checking() {
            bar.child(tool(
                "停止检查",
                "\u{e71a}",
                Action::Favorites(Command::Stop),
                if cfg!(target_os = "macos") {
                    "Meta+S"
                } else {
                    "Control+S"
                },
            ))
        } else {
            bar.child(tool(
                "刷新列表",
                "\u{e72c}",
                Action::FavoriteRefresh,
                if cfg!(target_os = "macos") {
                    "Meta+R"
                } else {
                    "Control+R"
                },
            ))
        }
    }
}
