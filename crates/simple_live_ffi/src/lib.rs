//! 移动平台的业务与流句柄。阻塞操作仅供宿主工作线程调用。
#![forbid(unsafe_code)]

uniffi::setup_scaffolding!();

pub mod android_douyu;
pub mod chat;
mod flv;
pub mod library;
pub mod login;
pub mod overlay;
pub mod playback;
#[cfg(test)]
mod tests;
pub mod updates;
pub mod webdav;

pub use chat::{ChatBatch, ChatItem, ChatReader};
pub use playback::{
    PlaybackTicket, QualityInfo, RoomEntry, SourceInfo, SourceVideoCodec, StreamReader,
};
use simple_live_sites::{self as sites, LiveSite, SiteError};
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
pub use updates::{AppUpdateStatus, check_app_update};

/// 各移动宿主共用的业务接口版本。对外契约发生不兼容变更时递增。
#[uniffi::export]
pub fn core_api_version() -> u32 {
    2
}

/// 仅依据当前票据的画质 ID 菜单建议下一档，不请求线路。实际切换仍须通过 select_quality。
#[uniffi::export]
pub fn lower_playback_quality(
    site: String,
    current: String,
    qualities: Vec<String>,
) -> Option<String> {
    sites::lower_playback_quality(&site, &current, &qualities).map(str::to_owned)
}

/// 仅映射稳定类别。避免将上游错误、请求地址和响应转给宿主。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Error)]
pub enum LiveError {
    Cancelled,
    InvalidInput,
    NotFound,
    Offline,
    Forbidden,
    VerificationRequired,
    Expired,
    Unsupported,
    RateLimited,
    Timeout,
    Network,
    Malformed,
    Storage,
}

impl std::fmt::Display for LiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for LiveError {}

impl From<SiteError> for LiveError {
    fn from(error: SiteError) -> Self {
        match error {
            SiteError::Cancelled => Self::Cancelled,
            SiteError::InvalidInput => Self::InvalidInput,
            SiteError::NotFound => Self::NotFound,
            SiteError::Offline => Self::Offline,
            SiteError::Forbidden => Self::Forbidden,
            SiteError::VerificationRequired => Self::VerificationRequired,
            SiteError::Expired => Self::Expired,
            SiteError::Unsupported => Self::Unsupported,
            SiteError::RateLimited => Self::RateLimited,
            SiteError::Timeout => Self::Timeout,
            SiteError::Network => Self::Network,
            SiteError::Malformed => Self::Malformed,
        }
    }
}

#[derive(Clone, uniffi::Record)]
pub struct RoomInfo {
    pub site: String,
    pub id: String,
    pub title: String,
    pub anchor: String,
    pub cover: String,
    pub avatar: String,
    pub online: i64,
    pub live: bool,
}

impl From<sites::Room> for RoomInfo {
    fn from(room: sites::Room) -> Self {
        Self {
            site: room.site,
            id: room.id,
            title: room.title,
            anchor: room.anchor,
            cover: room.cover,
            avatar: room.avatar,
            online: i64::try_from(room.online).unwrap_or(i64::MAX),
            live: room.live,
        }
    }
}

#[derive(uniffi::Record)]
pub struct FollowStatus {
    pub live: bool,
    pub started_at: Option<i64>,
    pub title: Option<String>,
    pub cover: Option<String>,
    pub online: Option<i64>,
}

#[derive(uniffi::Record)]
pub struct RoomPage {
    pub rooms: Vec<RoomInfo>,
    pub has_more: bool,
}

#[derive(uniffi::Record)]
pub struct BridgeSample {
    pub room: RoomInfo,
    pub items: Vec<ChatItem>,
}

/// 离线验证房间、Unicode 及有符号 ARGB 在同一版本的多端绑定中一致。
#[uniffi::export]
pub fn contract_sample() -> BridgeSample {
    BridgeSample {
        room: sites::Room {
            site: "huya".into(),
            id: "123".into(),
            title: "测试 🌅".into(),
            live: true,
            ..Default::default()
        }
        .into(),
        items: vec![
            ChatItem {
                text: "Cafe\u{301}".into(),
                color: -1,
                placement: "scroll".into(),
            },
            ChatItem {
                text: "你好 👋".into(),
                color: 0xffaabbccu32 as i32,
                placement: "top".into(),
            },
        ],
    }
}

impl From<sites::Page> for RoomPage {
    fn from(page: sites::Page) -> Self {
        Self {
            rooms: page.rooms.into_iter().map(Into::into).collect(),
            has_more: page.has_more,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CategoryInfo {
    pub id: String,
    pub parent_id: String,
    pub name: String,
    pub parent_name: String,
    pub icon: String,
}

impl From<sites::Category> for CategoryInfo {
    fn from(c: sites::Category) -> Self {
        Self {
            id: c.id,
            parent_id: c.parent_id,
            name: c.name,
            parent_name: c.parent_name,
            icon: c.icon,
        }
    }
}

fn page_number(page: i32) -> Result<u32, LiveError> {
    if page > 0 {
        Ok(page as u32)
    } else {
        Err(LiveError::InvalidInput)
    }
}

fn check(cancel: &AtomicBool) -> Result<(), LiveError> {
    if cancel.load(Ordering::Acquire) {
        Err(LiveError::Cancelled)
    } else {
        Ok(())
    }
}

/// 部分抖音分区只有临时封面，不能将地址写入 RoomInfo、历史或图片缓存。
#[derive(uniffi::Object)]
pub struct CardCover(sites::DirectoryCover);

#[uniffi::export]
impl CardCover {
    pub fn cache_key(&self) -> String {
        self.0.cache_key().to_owned()
    }
}

/// 一个请求作用域对应宿主的一次加载。取消不影响其他页面，也不能重置复用。
#[derive(Default, uniffi::Object)]
pub struct SiteRequest {
    cancel: AtomicBool,
    covers: Mutex<HashMap<String, Arc<CardCover>>>,
}

impl SiteRequest {
    fn directory_page(&self, mut page: sites::Page) -> Result<RoomPage, LiveError> {
        let mut covers = self.covers.lock().map_err(|_| LiveError::Storage)?;
        covers.clear();
        for room in &mut page.rooms {
            if let Some(cover) = room.directory_cover.take() {
                covers.insert(room.id.clone(), Arc::new(CardCover(cover)));
            }
        }
        Ok(page.into())
    }

    fn run<T>(
        &self,
        site: &str,
        load: impl FnOnce(&dyn LiveSite, &AtomicBool) -> Result<T, LiveError>,
    ) -> Result<T, LiveError> {
        check(&self.cancel)?;
        let site_impl = login::live_site(site)?;
        let result = load(site_impl.as_ref(), &self.cancel);
        // 读取到最后一个字节后仍可能被取消。该分支负责丢弃旧票据。
        check(&self.cancel)?;
        result
    }
}

#[uniffi::export]
impl SiteRequest {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    /// 取走本次目录查询的临时图片句柄。取图使用独立请求，卡片离屏可以单独取消。
    pub fn take_card_covers(&self) -> Result<HashMap<String, Arc<CardCover>>, LiveError> {
        check(&self.cancel)?;
        let mut covers = self.covers.lock().map_err(|_| LiveError::Storage)?;
        Ok(std::mem::take(&mut *covers))
    }

    /// 取走单个房间（如关注预览）的临时图片句柄，不影响同一请求下其他房间的句柄。
    pub fn take_card_cover(&self, id: String) -> Result<Option<Arc<CardCover>>, LiveError> {
        check(&self.cancel)?;
        let mut covers = self.covers.lock().map_err(|_| LiveError::Storage)?;
        Ok(covers.remove(&id))
    }

    pub fn read_card_cover(&self, cover: &CardCover) -> Result<Vec<u8>, LiveError> {
        Ok(cover.0.read_image(&self.cancel)?)
    }

    pub fn recommend(&self, site: &str, page: i32) -> Result<RoomPage, LiveError> {
        self.run(site, |s, c| {
            self.directory_page(s.recommend(page_number(page)?, c)?)
        })
    }

    pub fn categories(&self, site: &str) -> Result<Vec<CategoryInfo>, LiveError> {
        self.run(site, |s, c| {
            Ok(s.categories(c)?.into_iter().map(Into::into).collect())
        })
    }

    pub fn category_rooms(
        &self,
        site: &str,
        category: CategoryInfo,
        page: i32,
    ) -> Result<RoomPage, LiveError> {
        self.run(site, |s, c| {
            let category = sites::Category {
                id: category.id,
                parent_id: category.parent_id,
                name: category.name,
                parent_name: category.parent_name,
                icon: category.icon,
            };
            self.directory_page(s.category_rooms(&category, page_number(page)?, c)?)
        })
    }

    pub fn search(&self, site: &str, keyword: &str, page: i32) -> Result<RoomPage, LiveError> {
        self.run(site, |s, c| {
            self.directory_page(s.search(keyword, page_number(page)?, c)?)
        })
    }

    pub fn search_anchors(
        &self,
        site: &str,
        keyword: &str,
        page: i32,
    ) -> Result<RoomPage, LiveError> {
        self.run(site, |s, c| {
            self.directory_page(s.search_anchors(keyword, page_number(page)?, c)?)
        })
    }

    /// 仅接受用户主动提交的分享内容。普通文本返回 None，非法或混合地址不回退到关键词搜索。
    pub fn resolve_share(&self, text: &str) -> Result<Option<RoomInfo>, LiveError> {
        check(&self.cancel)?;
        let Some(share) = sites::share::parse(text)? else {
            return Ok(None);
        };
        let site = share.site().to_owned();
        let id = share.resolve(&self.cancel)?;
        check(&self.cancel)?;
        Ok(Some(
            sites::Room {
                site,
                id,
                ..Default::default()
            }
            .into(),
        ))
    }

    pub fn room_detail(&self, site: &str, id: &str) -> Result<RoomInfo, LiveError> {
        self.run(site, |s, c| Ok(s.room_detail(id, c)?.into()))
    }

    pub fn live_status(&self, site: &str, id: &str) -> Result<bool, LiveError> {
        self.run(site, |s, c| Ok(s.live_status(id, c)?))
    }

    pub fn follow_status(&self, site: &str, id: &str) -> Result<FollowStatus, LiveError> {
        self.run(site, |s, c| {
            let mut preview = s.follow_preview(id, c)?;
            if let Some(cover) = preview.directory_cover.take() {
                let mut covers = self.covers.lock().map_err(|_| LiveError::Storage)?;
                covers.insert(id.to_owned(), Arc::new(CardCover(cover)));
            }
            Ok(FollowStatus {
                live: preview.live,
                started_at: preview.started_at,
                title: preview.title,
                cover: preview.cover,
                online: preview.online.map(|n| i64::try_from(n).unwrap_or(i64::MAX)),
            })
        })
    }

    pub fn open_room(&self, site: &str, id: &str) -> Result<RoomEntry, LiveError> {
        self.run(site, |s, c| {
            let (entry, additional) = s.open_ticket(id, c)?;
            RoomEntry::opened(entry, additional)
        })
    }

    pub fn select_quality(
        &self,
        ticket: &PlaybackTicket,
        quality_id: &str,
    ) -> Result<RoomEntry, LiveError> {
        self.run(ticket.site(), |s, c| {
            ticket.select(quality_id, |room, quality| s.streams(room, quality, c))
        })
    }
}
