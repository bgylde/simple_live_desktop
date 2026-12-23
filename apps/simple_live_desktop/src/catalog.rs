//! 目录只缓存轻量列表和滚动句柄，封面和 GPU 纹理仍由 Covers 统一管理。
use super::*;
use gpui::{MouseButton, MouseDownEvent, NavigationDirection, ScrollEvent, point};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

mod bar;
mod cache;
pub(super) use cache::Bookmark;
use cache::{Cards, Saved, Snapshot};
mod categories;
pub(crate) use categories::CategoryGrid;
mod fixture;
mod footer;
mod groups;
mod motion;
mod pan;
#[cfg(test)]
mod tests;

const LIST_TTL: Duration = Duration::from_secs(120);
const BACK_LIMIT: usize = 16;
const DETAIL_LIMIT: usize = 4;

#[derive(Clone, PartialEq, Eq)]
struct Route {
    site: usize,
    page: Page,
}

impl Route {
    fn detail(&self) -> bool {
        self.page.detail()
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Grid {
    columns: usize,
    pitch: f32,
}

impl Grid {
    fn reflow(self, offset: f32, next: Grid) -> f32 {
        // 以顶部第一张卡片为锚点，折算为新列数所在的行，保留原先行内滚动比例。
        let top = offset.max(0.) / self.pitch;
        let index = top.floor() as usize * self.columns;
        ((index / next.columns) as f32 + top.fract()) * next.pitch
    }
}

#[derive(Default)]
pub(super) struct Catalog {
    pan: pan::Pan,
    motion: motion::Motion,
    pivot: pan::PivotScroll,
    // 索引只属于当前视图。路由缓存始终保存原卡片、选中项和滚动位置。
    groups: Option<groups::Index>,
    saved: VecDeque<Saved>,
    expiry_task: Option<(Instant, gpui::Task<()>)>,
    pub(super) resume: Option<Bookmark>,
    pending_top: Option<(usize, f32)>,
    back: VecDeque<Route>,
    grid: Option<Grid>,
    awaiting_layout: bool,
    expires: Option<Instant>,
    retry: Option<(Load, Instant)>,
    pub(super) fetching: Option<Load>,
    pub(super) epoch: u64,
    pub(super) fixture: bool,
    brief_cache: bool,
    pub(super) online_trace: bool,
}

impl Catalog {
    pub(super) fn new(offline: bool) -> Self {
        let fixture = offline
            && std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_CATALOG").is_some_and(|v| v == "1");
        Self {
            online_trace: !offline
                && std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_ONLINE_CATALOG")
                    .is_some_and(|v| v == "1"),
            fixture,
            brief_cache: fixture
                && std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_SHORT_CACHE")
                    .is_some_and(|v| v == "1"),
            ..Default::default()
        }
    }

    pub(super) fn reset(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.pan = pan::Pan::Idle;
        self.stop_motion();
        self.pivot.cancel();
        self.groups = None;
        self.grid = None;
        self.awaiting_layout = false;
        self.resume = None;
        self.pending_top = None;
        self.expires = None;
        self.retry = None;
        self.fetching = None;
    }

    pub(super) fn backoff(&mut self, load: Load, now: Instant) {
        self.retry = Some((load, now + Duration::from_secs(3)));
    }

    pub(super) fn take_retry_delay(&mut self, load: Load, now: Instant) -> Duration {
        self.retry
            .take()
            .filter(|(direction, _)| *direction == load)
            .map_or(Duration::ZERO, |(_, until)| {
                until.saturating_duration_since(now)
            })
    }

    fn retry_direction(&self, epoch: u64, entries: &Entries, first: u32) -> Option<Load> {
        let (direction, _) = self.retry?;
        (epoch == self.epoch && entries.can_load(first, direction)).then_some(direction)
    }

    pub(super) fn top_item(&self, scroll: &UniformListScrollHandle) -> usize {
        self.grid.map_or(0, |grid| {
            let top = -f32::from(scroll.0.borrow().base_handle.offset().y);
            (top / grid.pitch) as usize * grid.columns
        })
    }

    pub(super) fn visible(&self, scroll: &UniformListScrollHandle, index: usize) -> bool {
        let state = scroll.0.borrow();
        let Some((grid, size)) = self.grid.zip(state.last_item_size) else {
            return false;
        };
        let y =
            (index / grid.columns) as f32 * grid.pitch + f32::from(state.base_handle.offset().y);
        y + grid.pitch > 0. && y < f32::from(size.item.height)
    }

    /// 回收头部或向前补载后仍显示原有卡片。即使房间数不是列数的倍数也按行对齐。
    pub(super) fn shift(&mut self, scroll: &UniformListScrollHandle, delta: isize) {
        // 批次已合并，但 GPUI 下一次布局前 max_offset 仍是旧值。即使追加不移动
        // 锚点，也必须等虚拟列表接收新行数，避免下一帧惯性或滚轮又命中旧边界。
        self.awaiting_layout = true;
        if delta == 0 {
            return;
        }
        self.stop_motion();
        if matches!(self.pan, pan::Pan::Thumb(_)) {
            self.pan = pan::Pan::Cancelled;
        }
        self.epoch = self.epoch.wrapping_add(1);
        let Some(grid) = self.grid else { return };
        let mut state = scroll.0.borrow_mut();
        let top = (-f32::from(state.base_handle.offset().y)).max(0.) / grid.pitch;
        let index = (top.floor() as usize * grid.columns).saturating_add_signed(delta);
        let position = ((index / grid.columns) as f32 + top.fract()) * grid.pitch;
        state.base_handle.set_offset(point(px(0.), px(-position)));
        if let Some(request) = &mut state.deferred_scroll_to_item {
            request.item_index = request
                .item_index
                .saturating_mul(grid.columns)
                .saturating_add_signed(delta)
                / grid.columns;
        }
    }

    pub(super) fn received(&mut self) {
        // 翻回之前的列表和追加都不能延长第一页的有效期。
        let ttl = if self.brief_cache {
            Duration::from_millis(500)
        } else {
            LIST_TTL
        };
        self.expires = Some(Instant::now() + ttl);
    }

    fn push(&mut self, route: Route) {
        if self.back.len() == BACK_LIMIT {
            self.back.pop_front();
        }
        self.back.push_back(route);
    }

    pub(super) fn layout(
        &mut self,
        scroll: &UniformListScrollHandle,
        columns: usize,
        pitch: f32,
    ) -> usize {
        self.awaiting_layout = false;
        let next = Grid { columns, pitch };
        let state = scroll.0.borrow();
        let mut top = -f32::from(state.base_handle.offset().y);
        let old = self.grid.replace(next);
        if let Some((index, fraction)) = self.pending_top.take() {
            // 返回期间窗口可能已经改变列数，使用第一次实际布局的行高。
            top = ((index / columns) as f32 + fraction) * pitch;
            state.base_handle.set_offset(point(px(0.), px(-top)));
        } else if let Some(old) = old
            && old != next
        {
            self.stop_motion();
            top = old.reflow(top, next);
            state.base_handle.set_offset(point(px(0.), px(-top)));
        }
        // GPUI 默认始终测量第 0 行，改为首个可见行，避免离屏封面长期占用缓存。
        (top / pitch) as usize
    }
}

impl Home {
    /// 主动提交要从第一批搜索。仅切换站点或返回时才沿用原选中项和滚动位置。
    pub(super) fn search_again(&mut self, query: String, cx: &mut Context<Self>) {
        let page = Page::Search(query);
        self.catalog.discard_query(&page);
        if self.page != page {
            self.navigate(page, self.prefs.site, true, cx);
            return;
        }
        self.resolving.cancel();
        self.notice = None;
        self.refresh(cx);
        self.catalog.schedule_expiry(cx);
    }

    pub(super) fn navigate(
        &mut self,
        page: Page,
        site: usize,
        remember: bool,
        cx: &mut Context<Self>,
    ) {
        if self.page == Page::Settings {
            self.close_cookie_dialog();
            self.account.clear(cx);
            self.close_settings_editor();
        }
        if matches!(self.page, Page::Sync | Page::Favorites) {
            self.exchange.clear();
        }
        if self.page == Page::Sync {
            self.remote = Default::default();
        }
        let old = Route {
            site: self.prefs.site,
            page: self.page.clone(),
        };
        let target = Route { site, page };
        if old != target {
            let direction = if old.site != target.site && old.page == target.page {
                transition::Direction::Pivot(target.site > old.site)
            } else if remember {
                transition::Direction::Enter
            } else {
                transition::Direction::Back
            };
            self.transition.begin(direction);
        }
        if remember && old != target {
            self.catalog.push(old.clone());
        }
        let outgoing = if let Some(position) = self.catalog.resume.take() {
            // 定位请求尚未完成时切页，取消请求但不要丢掉原来的浏览位置。
            Some(Saved {
                route: old,
                data: Snapshot::Position(position),
            })
        } else if (!self.page.local() || self.page.library() && !self.favorites.scanning())
            && self.entries.len() > 0
            && let Some(expires) = self.catalog.expires
        {
            Some(Saved {
                route: old,
                data: Snapshot::Cards(Box::new(Cards {
                    expires,
                    first: self.number,
                    entries: std::mem::take(&mut self.entries),
                    selected: self.selected.take(),
                    scroll: std::mem::take(&mut self.scroll),
                    grid: self.catalog.grid,
                    pending_top: self.catalog.pending_top.take(),
                    error: self.error.take(),
                    retry: self.catalog.retry,
                })),
            })
        } else {
            None
        };
        if site != self.prefs.site {
            self.prefs.site = site;
            self.save_setting("site", SITES[site].0, cx);
        }
        self.resolving.cancel();
        self.notice = None;
        if self.page.detail() || target.detail() {
            self.expanded = false;
            self.navigation.clear();
            use simple_live_fluent::caption::Caption;
            self.caption = match &target.page {
                Page::Area(area) => Caption::with_logo(area.name.clone(), self.icons[site].clone()),
                Page::Search(_) => Caption::new("直播间搜索"),
                _ => Caption::new(APP_NAME),
            };
        }
        self.page = target.page.clone();
        if self.page == Page::Settings {
            self.enter_settings(cx);
        } else if let Page::Search(query) = &self.page {
            self.input.replace_value(query);
        }
        match self.catalog.swap(&target, outgoing) {
            Some(Snapshot::Cards(saved)) => {
                self.loading.cancel();
                self.favorites.reset();
                self.catalog.reset();
                self.entries = saved.entries;
                self.selected = saved.selected;
                self.number = saved.first;
                self.scroll = saved.scroll;
                self.catalog.grid = saved.grid;
                self.catalog.pending_top = saved.pending_top;
                self.catalog.expires = Some(saved.expires);
                self.error = saved.error;
                self.catalog.retry = saved.retry;
                if self.page.library() {
                    // 保存位置以便返回，仍从本地库读取最新的同一窗口。
                    self.refresh(cx);
                }
                cx.notify();
            }
            Some(Snapshot::Position(mark)) => {
                self.number = mark.page;
                self.load_at(Some(mark), cx);
            }
            None => {
                self.number = 1;
                self.load(cx);
            }
        }
        self.catalog.schedule_expiry(cx);
    }

    pub(super) fn can_go_back(&self) -> bool {
        self.opening.is_some()
            || self.offair.is_some()
            || self.expanded
            || self.favorites.scanning()
            || self.resolving.busy()
            || !self.catalog.back.is_empty()
            || self.page != Page::Home
    }

    pub(super) fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.opening.is_some() {
            self.cancel_opening(cx);
        } else if self.offair.is_some() {
            self.offair_command(offair::Command::Back, cx);
        } else if self.expanded {
            self.close_pane();
        } else if self.catalog.groups.take().is_some() {
            self.catalog.stop_motion();
            self.catalog.pan = pan::Pan::Idle;
            cx.notify();
        } else if self.page == Page::Favorites && self.exchange.previewing() {
            self.exchange.clear();
        } else if self.favorites.scanning() {
            self.favorite_command(library::Command::All, cx);
        } else if self.notice.is_some() {
            self.resolving.cancel();
            self.notice = None;
        } else if let Some(route) = self.catalog.back.pop_back() {
            self.navigate(route.page, route.site, false, cx);
        } else if self.page != Page::Home {
            self.navigate(Page::Home, self.prefs.site, false, cx);
        }
    }

    pub(super) fn mouse_back(
        &mut self,
        event: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.catalog.stop_motion();
        self.catalog.pan = pan::Pan::Idle;
        if event.button == MouseButton::Middle
            || (event.button == MouseButton::Navigate(NavigationDirection::Back)
                && self.prefs.mouse_back)
        {
            self.handle(crate::actions::Action::Back, w, cx);
            cx.stop_propagation();
        }
    }

    pub(super) fn merge_rooms(&mut self, entries: Entries, load: Load) {
        let page = entries.last_page;
        let incoming = entries.rooms.len();
        let moved = self.entries.merge(&mut self.number, load, entries);
        if self.catalog.online_trace
            && matches!(self.page, Page::Home | Page::Search(_))
            && load == Load::Later
        {
            let added = if self.entries.last_page == page {
                self.entries.batches.back().map_or(0, |batch| batch.count)
            } else {
                0
            };
            println!("catalog_merge page={page} incoming={incoming} added={added}");
        }
        self.selected = self
            .selected
            .and_then(|i| i.checked_add_signed(moved))
            .filter(|&i| i < self.entries.len());
        self.catalog.shift(&self.scroll, moved);
    }

    pub(super) fn extend_list(&mut self, epoch: u64, load: Load, cx: &mut Context<Self>) {
        if epoch == self.catalog.epoch
            && !self.loading.busy()
            && !self.editing_list
            && self.offair.is_none()
            && self.opening.is_none()
            && self.player.is_none()
            && self
                .catalog
                .retry
                .is_none_or(|(_, until)| until <= Instant::now())
        {
            if self.entries.can_load(self.number, load) {
                self.request_entries(load, cx);
            } else if load == Load::Later && self.favorites.scanning() {
                // 只在用户继续下滚时检查下一批，检查仍受单任务、速率及数量限制。
                self.favorite_command(library::Command::NextBatch, cx);
            }
        }
    }

    /// 明确重试不重置列表。用户在退避期内点按只排队一次，切页照常取消。
    pub(super) fn retry_list(&mut self, epoch: u64, cx: &mut Context<Self>) {
        if self.error.is_some()
            && !self.loading.busy()
            && !self.editing_list
            && self.offair.is_none()
            && self.opening.is_none()
            && self.player.is_none()
            && let Some(direction) = self
                .catalog
                .retry_direction(epoch, &self.entries, self.number)
        {
            self.request_entries(direction, cx);
        }
    }

    pub(super) fn cursor(&mut self, key: &str, cx: &mut Context<Self>) {
        let count = self.entries.len();
        if count == 0 {
            if matches!(key, "down" | "pagedown" | "end") && self.favorites.scanning() {
                self.extend_list(self.catalog.epoch, Load::Later, cx);
            }
            return;
        }
        if self.page == Page::Categories {
            self.category_cursor(key, cx);
            return;
        }
        let cols = self.columns;
        let rows = self
            .scroll
            .0
            .borrow()
            .last_item_size
            .zip(self.catalog.grid)
            .map_or(1, |(size, grid)| {
                ((f32::from(size.item.height) / grid.pitch) as usize).max(1)
            });
        let top = self.catalog.top_item(&self.scroll).min(count - 1);
        let current = self
            .selected
            .filter(|&i| self.catalog.visible(&self.scroll, i));
        let step = match key {
            "left" => -1,
            "right" => 1,
            "up" => -(cols as isize),
            "down" => cols as isize,
            "pageup" => -((rows * cols) as isize),
            "pagedown" => (rows * cols) as isize,
            _ => 0,
        };
        let i = match key {
            "home" => 0,
            "end" => count - 1,
            "pageup" | "pagedown" => current.unwrap_or(top).saturating_add_signed(step),
            _ => current.map_or(top, |i| i.saturating_add_signed(step)),
        }
        .min(count - 1);
        self.selected = Some(i);
        self.scroll
            .scroll_to_item(i / cols, gpui::ScrollStrategy::Nearest);
        if (step > 0 || key == "end") && i / cols == (count - 1) / cols {
            self.extend_list(self.catalog.epoch, Load::Later, cx);
        } else if (step < 0 || key == "home") && i < cols {
            self.extend_list(self.catalog.epoch, Load::Earlier, cx);
        }
        cx.notify();
    }

    pub(super) fn scrolled(
        &mut self,
        epoch: u64,
        event: &ScrollEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reached_edge(epoch, event.delta.pixel_delta(w.line_height()).y, cx);
    }

    // 反向滚动可以放弃预取。在播筛选已经写入命中位图的批次必须读完，
    // 否则最后一批没有 next，旧窗口也没有 more，无法再看到新增命中。
    fn cancel_preload(fetching: Option<Load>, edge: Load, scanning: bool) -> bool {
        fetching.is_some_and(|load| {
            load != Load::Replace && load != edge && !(scanning && load == Load::Later)
        })
    }

    fn reached_edge(&mut self, epoch: u64, delta: gpui::Pixels, cx: &mut Context<Self>) {
        if epoch != self.catalog.epoch
            || self.catalog.groups.is_some()
            || delta == px(0.)
            || (self.catalog.awaiting_layout && self.entries.len() != 0)
        {
            return;
        }
        let handle = self.scroll.0.borrow().base_handle.clone();
        let offset = handle.offset().y;
        let limit = -handle.max_offset().y;
        let pitch = px(self.catalog.grid.map_or(0., |grid| grid.pitch));
        // 仅由真实滚动触发。提前一行加载，短列表即使未撑满窗口也可继续向下。
        let down = delta < px(0.);
        let edge = if down { Load::Later } else { Load::Earlier };
        if Self::cancel_preload(self.catalog.fetching, edge, self.favorites.scanning())
            && ((down && offset < -pitch) || (!down && offset > limit + pitch))
        {
            self.loading.cancel();
            self.catalog.fetching = None;
            cx.notify();
        }
        if (down && offset <= limit + pitch) || (!down && offset >= -pitch) {
            handle.set_offset(point(px(0.), offset.max(limit).min(px(0.))));
            self.extend_list(epoch, edge, cx);
        }
    }
}
