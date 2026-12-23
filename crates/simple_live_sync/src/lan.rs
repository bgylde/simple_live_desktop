//! Simple Live 局域网协议。只有显式开启的会话监听端口，所有传入数据都要经过
//! 用户预览和确认。HTTP 成功仅表示已放入收件箱，不代表已写入数据库。
mod client;
mod discovery;
mod server;
#[cfg(test)]
mod tests;

pub use client::{connect, send, send_account, send_bili_account};
use serde_json::Value;
use simple_live_exchange::List;
use simple_live_exchange::valid_tags;
use std::{
    fmt,
    net::{Ipv4Addr, SocketAddrV4},
    sync::{Arc, Mutex, mpsc},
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

const TIMEOUT: Duration = Duration::from_secs(12);
const LIMIT: usize = 8 * 1024 * 1024;
const ACCOUNT_LIMIT: usize = 16 * 1024;
const MAX_DEVICES: usize = 64;
const MAX_PENDING: usize = 4;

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
        // 地址只信任报文来源或用户输入，不接受对端重定向到其他设备。
        Some(Self {
            address,
            id: text("id")?,
            name: text("name")?,
            platform: text("type")?,
            version,
        })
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
        };
        crate::webdav::list_len(data, list).is_some()
    }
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
        Kind::DouyuAccount => cookie.contains("acf_uid=") && cookie.contains("acf_auth="),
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
    receiving: bool,
}

impl Session {
    /// 包含网卡枚举和端口绑定，应由后台线程调用。两种端口可单独工作。
    pub fn start() -> Result<Self, Error> {
        Self::start_with(Profile::default())
    }

    /// 使用指定的设备身份启动局域网接收和发现。
    pub fn start_with(profile: Profile) -> Result<Self, Error> {
        let (addresses, broadcasts) = discovery::interfaces();
        Self::bind(
            SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, HTTP_PORT),
            SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, UDP_PORT),
            addresses,
            broadcasts,
            profile.normalized(),
        )
    }

    fn bind(
        http: SocketAddrV4,
        udp: SocketAddrV4,
        addresses: Vec<Ipv4Addr>,
        broadcasts: Vec<SocketAddrV4>,
        profile: Profile,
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
            runtime.spawn(server::listen(listener, id, profile, tx));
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
}
