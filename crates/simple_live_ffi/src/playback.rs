use crate::{ChatReader, LiveError, RoomInfo, check};
use player_net::{Container, LiveStream, NetError, Stream};
use simple_live_sites::{self as sites, Interaction, Playback, Source};
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant, SystemTime};

#[cfg(test)]
mod tests;

#[derive(uniffi::Record)]
pub struct QualityInfo {
    pub id: String,
    pub label: String,
}

#[derive(uniffi::Record)]
pub struct SourceInfo {
    pub label: String,
    pub hls: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SourceVideoCodec {
    Unknown,
    Avc,
    Hevc,
}

/// 仅当站点允许预览且播放需进一步验证时，ticket 为空。
#[derive(uniffi::Record)]
pub struct RoomEntry {
    pub room: RoomInfo,
    pub qualities: Vec<QualityInfo>,
    pub sources: Vec<SourceInfo>,
    pub ticket: Option<Arc<PlaybackTicket>>,
}

/// 仅 Rust 持有含时效的媒体请求、请求头和互动凭据。
#[derive(uniffi::Object)]
pub struct PlaybackTicket {
    playback: Playback,
    chat: Option<Arc<Interaction>>,
    initial: Option<Arc<InitialSources>>,
}

/// 只在同一轮抖音进房派生的票据间共享。换档不延长有效期，未知签名时效也有上限。
struct InitialSources {
    room_id: String,
    created: Instant,
    wall_time: SystemTime,
    invalid: AtomicBool,
    lines: Vec<Source>,
}

impl InitialSources {
    const MAX_AGE: Duration = Duration::from_secs(60);

    fn capture(playback: &Playback, additional: Vec<Source>) -> Option<Arc<Self>> {
        let room = &playback.room;
        if room.site != "douyin" || !room.live || room.id.is_empty() || additional.is_empty() {
            return None;
        }
        let lines: Vec<_> = playback.sources.iter().cloned().chain(additional).collect();
        if lines.iter().any(|line| {
            line.stream.expired()
                || !playback
                    .qualities
                    .iter()
                    .any(|q| q.id == line.stream.quality_id())
        }) {
            return None;
        }
        Some(Arc::new(Self {
            room_id: room.id.clone(),
            created: Instant::now(),
            wall_time: SystemTime::now(),
            invalid: AtomicBool::new(false),
            lines,
        }))
    }

    fn lookup(&self, room: &sites::Room, id: &str) -> Option<Vec<Source>> {
        // Android 休眠期间单调时钟可能停走。墙钟回拨、任一线路过期都重新取整档，
        // 不将新旧响应混在一起，也不重排或重编号各档内的线路。
        if room.site != "douyin"
            || !room.live
            || room.id != self.room_id
            || self.invalid.load(Ordering::Acquire)
        {
            return None;
        }
        if self.created.elapsed() >= Self::MAX_AGE
            || !self
                .wall_time
                .elapsed()
                .is_ok_and(|age| age < Self::MAX_AGE)
            || self.lines.iter().any(|line| line.stream.expired())
        {
            self.invalid.store(true, Ordering::Release);
            return None;
        }
        let lines: Vec<_> = self
            .lines
            .iter()
            .filter(|line| line.stream.quality_id() == id)
            .cloned()
            .collect();
        (!lines.is_empty()).then_some(lines)
    }
}

impl TryFrom<sites::RoomEntry> for RoomEntry {
    type Error = LiveError;

    fn try_from(entry: sites::RoomEntry) -> Result<Self, LiveError> {
        Self::opened(entry, Vec::new())
    }
}

impl RoomEntry {
    pub(crate) fn opened(
        entry: sites::RoomEntry,
        additional: Vec<Source>,
    ) -> Result<Self, LiveError> {
        match entry {
            sites::RoomEntry::Preview(room) => Ok(Self {
                room: room.into(),
                qualities: Vec::new(),
                sources: Vec::new(),
                ticket: None,
            }),
            sites::RoomEntry::Playable(playback, chat) => PlaybackTicket {
                initial: InitialSources::capture(&playback, additional),
                playback,
                chat: chat.map(Arc::new),
            }
            .entry(),
        }
    }
}

impl PlaybackTicket {
    fn entry(self) -> Result<RoomEntry, LiveError> {
        if self.playback.sources.is_empty() {
            return Err(LiveError::Unsupported);
        }
        Ok(RoomEntry {
            room: self.playback.room.clone().into(),
            qualities: self
                .playback
                .qualities
                .iter()
                .map(|q| QualityInfo {
                    id: q.id.clone(),
                    label: q.label.clone(),
                })
                .collect(),
            sources: self
                .playback
                .sources
                .iter()
                .map(|source| SourceInfo {
                    label: source.label.clone(),
                    hls: source.stream.is_hls(),
                })
                .collect(),
            ticket: Some(Arc::new(self)),
        })
    }

    pub(crate) fn site(&self) -> &str {
        &self.playback.room.site
    }

    pub(crate) fn select(
        &self,
        quality_id: &str,
        refresh: impl FnOnce(&sites::Room, &sites::Quality) -> sites::SiteResult<Vec<Source>>,
    ) -> Result<RoomEntry, LiveError> {
        let quality = self
            .playback
            .qualities
            .iter()
            .find(|q| q.id == quality_id)
            .ok_or(LiveError::InvalidInput)?;
        let room = &self.playback.room;
        let (sources, initial) = match self
            .initial
            .as_ref()
            .and_then(|s| s.lookup(room, &quality.id))
        {
            Some(lines) => (lines, self.initial.clone()),
            None => (refresh(room, quality)?, None),
        };
        Self {
            playback: Playback {
                room: room.clone(),
                qualities: self.playback.qualities.clone(),
                sources,
            },
            initial,
            chat: self.chat.clone(),
        }
        .entry()
    }
}

/// 宿主仅在用户选择复制时提供系统剪贴板写入器。不得将内容存入页面状态、日志或历史。
#[uniffi::export(callback_interface)]
pub trait LinkClipboard: Send + Sync {
    fn write_link(&self, value: String) -> bool;
}

#[uniffi::export]
impl PlaybackTicket {
    pub fn copy_link(
        &self,
        index: i32,
        clipboard: Box<dyn LinkClipboard>,
    ) -> Result<bool, LiveError> {
        let source = self
            .playback
            .sources
            .get(index as usize)
            .ok_or(LiveError::InvalidInput)?;
        Ok(source
            .stream
            .copy_link_for_user(|value| clipboard.write_link(value.to_owned())))
    }

    pub fn live_started_at(&self) -> Option<i64> {
        self.playback.room.live_started_at
    }

    pub fn introduction(&self) -> String {
        self.playback.room.introduction.clone()
    }

    /// 站点声明的编码提示，顺序与本票据的 sources 和 reader(index) 一致。
    /// 不打开媒体，不返回地址、头部或原始字段。实际编码须由播放器核验。
    pub fn video_codecs(&self) -> Vec<SourceVideoCodec> {
        self.playback
            .sources
            .iter()
            .map(|source| match source.video_codec {
                sites::VideoCodec::Unknown => SourceVideoCodec::Unknown,
                sites::VideoCodec::Avc => SourceVideoCodec::Avc,
                sites::VideoCodec::Hevc => SourceVideoCodec::Hevc,
            })
            .collect()
    }

    /// 无 I/O。每条线路、每次重试必须创建新 reader，取消令牌相互独立。
    pub fn reader(&self, index: i32) -> Result<Arc<StreamReader>, LiveError> {
        let source = self
            .playback
            .sources
            .get(index as usize)
            .ok_or(LiveError::InvalidInput)?;
        Ok(Arc::new(StreamReader {
            source: source.stream.clone(),
            initial: self
                .initial
                .as_ref()
                .map(Arc::downgrade)
                .unwrap_or_default(),
            cancel: Arc::default(),
            state: Mutex::default(),
        }))
    }

    pub fn chat(&self) -> Result<Arc<ChatReader>, LiveError> {
        ChatReader::connect(self.site(), &self.playback.room.id, self.chat.as_deref())
    }
}

impl From<NetError> for LiveError {
    fn from(error: NetError) -> Self {
        match (error.kind(), error.code()) {
            ("cancelled", _) => Self::Cancelled,
            ("expired", _) | (_, Some(410)) => Self::Expired,
            ("forbidden", _) => Self::Forbidden,
            ("not_found", _) => Self::NotFound,
            ("timeout", _) => Self::Timeout,
            (_, Some(429)) => Self::RateLimited,
            ("invalid_input" | "unsupported" | "unsupported_codec", _) => Self::Unsupported,
            _ => Self::Network,
        }
    }
}

#[derive(uniffi::Object)]
pub struct StreamReader {
    source: LiveStream,
    initial: Weak<InitialSources>,
    cancel: Arc<AtomicBool>,
    state: Mutex<ReaderState>,
}

#[derive(Default)]
struct ReaderState {
    stream: Option<Stream>,
    failure: Option<NetError>,
}

impl StreamReader {
    /// Rust 原生播放器复用接收缓冲区。与 UniFFI read 共用取消、错误及分批读取逻辑。
    pub fn read_into(&self, buffer: &mut [u8]) -> Result<usize, LiveError> {
        check(&self.cancel)?;
        if buffer.is_empty() {
            return Err(LiveError::InvalidInput);
        }
        let len = buffer.len().min(64 * 1024);
        let mut state = self.state.try_lock().map_err(|_| LiveError::InvalidInput)?;
        let ReaderState { stream, failure } = &mut *state;
        let stream = stream.as_mut().ok_or(LiveError::InvalidInput)?;
        *failure = None;
        let result = if cfg!(any(
            target_os = "android",
            target_os = "ios",
            target_env = "ohos"
        )) {
            stream.read_batched(&mut buffer[..len])
        } else {
            stream.read(&mut buffer[..len])
        };
        let n = result.map_err(|error| {
            *failure = Some(error);
            self.observe_error(error.into())
        })?;
        check(&self.cancel)?;
        Ok(n)
    }

    // CDN 可能提前收回地址。仅阻止后续切档沿用同批线路，不重放请求或影响其他房间。
    fn observe_error(&self, error: LiveError) -> LiveError {
        if matches!(
            error,
            LiveError::Expired
                | LiveError::Forbidden
                | LiveError::RateLimited
                | LiveError::NotFound
        ) && let Some(initial) = self.initial.upgrade()
        {
            initial.invalid.store(true, Ordering::Release);
        }
        error
    }
}

#[uniffi::export]
impl StreamReader {
    /// 返回该读取器最近一次网络操作的失败分类。只输出网络层的固定枚举或状态码，
    /// 不暴露请求和响应内容，读取正在进行时不等待。
    pub fn failure_detail(&self) -> Option<String> {
        let error = self.state.try_lock().ok()?.failure?;
        if let Some(reason) = error.redirect_reason() {
            return Some(reason.into());
        }
        if let Some(status @ 100..=599) = error.code() {
            return Some(format!("http_{status}"));
        }
        match error.kind() {
            kind @ ("invalid_input" | "unsupported_codec" | "tls" | "network" | "timeout"
            | "expired") => Some(kind.into()),
            _ => None,
        }
    }

    /// 解封装器只看到无地址的连续字节。HLS 分片、重定向及请求头范围由 player-net 校验。
    pub fn open(&self) -> Result<String, LiveError> {
        check(&self.cancel)?;
        let mut state = self.state.try_lock().map_err(|_| LiveError::InvalidInput)?;
        if state.stream.is_some() {
            return Err(LiveError::InvalidInput);
        }
        state.failure = None;
        let stream = Stream::open(&self.source, self.cancel.clone()).map_err(|error| {
            state.failure = Some(error);
            self.observe_error(error.into())
        })?;
        check(&self.cancel)?;
        let name = match stream.container() {
            Container::Flv => "flv",
            Container::MpegTs => "mpegts",
            Container::FragmentedMp4 => "fmp4",
        };
        state.stream = Some(stream);
        Ok(name.to_string())
    }

    /// 上限 64 KiB，空数组表示 EOF。每次只传输压缩字节，不经 UI 线程。
    pub fn read(&self, max_bytes: i32) -> Result<Vec<u8>, LiveError> {
        check(&self.cancel)?;
        if max_bytes <= 0 {
            return Err(LiveError::InvalidInput);
        }
        let mut bytes = vec![0; max_bytes.min(64 * 1024) as usize];
        let n = self.read_into(&mut bytes)?;
        bytes.truncate(n);
        Ok(bytes)
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}
