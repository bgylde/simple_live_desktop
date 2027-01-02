//! Simple Live 局域网协议。只有显式开启的会话监听端口，所有传入数据都要经过
//! 用户预览和确认。HTTP 成功仅表示已放入收件箱，不代表已写入数据库。
mod client;
mod discovery;
mod server;
#[cfg(test)]
mod tests;

use crate::engine::SyncReport;
pub use client::{
    connect, exchange_v2, pull_account, send, send_account, send_bili_account, send_webdav_config,
};
use serde_json::Value;
use simple_live_exchange::List;
use simple_live_exchange::valid_tags;
use simple_live_store::{Store, SyncScope};
use std::{
    collections::VecDeque,
    fmt,
    net::{Ipv4Addr, SocketAddrV4},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use tokio::{
    net::{TcpListener, UdpSocket},
    runtime::Builder,
    sync::{mpsc as channel, oneshot},
};
use zeroize::{Zeroize, Zeroizing};

pub const HTTP_PORT: u16 = 23234;
pub const UDP_PORT: u16 = 23235;
pub const PROTOCOL_V2: u8 = 2;

const TIMEOUT: Duration = Duration::from_secs(12);
const EXCHANGE_V2_TIMEOUT: Duration = Duration::from_secs(30);
const LIMIT: usize = 8 * 1024 * 1024;
const EXCHANGE_V2_LIMIT: usize = 16 * 1024 * 1024;
const ACCOUNT_LIMIT: usize = 16 * 1024;
const WEBDAV_CONFIG_LIMIT: usize = 16 * 1024;
const MAX_DEVICES: usize = 64;
const MAX_PENDING: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub platform: String,
    pub version: String,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: "Simple Live".into(),
            platform: std::env::consts::OS.into(),
            version: env!("CARGO_PKG_VERSION").into(),
        }
    }
}

impl Profile {
    fn normalized(self) -> Self {
        let name: String = self
            .name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect();
        let platform: String = self
            .platform
            .trim()
            .to_ascii_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .take(32)
            .collect();
        let version: String = self
            .version
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(32)
            .collect();
        Self {
            name: if name.is_empty() {
                "Simple Live".into()
            } else {
                name
            },
            platform: if platform.is_empty() {
                std::env::consts::OS.into()
            } else {
                platform
            },
            version: if version.is_empty() {
                env!("CARGO_PKG_VERSION").into()
            } else {
                version
            },
        }
    }

    fn udp_name(&self) -> String {
        // 旧版 Dart 的 UDP 发现使用 String.fromCharCodes 读取字节，仅发送可见 ASCII。
        let ascii: String = self
            .name
            .chars()
            .filter(|c| matches!(c, ' '..='~'))
            .take(64)
            .collect();
        let trimmed = ascii.trim();
        if trimmed.is_empty() {
            "Simple Live".into()
        } else {
            trimmed.to_owned()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidAddress,
    Unavailable,
    Network,
    Timeout,
    Cancelled,
    DeviceChanged,
    InvalidData,
    Rejected,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidAddress => "请填写局域网 IPv4 地址，端口为 23234",
            Self::Unavailable => "无法启动局域网同步，请检查端口占用和网络权限",
            Self::Network => "连接失败，请确认两台设备在同一局域网并已开启同步",
            Self::Timeout => "连接超时，请检查网络和对方接收状态",
            Self::Cancelled => "操作已取消，如已发送请在对方设备核对结果",
            Self::DeviceChanged => "对端设备已变化，请重新连接",
            Self::InvalidData => "同步内容格式不兼容或超过大小限制",
            Self::Rejected => "对端未确认接收，请检查版本和待处理数据",
        })
    }
}

impl std::error::Error for Error {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub address: Ipv4Addr,
    pub id: String,
    pub name: String,
    pub platform: String,
    /// UDP 广播中没有版本号，连接后由 /info 提供。
    pub version: String,
    /// 协议版本：旧端为 1，支持 /sync/v2/exchange 的新端为 2。
    pub protocol: u8,
    pub capabilities: Vec<String>,
}

impl Device {
    fn parse(address: Ipv4Addr, json: &Value, info: bool) -> Option<Self> {
        let text = |key: &str| {
            let value = json[key].as_str()?.trim();
            (!value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control))
                .then(|| value.to_owned())
        };
        let version = if info {
            if json["port"] != HTTP_PORT {
                return None;
            }
            text("version")?
        } else {
            String::new()
        };
        let protocol = json["protocol"]
            .as_u64()
            .and_then(|v| u8::try_from(v).ok())
            .filter(|&v| v >= 1)
            .unwrap_or(1);
        let capabilities = json["capabilities"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .filter(|s| s.len() <= 32)
                    .map(str::to_owned)
                    .take(16)
                    .collect()
            })
            .unwrap_or_default();
        // 地址只信任报文来源或用户输入，不接受对端重定向到其他设备。
        Some(Self {
            address,
            id: text("id")?,
            name: text("name")?,
            platform: text("type")?,
            version,
            protocol,
            capabilities,
        })
    }

    pub fn supports_v2(&self) -> bool {
        self.protocol >= PROTOCOL_V2 || self.capabilities.iter().any(|c| c == "bidirectional")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanSyncMode {
    Bidirectional,
    PushMerge,
    PushOverlay,
}

#[derive(Clone, Debug)]
pub struct LanSyncedEvent {
    pub source: Ipv4Addr,
    pub device_name: String,
    pub report: SyncReport,
}

#[derive(Clone, Debug)]
pub struct LanApprovalInfo {
    pub source: Ipv4Addr,
    pub device_name: String,
    pub mode: LanSyncMode,
    pub scope: SyncScope,
}

#[derive(Clone, Debug)]
pub struct LanAccountPullInfo {
    pub source: Ipv4Addr,
    pub device_name: String,
    pub site: String,
}

struct PendingApproval {
    info: LanApprovalInfo,
    respond: oneshot::Sender<bool>,
}

struct PendingAccountPull {
    info: LanAccountPullInfo,
    respond: oneshot::Sender<Option<Zeroizing<String>>>,
}

pub struct IncomingWebDavConfig {
    pub url: String,
    pub username: String,
    pub password: Zeroizing<Vec<u8>>,
}

impl IncomingWebDavConfig {
    pub fn is_plain_http(&self) -> bool {
        crate::webdav::is_plain_http(&self.url)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Favorites,
    Tags,
    History,
    Keywords,
    BiliAccount,
    DouyuAccount,
    HuyaAccount,
    DouyinAccount,
    WebDavConfig,
}

impl Kind {
    pub const fn is_account(self) -> bool {
        matches!(
            self,
            Self::BiliAccount | Self::DouyuAccount | Self::HuyaAccount | Self::DouyinAccount
        )
    }

    pub const fn account_site(self) -> Option<&'static str> {
        match self {
            Self::BiliAccount => Some("bilibili"),
            Self::DouyuAccount => Some("douyu"),
            Self::HuyaAccount => Some("huya"),
            Self::DouyinAccount => Some("douyin"),
            _ => None,
        }
    }

    pub fn account_kind(site: &str) -> Option<Self> {
        match site {
            "bilibili" => Some(Self::BiliAccount),
            "douyu" => Some(Self::DouyuAccount),
            "huya" => Some(Self::HuyaAccount),
            "douyin" => Some(Self::DouyinAccount),
            _ => None,
        }
    }

    fn endpoint(self) -> &'static str {
        match self {
            Self::Favorites => "/sync/follow",
            Self::Tags => "/sync/tag",
            Self::History => "/sync/history",
            Self::Keywords => "/sync/blocked_word",
            Self::BiliAccount => "/sync/account/bilibili",
            Self::DouyuAccount => "/sync/account/douyu",
            Self::HuyaAccount => "/sync/account/huya",
            Self::DouyinAccount => "/sync/account/douyin",
            Self::WebDavConfig => "/sync/config/webdav",
        }
    }

    fn valid(self, data: &[u8]) -> bool {
        let list = match self {
            Self::Favorites => List::Favorites,
            Self::Tags => return valid_tags(data),
            Self::History => List::History,
            Self::Keywords => List::Keywords,
            Self::BiliAccount | Self::DouyuAccount | Self::HuyaAccount | Self::DouyinAccount => {
                return extract_account_cookie(self, data).is_some();
            }
            Self::WebDavConfig => return extract_webdav_config(data).is_some(),
        };
        crate::webdav::list_len(data, list).is_some()
    }
}

/// 从 `/sync/config/webdav` 请求体中提取并校验 WebDAV 地址和可选凭据。
pub fn extract_webdav_config(data: &[u8]) -> Option<IncomingWebDavConfig> {
    if data.is_empty() || data.len() > WEBDAV_CONFIG_LIMIT {
        return None;
    }
    let parsed: Value = serde_json::from_slice(data).ok()?;
    let obj = parsed.as_object()?;
    let raw_url = obj.get("url")?.as_str()?.trim();
    let url = crate::webdav::address(raw_url).ok()?;
    let username = obj
        .get("username")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let password = obj.get("password").and_then(Value::as_str).unwrap_or("");
    if username.len() > 1024
        || username.contains(':')
        || username.chars().any(char::is_control)
        || password.len() > 4096
        || password.chars().any(char::is_control)
    {
        return None;
    }
    if (username.is_empty()) != password.is_empty() {
        return None;
    }
    Some(IncomingWebDavConfig {
        url,
        username,
        password: Zeroizing::new(password.as_bytes().to_vec()),
    })
}

/// 从 `/sync/account/{site}` 请求体中提取并校验对应平台的最小 Cookie 字节。
pub fn extract_account_cookie(kind: Kind, data: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    if !kind.is_account() || data.is_empty() || data.len() > ACCOUNT_LIMIT {
        return None;
    }
    let parsed: Value = serde_json::from_slice(data).ok()?;
    let cookie = parsed.as_object()?.get("cookie")?.as_str()?.trim();
    if cookie.is_empty() || cookie.len() > ACCOUNT_LIMIT || cookie.chars().any(char::is_control) {
        return None;
    }
    let has_required = match kind {
        Kind::BiliAccount => cookie.contains("SESSDATA="),
        Kind::DouyuAccount => {
            let has = |name: &str| {
                cookie.split(';').any(|pair| {
                    pair.trim()
                        .split_once('=')
                        .is_some_and(|(key, value)| key == name && !value.is_empty())
                })
            };
            (has("acf_uid") && has("acf_auth"))
                || ((has("m_uid") || has("acf_uid")) && has("acf_jwt_token"))
        }
        Kind::HuyaAccount => {
            cookie.contains("yyuid=")
                && (cookie.contains("udb_passdata=") || cookie.contains("udb_biztoken="))
        }
        Kind::DouyinAccount => {
            cookie.contains("sessionid=")
                || cookie.contains("sessionid_ss=")
                || cookie.contains("ttwid=")
        }
        _ => false,
    };
    has_required.then(|| Zeroizing::new(cookie.as_bytes().to_vec()))
}

/// 从 `/sync/account/bilibili` 请求体中提取并校验只读 Cookie 字节。
pub fn extract_bili_cookie(data: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    extract_account_cookie(Kind::BiliAccount, data)
}

/// 不实现 Debug，避免将个人数据或凭据带入日志。overlay 只是发送方的建议。
pub struct Incoming {
    pub source: Ipv4Addr,
    pub kind: Kind,
    pub data: Vec<u8>,
    pub overlay: bool,
}

impl Drop for Incoming {
    fn drop(&mut self) {
        self.data.zeroize();
    }
}

type Devices = Arc<Mutex<Vec<Device>>>;

/// 只在局域网页面持有。释放句柄会通知专属线程终止监听及未完成的请求。
pub struct Session {
    _stop: oneshot::Sender<()>,
    addresses: Vec<Ipv4Addr>,
    devices: Devices,
    refresh: Option<channel::Sender<()>>,
    inbox: Mutex<mpsc::Receiver<Incoming>>,
    events: Arc<Mutex<VecDeque<LanSyncedEvent>>>,
    approvals: Arc<Mutex<VecDeque<PendingApproval>>>,
    account_pulls: Arc<Mutex<VecDeque<PendingAccountPull>>>,
    ask_before_write: Arc<AtomicBool>,
    receiving: bool,
}

impl Session {
    /// 包含网卡枚举和端口绑定，应由后台线程调用。两种端口可单独工作。
    pub fn start() -> Result<Self, Error> {
        Self::start_with(Profile::default())
    }

    /// 使用指定的设备身份启动局域网接收和发现（兼容模式，不自动写入数据库）。
    pub fn start_with(profile: Profile) -> Result<Self, Error> {
        let (addresses, broadcasts) = discovery::interfaces();
        Self::bind(
            SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, HTTP_PORT),
            SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, UDP_PORT),
            addresses,
            broadcasts,
            profile.normalized(),
            None,
            Arc::new(AtomicBool::new(false)),
        )
    }

    /// 使用设备身份与本地数据库启动 V2 局域网双向同步会话。
    /// 非覆盖的双向/合并请求默认直接入库并返回摘要（支持撤销）；可随时切换 `ask_before_write`。
    pub fn start_with_store(
        profile: Profile,
        store: Arc<Mutex<Store>>,
        ask_before_write: Arc<AtomicBool>,
    ) -> Result<Self, Error> {
        let (addresses, broadcasts) = discovery::interfaces();
        Self::bind(
            SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, HTTP_PORT),
            SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, UDP_PORT),
            addresses,
            broadcasts,
            profile.normalized(),
            Some(store),
            ask_before_write,
        )
    }

    fn bind(
        http: SocketAddrV4,
        udp: SocketAddrV4,
        addresses: Vec<Ipv4Addr>,
        broadcasts: Vec<SocketAddrV4>,
        profile: Profile,
        store: Option<Arc<Mutex<Store>>>,
        ask_before_write: Arc<AtomicBool>,
    ) -> Result<Self, Error> {
        let id = format!("{:08x}", getrandom::u32().map_err(|_| Error::Unavailable)?);
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Error::Unavailable)?;
        let (listener, socket) = runtime.block_on(async {
            let listener = TcpListener::bind(http).await.ok();
            let socket = UdpSocket::bind(udp)
                .await
                .ok()
                .filter(|s| s.set_broadcast(true).is_ok());
            (listener, socket)
        });
        if listener.is_none() && socket.is_none() {
            return Err(Error::Unavailable);
        }
        let receiving = listener.is_some();
        let (tx, rx) = mpsc::sync_channel(MAX_PENDING);
        let (stop, stopped) = oneshot::channel();
        let devices = Devices::default();
        let events: Arc<Mutex<VecDeque<LanSyncedEvent>>> = Arc::default();
        let approvals: Arc<Mutex<VecDeque<PendingApproval>>> = Arc::default();
        let account_pulls: Arc<Mutex<VecDeque<PendingAccountPull>>> = Arc::default();
        let refresh = socket.map(|socket| {
            let (tx, rx) = channel::channel(1);
            runtime.spawn(discovery::listen(
                socket,
                id.clone(),
                profile.clone(),
                devices.clone(),
                broadcasts,
                receiving,
                rx,
            ));
            tx
        });
        if let Some(listener) = listener {
            let state = server::ServerState {
                id,
                profile,
                inbox: tx,
                store,
                ask_before_write: ask_before_write.clone(),
                events: events.clone(),
                approvals: approvals.clone(),
                account_pulls: account_pulls.clone(),
            };
            runtime.spawn(server::listen(listener, state));
        }
        std::thread::Builder::new()
            .name("simple-live-lan".into())
            .spawn(move || {
                let _ = runtime.block_on(stopped);
            })
            .map_err(|_| Error::Unavailable)?;
        let session = Self {
            _stop: stop,
            devices,
            refresh,
            addresses,
            receiving,
            inbox: Mutex::new(rx),
            events,
            approvals,
            account_pulls,
            ask_before_write,
        };
        session.refresh();
        Ok(session)
    }

    pub fn addresses(&self) -> &[Ipv4Addr] {
        &self.addresses
    }

    pub fn receiving(&self) -> bool {
        self.receiving
    }

    pub fn discovering(&self) -> bool {
        self.refresh.is_some()
    }

    pub fn refresh(&self) {
        self.devices.lock().unwrap().clear();
        if let Some(refresh) = &self.refresh {
            let _ = refresh.try_send(());
        }
    }

    pub fn devices(&self) -> Vec<Device> {
        self.devices.lock().unwrap().clone()
    }

    pub fn try_recv(&self) -> Option<Incoming> {
        self.inbox.lock().unwrap().try_recv().ok()
    }

    pub fn set_ask_before_write(&self, ask: bool) {
        self.ask_before_write.store(ask, Ordering::Release);
    }

    pub fn ask_before_write(&self) -> bool {
        self.ask_before_write.load(Ordering::Acquire)
    }

    pub fn poll_synced_events(&self) -> Vec<LanSyncedEvent> {
        self.events.lock().unwrap().drain(..).collect()
    }

    pub fn peek_approval(&self) -> Option<LanApprovalInfo> {
        self.approvals
            .lock()
            .unwrap()
            .front()
            .map(|a| a.info.clone())
    }

    pub fn respond_approval(&self, allow: bool) -> bool {
        if let Some(pending) = self.approvals.lock().unwrap().pop_front() {
            let _ = pending.respond.send(allow);
            true
        } else {
            false
        }
    }

    pub fn peek_account_pull(&self) -> Option<LanAccountPullInfo> {
        self.account_pulls
            .lock()
            .unwrap()
            .front()
            .map(|p| p.info.clone())
    }

    pub fn respond_account_pull(&self, cookie: Option<Zeroizing<String>>) -> bool {
        if let Some(pending) = self.account_pulls.lock().unwrap().pop_front() {
            let _ = pending.respond.send(cookie);
            true
        } else {
            false
        }
    }
}
