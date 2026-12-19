//! 播放会话、时基换算和可取消的有界队列。控制器由单个调用方串行驱动。
#![deny(unsafe_code)]

mod memory;
mod queue;
mod session;
mod time;
mod video;

pub use memory::self_test;
pub use queue::{BoundedQueue, Cancellation};
pub use session::Session;
pub use time::{Clock, MonotonicClock, TimestampError, pts_micros};
pub use video::{ColorMatrix, Plane, Yuv420};

use std::{fmt, time::Duration};

/// 仅描述输入的生命周期。地址、凭据和帧引用均不进入事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Memory,
    Live,
    Pattern,
    Local,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum DecoderMode {
    #[default]
    Auto,
    Hardware,
    Software,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    Open(Source, DecoderMode),
    Switch(Source),
    Pause,
    Resume,
    SetVolume(f32),
    SetMuted(bool),
    Stop,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandError {
    InvalidState,
    InvalidVolume,
    DrainRequired,
    GenerationExhausted,
    SelfTestFailed,
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidState => "当前状态不允许此操作",
            Self::InvalidVolume => "音量必须是 0 到 1 之间的有限值",
            Self::DrainRequired => "请先读取待处理的事件再重试",
            Self::GenerationExhausted => "会话代号已耗尽",
            Self::SelfTestFailed => "内存输入与无窗口输出的自检结果不符",
        })
    }
}

impl std::error::Error for CommandError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Opening,
    Buffering,
    Playing,
    Paused,
    Reconnecting,
    Failed,
    Ended,
    Stopping,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Open,
    Read,
    Decode,
    Render,
    Audio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    IoTimeout,
    Network,
    NotFound,
    Tls,
    UnexpectedEof,
    Forbidden,
    UnsupportedCodec,
    DeviceLost,
    Decode,
    Render,
    AudioDevice,
    Cancelled,
    InvalidInput,
}

impl ErrorKind {
    /// 仅从固定描述创建错误，禁止把底层原始日志带入事件。
    fn description(self) -> &'static str {
        match self {
            Self::IoTimeout => "输入超时",
            Self::Network => "连接中断",
            Self::NotFound => "直播线路不存在",
            Self::Tls => "安全连接未通过验证",
            Self::UnexpectedEof => "直播连接提前结束",
            Self::Forbidden => "无权访问输入",
            Self::UnsupportedCodec => "不支持的编码",
            Self::DeviceLost => "图形设备丢失",
            Self::Decode => "解码失败",
            Self::Render => "渲染失败",
            Self::AudioDevice => "音频设备错误",
            Self::Cancelled => "已取消",
            Self::InvalidInput => "输入无效",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerError {
    pub stage: Stage,
    pub kind: ErrorKind,
    pub retryable: bool,
    pub native_code: Option<i32>,
    pub generation: u64,
    pub description: &'static str,
}

/// 后端报告的事实。Drained 表示已读到 EOF 且解码、声音和显示均已排空。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Tracks,
    DecoderChanged(DecoderMode),
    Data,
    /// 窗口隐藏时按时钟消费了视频帧，可以继续走时，未向显示设备提交。
    HiddenFrame,
    Presented,
    Underflow,
    Drained,
    Fault {
        stage: Stage,
        kind: ErrorKind,
        native_code: Option<i32>,
    },
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub presented: u64,
    pub underflows: u64,
    pub reconnects: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    StateChanged(State),
    Tracks,
    FirstPresented,
    DecoderChanged(DecoderMode),
    Buffering,
    SourceRefreshRequired,
    Stats(Stats),
    Ended,
    Error(PlayerError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub generation: u64,
    pub at: Duration,
    pub kind: EventKind,
}
