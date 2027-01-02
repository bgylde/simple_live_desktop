//! 站点只读服务。阻塞调用必须由后台任务执行，取消后不再提交 UI 结果。
#![forbid(unsafe_code)]

pub mod account;
mod bilibili;
mod douyin;
mod douyu;
mod fields;
mod http;
mod huya;
mod quality;
pub mod share;

pub use account::{
    AccountError, AccountHub, AccountProfile, AccountSession, AccountState, BiliChatAuth,
    LoginPoll, QrLogin, SealedAccountStore, SiteId, WebLoginSpec,
};
pub use douyin::{DirectoryCover, Douyin, DouyinChat, DouyinGuest};
pub use douyu::{Douyu, DouyuAuth};
pub use huya::{Huya, HuyaAuth, huya_channel};
pub use quality::lower_playback_quality;

use std::{fmt, sync::Arc, sync::atomic::AtomicBool};

/// 按站点和可选已登录会话构造统一站点适配器。
pub fn authenticated_site(site: SiteId, session: Option<AccountSession>) -> Arc<dyn LiveSite> {
    match (site, session) {
        (SiteId::Bilibili, Some(s)) if s.site() == SiteId::Bilibili => Arc::new(s),
        (SiteId::Bilibili, _) => Arc::new(Bilibili),
        (SiteId::Douyu, Some(s)) if s.site() == SiteId::Douyu => Arc::new(Douyu::with_session(s)),
        (SiteId::Douyu, _) => Arc::new(Douyu),
        (SiteId::Huya, Some(s)) if s.site() == SiteId::Huya => Arc::new(Huya::with_session(s)),
        (SiteId::Huya, _) => Arc::new(Huya),
        (SiteId::Douyin, Some(s)) if s.site() == SiteId::Douyin => {
            Arc::new(Douyin::with_session(s))
        }
        (SiteId::Douyin, _) => Arc::new(Douyin::GUEST),
    }
}

/// 只用于线路排序。实际格式、位深和硬件支持由解封装器与解码器核验。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum VideoCodec {
    Avc,
    Hevc,
    Unknown,
}

impl VideoCodec {
    /// 明确声明了不支持的编码时拒绝该线路，缺少声明能否播放由各站点决定。
    fn declared(name: &str) -> Option<Self> {
        if ["h264", "avc", "avc1"]
            .iter()
            .any(|s| name.eq_ignore_ascii_case(s))
        {
            Some(Self::Avc)
        } else if ["hevc", "h265", "hvc1", "hev1"]
            .iter()
            .any(|s| name.eq_ignore_ascii_case(s))
        {
            Some(Self::Hevc)
        } else {
            None
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Room {
    pub site: String,
    pub id: String,
    pub title: String,
    pub anchor: String,
    pub cover: String,
    /// 仅目录卡片可携带。下载所需的临时参数不属于可持久化的房间字段。
    pub directory_cover: Option<DirectoryCover>,
    pub avatar: String,
    pub online: u64,
    pub live: bool,
    pub introduction: String,
    /// 平台给出的本场直播开始时间，Unix 秒。只在请求结果中使用。
    pub live_started_at: Option<i64>,
}

/// 按子分区扁平排列，父分区 ID 和名称用于分组显示。
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Category {
    pub id: String,
    pub parent_id: String,
    pub name: String,
    pub parent_name: String,
    pub icon: String,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Page {
    pub rooms: Vec<Room>,
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quality {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug)]
pub struct Source {
    pub label: String,
    pub stream: player_net::LiveStream,
    pub video_codec: VideoCodec,
}

/// 同一轮查询获得的开播数据。第一档为站点实际下发的档位。
pub struct Playback {
    pub room: Room,
    pub qualities: Vec<Quality>,
    pub sources: Vec<Source>,
}

/// 随进房响应传递的互动参数，只保留在当前会话，不写入房间元数据或历史。
pub enum Interaction {
    Bilibili(BiliChatAuth),
    Douyin(DouyinChat),
    DouyinFetch(DouyinGuest),
    Huya([u64; 3]),
    /// 弹幕频道仍由 YY 号注册，头条单独使用同场主播 UID。
    HuyaWithPresenter {
        channel: [u64; 3],
        presenter: u64,
    },
}

/// 仅在站点已公开房间资料而播放线路另需验证时，允许单独浏览。
/// 禁止将访问拒绝、无效响应或未开播转为此结果。
pub enum RoomEntry {
    Playable(Playback, Option<Interaction>),
    Preview(Room),
}

/// 不保留上游返回文本、地址、请求头、搜索词或房间元数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteError {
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
}

impl SiteError {
    pub fn kind(self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::InvalidInput => "invalid_input",
            Self::NotFound => "not_found",
            Self::Offline => "offline",
            Self::Forbidden => "forbidden",
            Self::VerificationRequired => "verification_required",
            Self::Expired => "expired",
            Self::Unsupported => "unsupported",
            Self::RateLimited => "rate_limited",
            Self::Timeout => "timeout",
            Self::Network => "network",
            Self::Malformed => "malformed",
        }
    }
}

impl fmt::Display for SiteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Cancelled => "已取消",
            Self::InvalidInput => "请检查房间号或查询条件",
            Self::NotFound => "房间不存在",
            Self::Offline => "房间未开播",
            Self::Forbidden => "当前访问受限，可能需要登录或授权",
            Self::VerificationRequired => "此平台的播放需要站点验证，请在原站打开",
            Self::Expired => "播放地址已过期",
            Self::Unsupported => "当前没有可播放的线路",
            Self::RateLimited => "站点限制了访问频率，请稍后再试",
            Self::Timeout => "站点请求超时",
            Self::Network => "网络连接失败",
            Self::Malformed => "站点响应异常",
        })
    }
}

impl std::error::Error for SiteError {}

pub type SiteResult<T> = Result<T, SiteError>;

/// 关注列表单次状态查询附带的实时预览信息。临时封面仅留存内存，不写入数据库。
#[derive(Clone, Default)]
pub struct FollowPreview {
    pub live: bool,
    pub started_at: Option<i64>,
    pub title: Option<String>,
    pub cover: Option<String>,
    pub directory_cover: Option<DirectoryCover>,
    pub online: Option<u64>,
}

/// 页码从 1 起。按用户选择即时查询流地址，不在列表或历史中保存播放凭据。
pub trait LiveSite: Send + Sync {
    fn id(&self) -> &'static str;
    fn categories(&self, cancel: &AtomicBool) -> SiteResult<Vec<Category>>;
    fn category_rooms(
        &self,
        category: &Category,
        page: u32,
        cancel: &AtomicBool,
    ) -> SiteResult<Page>;
    fn recommend(&self, page: u32, cancel: &AtomicBool) -> SiteResult<Page>;
    fn search(&self, keyword: &str, page: u32, cancel: &AtomicBool) -> SiteResult<Page>;
    /// 主播搜索可返回未开播的房间，不能用直播间标题搜索代替。
    fn search_anchors(&self, _: &str, _: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        http::check(cancel)?;
        Err(SiteError::Unsupported)
    }
    fn room_detail(&self, id: &str, cancel: &AtomicBool) -> SiteResult<Room>;
    /// 关注列表只需要开播状态。站点可省略额外的身份、头像等请求。
    fn live_status(&self, id: &str, cancel: &AtomicBool) -> SiteResult<bool> {
        let room = self.room_detail(id, cancel)?;
        if room.site != self.id() {
            return Err(SiteError::Malformed);
        }
        Ok(room.live)
    }
    /// 开播时长必须来自同一次状态查询，缺少开播时间时不追加请求。
    fn follow_status(&self, id: &str, cancel: &AtomicBool) -> SiteResult<(bool, Option<i64>)> {
        Ok((self.live_status(id, cancel)?, None))
    }
    /// 复用同一次状态查询返回的实时封面、标题和在线数；无额外网络请求。
    fn follow_preview(&self, id: &str, cancel: &AtomicBool) -> SiteResult<FollowPreview> {
        let (live, started_at) = self.follow_status(id, cancel)?;
        Ok(FollowPreview {
            live,
            started_at,
            ..Default::default()
        })
    }
    /// 同一响应能提供多种数据的站点覆盖此方法，后续换档仍获取新地址。
    fn start_playback(&self, id: &str, cancel: &AtomicBool) -> SiteResult<Playback> {
        http::check(cancel)?;
        let room = self.room_detail(id, cancel)?;
        if !room.live {
            return Err(SiteError::Offline);
        }
        let qualities = self.qualities(&room, cancel)?;
        let first = qualities.first().ok_or(SiteError::Unsupported)?;
        let sources = self.streams(&room, first, cancel)?;
        http::check(cancel)?;
        if sources.is_empty() {
            return Err(SiteError::Unsupported);
        }
        Ok(Playback {
            room,
            qualities,
            sources,
        })
    }
    /// 同一份房间响应已含互动参数时直接复用，避免弹幕重复请求整个房间页。
    fn start_with_interaction(
        &self,
        id: &str,
        cancel: &AtomicBool,
    ) -> SiteResult<(Playback, Option<Interaction>)> {
        self.start_playback(id, cancel)
            .map(|playback| (playback, None))
    }
    fn open_room(&self, id: &str, cancel: &AtomicBool) -> SiteResult<RoomEntry> {
        self.start_with_interaction(id, cancel)
            .map(|(playback, chat)| RoomEntry::Playable(playback, chat))
    }
    /// 仅供本次播放票据使用。若进房响应已授权其他档位，按原顺序附上对应线路。
    /// 每条线路保留站点下发的 quality_id，禁止为填充这份列表发起额外请求。
    fn open_ticket(&self, id: &str, cancel: &AtomicBool) -> SiteResult<(RoomEntry, Vec<Source>)> {
        self.open_room(id, cancel).map(|entry| (entry, Vec::new()))
    }
    fn qualities(&self, room: &Room, cancel: &AtomicBool) -> SiteResult<Vec<Quality>>;
    fn streams(
        &self,
        room: &Room,
        quality: &Quality,
        cancel: &AtomicBool,
    ) -> SiteResult<Vec<Source>>;
}

#[derive(Clone, Copy, Default)]
pub struct Bilibili;
