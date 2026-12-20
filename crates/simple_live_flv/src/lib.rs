//! 增量解封装 FLV 中的 AVC、HEVC 与 AAC-LC。每次只返回一个事件，不持有输出队列。
//! 调用方应反复调用 Demuxer::next 直到 Ok(None)，在确认输入结束时调用 finish。
#![forbid(unsafe_code)]

mod codec;
mod video;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub use codec::{AacConfig, AvcConfig, HevcConfig};

/// FLV 的 DTS 与合成时间均以毫秒表示。
pub const TIMESCALE: u32 = 1_000;
pub const MAX_VIDEO_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_AUDIO_BYTES: usize = 512 * 1024;
pub const MAX_SCRIPT_BYTES: usize = 1024 * 1024;
pub const MAX_CONFIG_BYTES: usize = 64 * 1024;
const MAX_HEADER_BYTES: usize = 64 * 1024;
const COPY_STEP: usize = 64 * 1024;
const MAX_DTS_GAP_MS: i64 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Cancelled,
    Finished,
    Truncated,
    InvalidHeader,
    InvalidTag,
    WrongPreviousSize,
    SizeLimit,
    UnsupportedCodec,
    UnsupportedConfig,
    InvalidConfig,
    MissingConfig,
    InvalidSample,
    InvalidKeyframe,
    TimestampOverflow,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FLV {self:?}")
    }
}
impl std::error::Error for Error {}

#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    fn check(&self) -> Result<(), Error> {
        if self.0.load(Ordering::Acquire) {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tracks {
    /// 文件头声明的音轨。部分直播未标记，后续仍可能出现合法的 AAC 配置和样本。
    pub audio: bool,
    pub video: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Track {
    Audio,
    Video,
}

/// 视频为四字节起始码的 Annex B，音频为去掉 FLV 包头的原始 AAC。
/// 数据按解码顺序发出。只有通过 AVC IDR 或 HEVC IRAP 校验的视频样本会标记为关键帧。
#[derive(PartialEq, Eq)]
pub struct Sample {
    pub track: Track,
    pub config_id: u64,
    pub timeline: u64,
    pub dts_ms: i64,
    pub pts_ms: i64,
    pub keyframe: bool,
    pub data: Vec<u8>,
}

#[derive(PartialEq, Eq)]
pub enum Event {
    Header(Tracks),
    AvcConfig { id: u64, config: Arc<AvcConfig> },
    HevcConfig { id: u64, config: Arc<HevcConfig> },
    AacConfig { id: u64, config: Arc<AacConfig> },
    Sample(Sample),
    VideoEnd,
}

// 诊断和断言均避免输出流内字节。
impl std::fmt::Debug for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Header(tracks) => tracks.fmt(f),
            Self::AvcConfig { id, .. } => f.debug_tuple("AvcConfig").field(id).finish(),
            Self::HevcConfig { id, .. } => f.debug_tuple("HevcConfig").field(id).finish(),
            Self::AacConfig { id, .. } => f.debug_tuple("AacConfig").field(id).finish(),
            Self::VideoEnd => f.write_str("VideoEnd"),
            Self::Sample(s) => f
                .debug_struct("Sample")
                .field("track", &s.track)
                .field("config_id", &s.config_id)
                .field("timeline", &s.timeline)
                .field("dts_ms", &s.dts_ms)
                .field("pts_ms", &s.pts_ms)
                .field("keyframe", &s.keyframe)
                .field("size", &s.data.len())
                .finish(),
        }
    }
}

#[derive(Default)]
struct Timeline {
    anchor: Option<i64>,
    last_audio: Option<i64>,
    last_video: Option<i64>,
    id: u64,
}

impl Timeline {
    fn advance(&mut self, track: Track, raw: u32) -> Result<(i64, bool), Error> {
        // 以最近一个媒体包所在的 32 位周期为基准。两条轨可以交错跨越回绕点。
        let anchor = self.anchor.unwrap_or(i64::from(raw));
        let delta = raw.wrapping_sub(anchor as u32) as i32;
        let now = anchor
            .checked_add(i64::from(delta))
            .ok_or(Error::TimestampOverflow)?;
        let last = match track {
            Track::Audio => self.last_audio,
            Track::Video => self.last_video,
        };
        let reset =
            last.is_some_and(|last| now < last || now.abs_diff(last) > MAX_DTS_GAP_MS as u64);
        if reset {
            self.id = self.id.checked_add(1).ok_or(Error::TimestampOverflow)?;
            self.last_audio = None;
            self.last_video = None;
        }
        self.anchor = Some(now);
        match track {
            Track::Audio => self.last_audio = Some(now),
            Track::Video => self.last_video = Some(now),
        }
        Ok((now, reset))
    }
}

#[derive(Default)]
struct Streams {
    audio: Option<Arc<AacConfig>>,
    video: Option<video::Config>,
    audio_id: u64,
    video_id: u64,
    need_keyframe: bool,
    clock: Timeline,
}

impl Streams {
    fn audio(&mut self, data: &[u8], raw: u32) -> Result<Option<Event>, Error> {
        let [format, packet, payload @ ..] = data else {
            return Err(Error::InvalidTag);
        };
        if format >> 4 != 10 {
            return Err(Error::UnsupportedCodec);
        }
        match packet {
            0 => {
                let config = codec::aac(payload)?;
                if self.audio.as_deref() == Some(&config) {
                    return Ok(None);
                }
                self.audio_id = self.audio_id.checked_add(1).ok_or(Error::SizeLimit)?;
                let config = Arc::new(config);
                self.audio = Some(config.clone());
                Ok(Some(Event::AacConfig {
                    id: self.audio_id,
                    config,
                }))
            }
            1 if !payload.is_empty() => {
                if self.audio.is_none() {
                    return Err(Error::MissingConfig);
                }
                let (dts_ms, reset) = self.clock.advance(Track::Audio, raw)?;
                self.need_keyframe |= reset;
                Ok(Some(Event::Sample(Sample {
                    track: Track::Audio,
                    config_id: self.audio_id,
                    timeline: self.clock.id,
                    dts_ms,
                    pts_ms: dts_ms,
                    keyframe: false,
                    data: payload.to_vec(),
                })))
            }
            _ => Err(Error::InvalidSample),
        }
    }
}

fn u24(bytes: &[u8]) -> usize {
    (usize::from(bytes[0]) << 16) | (usize::from(bytes[1]) << 8) | usize::from(bytes[2])
}

#[derive(Clone, Copy, Default)]
enum State {
    #[default]
    Header,
    HeaderTail(usize, Tracks),
    Tag,
    Script {
        size: usize,
        remaining: usize,
    },
    Payload {
        kind: u8,
        size: usize,
        raw: u32,
    },
    Failed(Error),
    Finished,
}

impl State {
    fn required(self) -> Result<usize, Error> {
        match self {
            Self::Header => Ok(9),
            Self::HeaderTail(len, _) => Ok(len),
            Self::Tag => Ok(11),
            Self::Script { .. } => Ok(4), // 跳过脚本正文后只读取 PreviousTagSize
            Self::Payload { size, .. } => Ok(size + 4),
            Self::Failed(error) => Err(error),
            Self::Finished => Err(Error::Finished),
        }
    }
}

#[derive(Default)]
pub struct Demuxer {
    state: State,
    pending: Vec<u8>,
    tracks: Option<Tracks>,
    streams: Streams,
    cancel: Cancellation,
}

impl Demuxer {
    pub fn new() -> Self {
        Self::default()
    }

    /// 跨线程取消只置位，不等待解析线程，也不负责中断上游网络读取。
    pub fn cancellation(&self) -> Cancellation {
        self.cancel.clone()
    }

    /// 只读取解封装器已经记录的终止错误。等待分片和正常结束均无错误。
    pub fn failure(&self) -> Option<Error> {
        match self.state {
            State::Failed(error) => Some(error),
            _ => None,
        }
    }

    /// 游标指向尚未消费的输入。Ok(None) 表示需要更多输入，不表示 EOF。
    /// 失败后丢弃状态，调用方应为新线路创建独立实例。
    pub fn next(&mut self, input: &mut &[u8]) -> Result<Option<Event>, Error> {
        let result = self.read(input);
        if let Err(error) = result {
            self.fail(error);
        }
        result
    }

    fn read(&mut self, input: &mut &[u8]) -> Result<Option<Event>, Error> {
        loop {
            let required = self.state.required()?;
            self.cancel.check()?;
            if let State::Script { remaining, .. } = &mut self.state {
                let skip = input.len().min(*remaining);
                *input = &input[skip..];
                *remaining -= skip;
            }
            // 输入块内完整的头部和标签直接借用原切片，只有跨块的内容需要暂存。
            let event = if self.pending.is_empty() && input.len() >= required {
                let (buf, rest) = input.split_at(required);
                *input = rest;
                self.complete(buf)?
            } else {
                if input.is_empty() {
                    return Ok(None);
                }
                let take = (required - self.pending.len())
                    .min(input.len())
                    .min(COPY_STEP);
                if self.pending.capacity() < required {
                    self.pending.reserve_exact(required - self.pending.len());
                }
                let (part, rest) = input.split_at(take);
                self.pending.extend_from_slice(part);
                *input = rest;
                if self.pending.len() < required {
                    continue;
                }
                self.cancel.check()?;
                let mut buf = std::mem::take(&mut self.pending);
                let event = self.complete(&buf)?;
                buf.clear();
                self.pending = buf;
                event
            };
            self.cancel.check()?;
            if event.is_some() {
                return Ok(event);
            }
        }
    }

    fn complete(&mut self, buf: &[u8]) -> Result<Option<Event>, Error> {
        match self.state {
            State::Header => {
                if &buf[..4] != b"FLV\x01" || buf[4] & !5 != 0 || buf[4] == 0 {
                    return Err(Error::InvalidHeader);
                }
                let offset = u32::from_be_bytes([buf[5], buf[6], buf[7], buf[8]]) as usize;
                if !(9..=MAX_HEADER_BYTES).contains(&offset) {
                    return Err(Error::InvalidHeader);
                }
                let tracks = Tracks {
                    audio: buf[4] & 4 != 0,
                    video: buf[4] & 1 != 0,
                };
                self.state = State::HeaderTail(offset - 9 + 4, tracks);
            }
            State::HeaderTail(len, tracks) => {
                if buf[len - 4..] != [0; 4] {
                    return Err(Error::WrongPreviousSize);
                }
                self.tracks = Some(tracks);
                self.state = State::Tag;
                return Ok(Some(Event::Header(tracks)));
            }
            State::Tag => {
                let tracks = self.tracks.ok_or(Error::InvalidHeader)?;
                let kind = buf[0];
                let limit = match kind {
                    // 虎牙部分线路的头只声明视频。音频仍须通过 AAC 配置和标签边界检查。
                    8 => MAX_AUDIO_BYTES,
                    9 if tracks.video => MAX_VIDEO_BYTES,
                    18 => MAX_SCRIPT_BYTES,
                    _ => return Err(Error::InvalidTag),
                };
                let size = u24(&buf[1..4]);
                if size > limit {
                    return Err(Error::SizeLimit);
                }
                if size == 0 || buf[8..11] != [0; 3] {
                    return Err(Error::InvalidTag);
                }
                self.state = if kind == 18 {
                    State::Script {
                        size,
                        remaining: size,
                    }
                } else {
                    let raw = u32::from_be_bytes([buf[7], buf[4], buf[5], buf[6]]);
                    State::Payload { kind, size, raw }
                };
            }
            State::Script { size, .. } => {
                if buf != ((size + 11) as u32).to_be_bytes() {
                    return Err(Error::WrongPreviousSize);
                }
                self.state = State::Tag;
            }
            State::Payload { kind, size, raw } => {
                if buf[size..] != ((size + 11) as u32).to_be_bytes() {
                    return Err(Error::WrongPreviousSize);
                }
                self.state = State::Tag;
                let data = &buf[..size];
                return match kind {
                    8 => self.streams.audio(data, raw),
                    9 => self.streams.video(data, raw, &self.cancel),
                    _ => Err(Error::InvalidTag),
                };
            }
            State::Failed(error) => return Err(error),
            State::Finished => return Err(Error::Finished),
        }
        Ok(None)
    }

    /// 仅在文件头或完整标签边界确认结束。直播断流是否需要重试由会话层决定。
    pub fn finish(&mut self) -> Result<(), Error> {
        let error = match self.state {
            State::Finished => return Ok(()),
            State::Failed(error) => return Err(error),
            _ if self.cancel.check().is_err() => Error::Cancelled,
            State::Tag if self.pending.is_empty() => {
                self.state = State::Finished;
                self.release();
                return Ok(());
            }
            _ => Error::Truncated,
        };
        self.fail(error);
        Err(error)
    }

    fn fail(&mut self, error: Error) {
        if !matches!(self.state, State::Finished | State::Failed(_)) {
            self.state = State::Failed(error);
            self.release();
        }
    }

    fn release(&mut self) {
        self.pending = Vec::new();
        self.streams = Streams::default();
    }
}

#[cfg(test)]
mod tests;
