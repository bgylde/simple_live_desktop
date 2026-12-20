//! 移动平台的业务与流句柄。阻塞操作仅供宿主工作线程调用。
#![forbid(unsafe_code)]

uniffi::setup_scaffolding!();

mod android_douyu;
mod chat;
mod flv;
mod library;
mod login;
mod overlay;
mod playback;
#[cfg(test)]
mod tests;
mod webdav;

pub use chat::{ChatBatch, ChatItem, ChatReader};
pub use playback::{
    PlaybackTicket, QualityInfo, RoomEntry, SourceInfo, SourceVideoCodec, StreamReader,
};
use simple_live_sites::{self as sites, LiveSite, SiteError};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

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

fn service(site: &str) -> Result<&'static dyn LiveSite, LiveError> {
    match site {
        "bilibili" => Ok(&sites::Bilibili),
        "huya" => Ok(&sites::Huya),
        "douyin" => Ok(&sites::Douyin),
        "douyu" => Ok(&sites::Douyu),
        _ => Err(LiveError::InvalidInput),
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

/// 一个请求作用域对应宿主的一次加载。取消不影响其他页面，也不能重置复用。
#[derive(Default, uniffi::Object)]
pub struct SiteRequest {
    cancel: AtomicBool,
}

impl SiteRequest {
    fn run<T>(
        &self,
        site: &str,
        load: impl FnOnce(&dyn LiveSite, &AtomicBool) -> Result<T, LiveError>,
    ) -> Result<T, LiveError> {
        check(&self.cancel)?;
        let session = login::current(site)?;
        let service = match &session {
            Some(session) => session as &dyn LiveSite,
            None => service(site)?,
        };
        let result = load(service, &self.cancel);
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

    pub fn recommend(&self, site: &str, page: i32) -> Result<RoomPage, LiveError> {
        self.run(site, |s, c| Ok(s.recommend(page_number(page)?, c)?.into()))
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
            Ok(s.category_rooms(&category, page_number(page)?, c)?.into())
        })
    }

    pub fn search(&self, site: &str, keyword: &str, page: i32) -> Result<RoomPage, LiveError> {
        self.run(site, |s, c| {
            Ok(s.search(keyword, page_number(page)?, c)?.into())
        })
    }

    pub fn room_detail(&self, site: &str, id: &str) -> Result<RoomInfo, LiveError> {
        self.run(site, |s, c| Ok(s.room_detail(id, c)?.into()))
    }

    pub fn live_status(&self, site: &str, id: &str) -> Result<bool, LiveError> {
        self.run(site, |s, c| Ok(s.live_status(id, c)?))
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
