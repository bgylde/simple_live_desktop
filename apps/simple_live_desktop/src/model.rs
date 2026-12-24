use simple_live_sites::{AccountHub, Category, LiveSite, Room, SiteId};
use simple_live_store::{LibraryPage, Store};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

pub type Database = Arc<Mutex<Store>>;
pub const SITES: [(&str, &str, &str); 4] = [
    ("bilibili", "哔哩哔哩", "live.bilibili.com"),
    ("douyu", "斗鱼", "www.douyu.com"),
    ("huya", "虎牙", "www.huya.com"),
    ("douyin", "抖音", "live.douyin.com"),
];

pub fn platform(id: &str) -> Option<usize> {
    SITES.iter().position(|s| s.0 == id)
}
pub fn adapter(index: usize) -> Option<Arc<dyn LiveSite>> {
    match index {
        0 => Some(Arc::new(simple_live_sites::Bilibili)),
        1 => Some(Arc::new(simple_live_sites::Douyu)),
        2 => Some(Arc::new(simple_live_sites::Huya)),
        3 => Some(Arc::new(simple_live_sites::Douyin::GUEST)),
        _ => None,
    }
}

/// 抖音分区和关注状态与进房共用当前会话。其他站点维持原有匿名查询。
pub fn browsing_adapter(index: usize, hub: &AccountHub) -> Option<Arc<dyn LiveSite>> {
    if SITES.get(index)?.0 == SiteId::Douyin.as_str() {
        Some(hub.live_site(SiteId::Douyin))
    } else {
        adapter(index)
    }
}

pub fn valid_room(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}
pub fn web(index: usize, id: &str) -> String {
    let room = if valid_room(id) { id } else { "" };
    format!("https://{}/{room}", SITES[index].2)
}

#[derive(Clone, PartialEq, Eq)]
pub enum Page {
    Home,
    Categories,
    Area(Category),
    Search(String),
    Favorites,
    History,
    Sync,
    Settings,
}

impl Page {
    pub fn key(&self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Categories | Self::Area(_) => "categories",
            Self::Search(_) => "search",
            Self::Favorites => "favorites",
            Self::History => "history",
            Self::Sync => "sync",
            Self::Settings => "settings",
        }
    }
    pub fn shortcut(key: &str, control: bool, offline: bool) -> Option<Self> {
        let key = if control {
            key
        } else if offline {
            match key {
                "f6" => return None,
                "f7" => return Some(Self::Sync),
                _ => key.strip_prefix('f')?,
            }
        } else {
            return None;
        };
        match key {
            "1" => Some(Self::Home),
            "2" => Some(Self::Categories),
            "3" => Some(Self::Favorites),
            "4" => Some(Self::History),
            "5" => Some(Self::Settings),
            "6" => Some(Self::Sync),
            _ => None,
        }
    }
    /// UWP 的 MainFrame 独立页面，外层没有 MainPage 的导航栏。
    pub fn detail(&self) -> bool {
        matches!(self, Self::Area(_) | Self::Search(_))
    }
    pub fn has_platforms(&self) -> bool {
        matches!(self, Self::Home | Self::Categories | Self::Search(_))
    }
    pub fn local(&self) -> bool {
        self.library() || matches!(self, Self::Settings | Self::Sync)
    }
    pub fn library(&self) -> bool {
        matches!(self, Self::Favorites | Self::History)
    }
}

pub const LIBRARY_PAGE_SIZE: usize = 60;
// 200 是单次站点响应的安全上限。连续滚动不限制累计数量，只保留邻近的完整批次。
const MAX_SOURCE_ROWS: usize = 200;
pub const WINDOW_BATCHES: usize = 8;
const WINDOW_ROWS: usize = LIBRARY_PAGE_SIZE * WINDOW_BATCHES;

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Load {
    Replace,
    Earlier,
    Later,
}

// 补载可能跨过内容完全重复的批次，源页码不能由队列下标推断。
pub struct Batch {
    pub page: u32,
    pub count: u32,
}

#[derive(Default)]
pub struct Entries {
    pub rooms: Vec<Room>,
    pub categories: Vec<Category>,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub category_grid: crate::catalog::CategoryGrid,
    pub library: Option<LibraryPage>,
    pub favorite_tags: HashMap<String, HashMap<String, String>>,
    pub more: bool,
    pub last_page: u32,
    pub batches: VecDeque<Batch>,
    pub skipped_before: Option<u32>,
    pub skipped_after: Option<u32>,
    pub furthest: u32,
}

impl Entries {
    // 在读库任务中只取当前窗口的标签。按站点和房间号索引，不随在播排序改变归属。
    pub fn load_favorite_tags(&mut self, db: &Store, stop: &AtomicBool) -> Result<(), String> {
        let Some(list) = &self.library else {
            return Ok(());
        };
        for (room, _) in &list.rows {
            if stop.load(Ordering::Acquire) {
                return Err("已取消".into());
            }
            if let Some(tag) = db
                .favorite_tag(&room.site, &room.id)
                .map_err(|_| "读取关注标签失败")?
                && tag != "全部"
            {
                self.favorite_tags
                    .entry(room.site.clone())
                    .or_default()
                    .insert(room.id.clone(), tag);
            }
        }
        Ok(())
    }

    pub fn favorite_tag(&self, room: &simple_live_store::Room) -> Option<&str> {
        self.favorite_tags
            .get(&room.site)?
            .get(&room.id)
            .map(String::as_str)
    }

    pub fn directory(mut data: simple_live_sites::Page, number: u32) -> Result<Self, String> {
        if data.rooms.len() > MAX_SOURCE_ROWS {
            return Err("站点单页房间数异常".into());
        }
        // 任意一页都可能是返回目录时的首批。推荐位和普通结果按站点和房号去重。
        {
            let mut seen = HashSet::with_capacity(data.rooms.len());
            let mut keep = data
                .rooms
                .iter()
                .map(|r| seen.insert((&r.site, &r.id)))
                .collect::<Vec<_>>()
                .into_iter();
            drop(seen);
            data.rooms.retain(|_| keep.next().unwrap_or(false));
        }
        // 打开房间会重新获取详情。列表只保留卡片和跳转需要的字段。
        for room in &mut data.rooms {
            room.introduction = String::new();
            room.avatar = String::new();
        }
        Ok(Self {
            more: data.has_more && !data.rooms.is_empty() && number < 10_000,
            batches: VecDeque::from([Batch {
                page: number,
                count: data.rooms.len() as u32,
            }]),
            rooms: data.rooms,
            last_page: number,
            furthest: number,
            ..Default::default()
        })
    }

    pub fn can_load(&self, first: u32, load: Load) -> bool {
        match load {
            Load::Replace => true,
            Load::Earlier => self.skipped_before.unwrap_or(first) > 1,
            Load::Later => self.more,
        }
    }

    pub fn request(&self, first: u32, load: Load) -> (u32, usize) {
        if let Some(list) = &self.library {
            let count = list.rows.len().div_ceil(LIBRARY_PAGE_SIZE).max(1);
            let batches = (count + usize::from(load != Load::Replace)).min(WINDOW_BATCHES);
            let start = match load {
                Load::Earlier => first.saturating_sub(1).max(1),
                Load::Later if count == WINDOW_BATCHES => first + 1,
                _ => first,
            };
            return (start, batches);
        }
        let n = match load {
            Load::Replace => first,
            Load::Earlier => self
                .skipped_before
                .unwrap_or(first)
                .saturating_sub(1)
                .max(1),
            Load::Later => self.skipped_after.unwrap_or(self.last_page) + 1,
        };
        (n, 1)
    }

    /// 仅移动远离滚动方向的一端。返回原卡片在新窗口内的下标变化，用于保持视口。
    pub fn merge(&mut self, first: &mut u32, load: Load, next: Self) -> isize {
        let earlier = load == Load::Earlier;
        let mut seen = HashSet::with_capacity(self.rooms.len() + next.rooms.len());
        seen.extend(self.rooms.iter().map(|r| (&r.site, &r.id)));
        let keep: Vec<_> = next
            .rooms
            .iter()
            .map(|r| seen.insert((&r.site, &r.id)))
            .collect();
        drop(seen);
        let added = keep.iter().filter(|&&new| new).count();
        if added == 0 {
            // 越往前页号越小，单次滚动只跳过一个重复页，下一次明确上滚仍能找更早的内容。
            // 向后只在已浏览过的区间内越过重复页。超过已知边界不能凭 has_more 一直请求。
            if earlier {
                self.skipped_before = Some(next.last_page);
            } else if next.last_page < self.furthest && !next.rooms.is_empty() && next.more {
                self.skipped_after = Some(next.last_page);
            } else {
                self.more = false;
            }
            return 0;
        }
        self.rooms.extend(
            next.rooms
                .into_iter()
                .zip(keep)
                .filter_map(|(room, keep)| keep.then_some(room)),
        );
        let batch = Batch {
            page: next.last_page,
            count: added as u32,
        };
        let mut shift = 0;
        if earlier {
            self.rooms.rotate_right(added);
            shift = added as isize;
            self.batches.push_front(batch);
            self.skipped_before = None;
            *first = next.last_page;
        } else {
            self.batches.push_back(batch);
            self.last_page = next.last_page;
            self.furthest = self.furthest.max(next.last_page);
            self.skipped_after = None;
            self.more = next.more;
        }
        while self.batches.len() > WINDOW_BATCHES || self.rooms.len() > WINDOW_ROWS {
            if earlier {
                let n = self.batches.pop_back().unwrap().count as usize;
                self.rooms.truncate(self.rooms.len() - n);
                self.last_page = self.batches.back().unwrap().page;
                self.skipped_after = None;
                self.more = true;
            } else {
                let n = self.batches.pop_front().unwrap().count as usize;
                self.rooms.drain(..n);
                shift -= n as isize;
                *first = self.batches.front().unwrap().page;
                self.skipped_before = None;
            }
        }
        shift
    }

    pub fn len(&self) -> usize {
        match &self.library {
            Some(page) => page.rows.len(),
            None => self.rooms.len() + self.categories.len(),
        }
    }

    pub fn room_key(&self, i: usize) -> Option<(&str, &str)> {
        if let Some(page) = &self.library {
            let (r, _) = page.rows.get(i)?;
            Some((&r.site, &r.id))
        } else {
            let r = self.rooms.get(i)?;
            Some((&r.site, &r.id))
        }
    }
}

pub fn list(
    db: Database,
    hub: &AccountHub,
    index: usize,
    page: Page,
    n: u32,
    batches: usize,
    stop: &AtomicBool,
) -> Result<Entries, String> {
    if stop.load(Ordering::Acquire) {
        return Err("已取消".into());
    }
    if page.library() {
        let db = db.lock().map_err(|_| "本地数据库不可用")?;
        if stop.load(Ordering::Acquire) {
            return Err("已取消".into());
        }
        let mut library = db
            .library_display_window(page == Page::History, n, batches, LIBRARY_PAGE_SIZE)
            .map_err(|_| "读取本地列表失败")?;
        for (room, _) in &mut library.rows {
            room.title = String::new();
            room.cover = String::new();
        }
        let last = library.number
            + library
                .rows
                .len()
                .div_ceil(LIBRARY_PAGE_SIZE)
                .saturating_sub(1) as u32;
        let mut entries = Entries {
            more: (last as usize) < library.total.div_ceil(LIBRARY_PAGE_SIZE),
            last_page: last,
            library: Some(library),
            ..Default::default()
        };
        if page == Page::Favorites {
            entries.load_favorite_tags(&db, stop)?;
        }
        return Ok(entries);
    }
    if page.local() {
        return Ok(Entries::default());
    }
    let service = browsing_adapter(index, hub).ok_or("此平台暂未接入，可在浏览器打开")?;
    let result = match page {
        Page::Home => service.recommend(n, stop),
        Page::Search(s) => match service.search(&s, n, stop) {
            Err(simple_live_sites::SiteError::Forbidden) if service.id() == "douyin" => {
                return Err("抖音关键词搜索受限，请输入房间号或直播链接".into());
            }
            result => result,
        },
        Page::Area(c) => service.category_rooms(&c, n, stop),
        Page::Categories => {
            return service
                .categories(stop)
                .map(|categories| Entries {
                    categories,
                    ..Default::default()
                })
                .map_err(|e| e.to_string());
        }
        _ => unreachable!(),
    }
    .map_err(|e| e.to_string())?;
    Entries::directory(result, n)
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(super) enum Resolution {
    Live(Box<player_ui::PreparedStation>),
    OffAir(Box<crate::offair::Details>),
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(super) fn resolve(
    db: Database,
    index: usize,
    id: &str,
    stop: &AtomicBool,
    service: Option<Arc<dyn LiveSite>>,
) -> anyhow::Result<Resolution> {
    let site = service
        .or_else(|| adapter(index))
        .ok_or_else(|| anyhow::anyhow!("该平台暂不支持直接播放"))?;
    let (playback, chat_params) = match site.open_room(id, stop) {
        Ok(simple_live_sites::RoomEntry::Playable(playback, chat)) => (playback, chat),
        Ok(simple_live_sites::RoomEntry::Preview(room)) => {
            return crate::offair::preview(&db, index, room, stop);
        }
        Err(simple_live_sites::SiteError::Offline) => {
            return crate::offair::lookup(&db, index, id, site.as_ref(), stop);
        }
        Err(error) => return Err(error.into()),
    };
    let simple_live_sites::Playback {
        room,
        qualities,
        sources,
    } = playback;
    let page_url = web(index, &room.id);
    let favorite = db
        .lock()
        .map_err(|_| anyhow::anyhow!("数据库不可用"))?
        .is_favorite(&room.site, &room.id)?;
    let station = player_ui::Station {
        site,
        room,
        qualities,
        sources,
        favorite,
        store: db,
        page_url,
        chat_params,
    }
    .prepare()?;
    Ok(Resolution::Live(Box::new(station)))
}

pub fn heat(n: u64) -> String {
    match n {
        0 => String::new(),
        1..10000 => n.to_string(),
        10000..100000000 => format!("{:.1}万", n as f64 / 10000.),
        _ => format!("{:.1}亿", n as f64 / 100000000.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn source(n: u32, ids: std::ops::Range<usize>) -> Entries {
        Entries::directory(
            simple_live_sites::Page {
                rooms: ids
                    .map(|id| Room {
                        site: "huya".into(),
                        id: id.to_string(),
                        introduction: "详情不在列表中持有".into(),
                        avatar: "头像不在列表中持有".into(),
                        ..Default::default()
                    })
                    .collect(),
                has_more: true,
            },
            n,
        )
        .unwrap()
    }

    #[test]
    fn duplicated_recommendations_keep_first_and_sites_are_independent() {
        let mut rooms = source(1, 0..3).rooms;
        let mut second = rooms[0].clone();
        second.title = "重复位".into();
        rooms.push(second.clone());
        second.site = "bilibili".into();
        rooms.push(second);
        let rows = Entries::directory(
            simple_live_sites::Page {
                rooms,
                has_more: true,
            },
            1,
        )
        .unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows.batches[0].count, 4);
        assert_eq!(rows.room_key(3), Some(("bilibili", "0")));
        assert!(rows.rooms[0].title.is_empty());
    }

    #[test]
    fn overlapping_batches_preserve_the_visible_order_and_repeats_end_loading() {
        let mut entries = source(4, 0..10);
        let mut first = 4;
        assert_eq!(entries.request(first, Load::Later), (5, 1));
        assert_eq!(entries.merge(&mut first, Load::Later, source(5, 9..19)), 0);
        assert_eq!(entries.len(), 19);
        assert_eq!(entries.room_key(9), Some(("huya", "9")));
        assert_eq!(entries.room_key(10), Some(("huya", "10")));
        assert_eq!(entries.request(first, Load::Earlier), (3, 1));
        assert_eq!(entries.request(first, Load::Later), (6, 1));
        entries.merge(&mut first, Load::Later, source(6, 9..19));
        assert!(!entries.can_load(first, Load::Later));
        assert_eq!(entries.len(), 19);
        assert!(
            entries
                .rooms
                .iter()
                .all(|r| r.avatar.is_empty() && r.introduction.is_empty())
        );
    }

    #[test]
    fn duplicate_previous_batch_does_not_block_older_results_or_shift_source_pages() {
        let mut first = 9;
        let mut entries = source(9, 90..100);
        for n in 10..=16 {
            let start = n as usize * 10;
            entries.merge(&mut first, Load::Later, source(n, start..start + 10));
        }
        assert_eq!(
            entries.merge(&mut first, Load::Earlier, source(8, 90..100)),
            0
        );
        assert!(entries.can_load(first, Load::Earlier));
        assert_eq!(entries.request(first, Load::Earlier), (7, 1));
        assert_eq!((first, entries.last_page, entries.len()), (9, 16, 80));
        assert_eq!(
            entries.merge(&mut first, Load::Earlier, source(7, 70..80)),
            10
        );
        assert_eq!((first, entries.last_page, entries.len()), (7, 15, 80));
        assert_eq!(entries.request(first, Load::Earlier), (6, 1));
        assert_eq!(
            entries.merge(&mut first, Load::Later, source(16, 160..170)),
            -10
        );
        assert_eq!((first, entries.last_page, entries.len()), (9, 16, 80));
        assert_eq!(entries.request(first, Load::Earlier), (8, 1));
        assert_eq!(entries.room_key(0), Some(("huya", "90")));
    }

    #[test]
    fn repeated_batch_on_the_way_back_only_skips_within_the_visited_range() {
        let mut first = 3;
        let mut entries = source(3, 30..40);
        for n in 4..=10 {
            let start = n as usize * 10;
            entries.merge(&mut first, Load::Later, source(n, start..start + 10));
        }
        entries.merge(&mut first, Load::Earlier, source(2, 20..30));
        entries.merge(&mut first, Load::Earlier, source(1, 10..20));
        assert_eq!((first, entries.last_page), (1, 8));
        assert_eq!(entries.merge(&mut first, Load::Later, source(9, 80..90)), 0);
        assert!(entries.can_load(first, Load::Later));
        assert_eq!(entries.request(first, Load::Later), (10, 1));
        assert_eq!(
            entries.merge(&mut first, Load::Later, source(10, 100..110)),
            -10
        );
        assert_eq!((first, entries.last_page), (2, 10));
        entries.merge(&mut first, Load::Later, source(11, 100..110));
        assert!(!entries.can_load(first, Load::Later));
    }

    #[test]
    fn scrolls_twenty_batches_in_both_directions_without_growing_the_window() {
        let batch = |n: u32| {
            let start = (n as usize - 1) * 32;
            source(n, start..start + 32)
        };
        let mut entries = batch(1);
        let mut first = 1;
        for n in 2..=20 {
            assert!(entries.can_load(first, Load::Later));
            let moved = entries.merge(&mut first, Load::Later, batch(n));
            assert_eq!(moved, if n as usize > WINDOW_BATCHES { -32 } else { 0 });
            assert_eq!(entries.last_page, n);
            assert!(entries.len() <= WINDOW_BATCHES * 32);
        }
        while entries.can_load(first, Load::Earlier) {
            let n = first - 1;
            assert_eq!(entries.merge(&mut first, Load::Earlier, batch(n)), 32);
            assert_eq!(first, n);
            assert_eq!(entries.len(), WINDOW_BATCHES * 32);
        }
        assert_eq!(entries.room_key(0), Some(("huya", "0")));
        let mut full = source(1, 0..200);
        full.merge(&mut first, Load::Later, source(2, 200..400));
        assert_eq!(
            full.merge(&mut first, Load::Later, source(3, 400..600)),
            -200
        );
        assert_eq!(full.len(), 400);
        assert_eq!(full.room_key(0), Some(("huya", "200")));
    }
    #[test]
    fn keyboard_and_test_navigation_match() {
        assert!(Page::shortcut("f6", false, true).is_none());
        assert!(Page::shortcut("f7", false, true) == Page::shortcut("6", true, false));
        for k in 1..=5 {
            let page = Page::shortcut(&k.to_string(), true, false).unwrap();
            assert!(Page::shortcut(&format!("f{k}"), false, true) == Some(page));
            assert!(Page::shortcut(&format!("f{k}"), false, false).is_none());
        }
    }
    #[test]
    fn popularity_only_formats_known_values() {
        assert!(heat(0).is_empty());
        assert_eq!(heat(10000), "1.0万");
        assert_eq!(heat(130000000), "1.3亿");
    }
}
