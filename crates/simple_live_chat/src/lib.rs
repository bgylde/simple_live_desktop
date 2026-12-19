//! 可随房间销毁的只读互动连接。网络与解压均不在视频和 UI 线程执行。
#![forbid(unsafe_code)]

mod avatar;
mod client;
pub mod douyin;
mod douyu;
mod huya;
mod protocol;
mod super_chat;
#[cfg(test)]
mod tests;

pub use avatar::NoticeAvatar;
pub use super_chat::bilibili_super_chats;

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use tokio::sync::{oneshot, watch};

/// 平台明确指定的弹幕展示位置，未知模式继续滚动。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    #[default]
    Scroll,
    Top,
    Bottom,
}

/// 服务端时间为 Unix 秒，金额单位为元，颜色为 0xRRGGBB。
#[derive(Clone, PartialEq, Eq)]
pub enum Message {
    Danmaku {
        placement: Placement,
        user: String,
        text: String,
        color: u32,
    },
    SuperChat {
        /// 站点的留言 ID，作用域限定到房间。缺失时不能用发送者 UID 替代。
        id: Option<u64>,
        avatar: Option<NoticeAvatar>,
        user: String,
        text: String,
        price: u32,
        start_time: u64,
        end_time: u64,
        color: u32,
        bottom_color: u32,
    },
    /// 平台推送的热度值，不代表实际在线人数。
    Popularity(u32),
}

impl fmt::Debug for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Danmaku { .. } => "Danmaku(..)",
            Self::SuperChat { .. } => "SuperChat(..)",
            Self::Popularity(_) => "Popularity(..)",
        })
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum State {
    Connecting,
    Connected,
    Reconnecting,
    Failed(Error),
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Error {
    Cancelled,
    InvalidRoom,
    Unavailable,
    Denied,
    Network,
    Timeout,
    Protocol,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Cancelled => "已取消",
            Self::InvalidRoom => "无效的弹幕房间号",
            Self::Unavailable => "无法启动弹幕服务",
            Self::Denied => "平台拒绝了弹幕连接",
            Self::Network => "弹幕网络连接中断",
            Self::Timeout => "弹幕连接超时",
            Self::Protocol => "无法识别弹幕数据",
        })
    }
}

impl std::error::Error for Error {}

const QUEUE: usize = 256;

fn room_number(room_id: &str) -> Result<u64, Error> {
    if room_id.is_empty()
        || room_id.len() > 20
        || room_id.starts_with('0')
        || !room_id.bytes().all(|c| c.is_ascii_digit())
    {
        return Err(Error::InvalidRoom);
    }
    room_id.parse().map_err(|_| Error::InvalidRoom)
}

/// 每个房间独占一个接收端。切换房间时丢弃旧 Chat 即会取消请求并隔离旧消息。
pub struct Chat {
    // Sender 首先析构，唤醒工作线程，无需在 GPUI 或解码线程 join。
    _cancel: oneshot::Sender<()>,
    messages: mpsc::Receiver<Message>,
    state: watch::Receiver<State>,
    dropped: Arc<AtomicU64>,
}

struct Events {
    messages: mpsc::SyncSender<Message>,
    state: watch::Sender<State>,
    dropped: Arc<AtomicU64>,
}

impl Events {
    fn publish(&self, message: Message) {
        if let Err(mpsc::TrySendError::Full(_)) = self.messages.try_send(message) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl Chat {
    /// 只接受房间详情返回的实际 B 站房间号。成功表示工作线程已启动。
    pub fn connect(room_id: &str) -> Result<Self, Error> {
        Self::start(client::Target::Bilibili(room_number(room_id)?))
    }

    /// 访客方式订阅虎牙房间。参数为站点层返回的数字 profileRoom。
    pub fn huya(room_id: &str) -> Result<Self, Error> {
        Self::start(client::Target::Huya(room_number(room_id)?, None))
    }

    /// 首次订阅复用同次进房获得的主播、频道和子频道，断线后按房间号刷新。
    pub fn huya_channel(room_id: &str, channel: [u64; 3]) -> Result<Self, Error> {
        Self::start(client::Target::Huya(
            room_number(room_id)?,
            Some(huya::join(channel)?),
        ))
    }

    /// 访客方式订阅斗鱼房间。参数为站点层返回的真实数字房间号。
    pub fn douyu(room_id: &str) -> Result<Self, Error> {
        Self::start(client::Target::Douyu(room_number(room_id)?))
    }

    /// 仅供站点适配器取得官方完整匿名 WSS 地址后调用。房间号用本场直播的
    /// room.id_str，不能用稳定的 web_rid。请勿传入用户复制的地址或持久化地址。
    /// 无端点时调用方应提示互动暂不可用，不尝试构造签名或复用登录会话。
    pub fn douyin(internal_room_id: &str, endpoint: &str) -> Result<Self, Error> {
        let endpoint =
            douyin::Endpoint::new(internal_room_id, endpoint).map_err(|error| match error {
                simple_live_sites::SiteError::InvalidInput => Error::InvalidRoom,
                _ => Error::Denied,
            })?;
        Self::douyin_guest(&endpoint)
    }

    /// 使用进房时已校验过的同场访客端点。无端点时由上层仅播放视频。
    pub fn douyin_guest(endpoint: &simple_live_sites::DouyinChat) -> Result<Self, Error> {
        Self::start(client::Target::Douyin(endpoint.clone()))
    }

    /// 复用本次进房的匿名身份，按服务器给出的游标和间隔读取互动消息。
    pub fn douyin_fetch(guest: &simple_live_sites::DouyinGuest) -> Result<Self, Error> {
        Self::subscribe(client::Transport::DouyinFetch(guest.clone()))
    }

    fn start(target: client::Target) -> Result<Self, Error> {
        Self::subscribe(client::Transport::Socket(target))
    }

    fn subscribe(target: client::Transport) -> Result<Self, Error> {
        let (chat, events, cancel) = Self::channel();
        std::thread::Builder::new()
            .name("simple_live_chat".into())
            .spawn(move || {
                let verify = matches!(target, client::Transport::Socket(client::Target::Douyu(_)))
                    && std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_GUEST_EXIT")
                        .is_some_and(|s| s == "1");
                client::run(target, events, cancel);
                if verify {
                    // 测试进程须在关闭主窗口之前收到。取消请求本身不代表网络任务已返回。
                    println!("preview_worker_returned");
                }
            })
            .map_err(|_| Error::Unavailable)?;
        Ok(chat)
    }

    fn channel() -> (Self, Events, oneshot::Receiver<()>) {
        let (stop, cancel) = oneshot::channel();
        let (tx, messages) = mpsc::sync_channel(QUEUE);
        let (status, state) = watch::channel(State::Connecting);
        let dropped = Arc::new(AtomicU64::new(0));
        let events = Events {
            messages: tx,
            state: status,
            dropped: dropped.clone(),
        };
        (
            Self {
                _cancel: stop,
                messages,
                state,
                dropped,
            },
            events,
            cancel,
        )
    }

    pub fn try_recv(&self) -> Option<Message> {
        self.messages.try_recv().ok()
    }

    pub fn state(&self) -> State {
        *self.state.borrow()
    }

    /// 本次连接因消费端积压未能入队的消息数。
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}
