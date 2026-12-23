//! 单个读流线程按顺序消费配置和压缩包。控制线程可随时取消。
use super::{LiveError, check};
use simple_live_flv::{Cancellation, Demuxer, Error, Event, TIMESCALE, Track};
use std::sync::{
    Arc, Mutex, MutexGuard, TryLockError,
    atomic::{AtomicBool, Ordering},
};

const MAX_INPUT: usize = 64 * 1024;
const MAX_EVENTS: usize = 64;
const US_PER_TICK: i64 = 1_000_000 / TIMESCALE as i64;

#[derive(uniffi::Enum)]
pub enum FlvEvent {
    Header {
        audio: bool,
        video: bool,
    },
    AvcConfig {
        id: i64,
        width: i32,
        height: i32,
        sps: Vec<u8>,
        pps: Vec<u8>,
    },
    AacConfig {
        id: i64,
        sample_rate: i32,
        channels: i32,
        asc: Vec<u8>,
    },
    /// 微秒时间戳带符号。timeline 改变时需刷新音视频队列和时钟。
    Sample {
        video: bool,
        config_id: i64,
        timeline: i64,
        dts_us: i64,
        pts_us: i64,
        keyframe: bool,
        data: Vec<u8>,
    },
    /// 当前视频序列结束，仍可有后续音频和新的视频序列。
    VideoEnd,
    /// 单层 4:2:0，各参数集带四字节 Annex B 起始码。与 AVC 共用视频配置编号。
    HevcConfig {
        id: i64,
        width: i32,
        height: i32,
        bit_depth: i32,
        vps: Vec<u8>,
        sps: Vec<u8>,
        pps: Vec<u8>,
    },
}

#[derive(uniffi::Record)]
pub struct FlvBatch {
    pub events: Vec<FlvEvent>,
    /// 为 true 时须先调用 drain()，不可再次提交或结束输入。
    pub more: bool,
}

fn error(e: Error) -> LiveError {
    match e {
        Error::Cancelled => LiveError::Cancelled,
        Error::Finished => LiveError::InvalidInput,
        Error::UnsupportedCodec | Error::UnsupportedConfig => LiveError::Unsupported,
        _ => LiveError::Malformed,
    }
}

// 只允许固定代码跨过绑定边界。取消与调用顺序错误不属于媒体解析故障。
fn failure_code(e: Error) -> Option<&'static str> {
    Some(match e {
        Error::Cancelled | Error::Finished => return None,
        Error::Truncated => "flv_truncated",
        Error::InvalidHeader => "flv_invalid_header",
        Error::InvalidTag => "flv_invalid_tag",
        Error::WrongPreviousSize => "flv_previous_size",
        Error::SizeLimit => "flv_size_limit",
        Error::UnsupportedCodec => "flv_unsupported_codec",
        Error::UnsupportedConfig => "flv_unsupported_config",
        Error::InvalidConfig => "flv_invalid_config",
        Error::MissingConfig => "flv_missing_config",
        Error::InvalidSample => "flv_invalid_sample",
        Error::InvalidKeyframe => "flv_invalid_keyframe",
        Error::TimestampOverflow => "flv_timestamp_overflow",
    })
}

fn id64(id: u64) -> Result<i64, LiveError> {
    i64::try_from(id).map_err(|_| LiveError::Malformed)
}

fn micros(ms: i64) -> Result<i64, LiveError> {
    ms.checked_mul(US_PER_TICK).ok_or(LiveError::Malformed)
}

impl TryFrom<Event> for FlvEvent {
    type Error = LiveError;

    fn try_from(event: Event) -> Result<Self, LiveError> {
        Ok(match event {
            Event::Header(tracks) => Self::Header {
                audio: tracks.audio,
                video: tracks.video,
            },
            Event::VideoEnd => Self::VideoEnd,
            Event::AvcConfig { id, config } => Self::AvcConfig {
                id: id64(id)?,
                width: config.width.try_into().map_err(|_| LiveError::Malformed)?,
                height: config.height.try_into().map_err(|_| LiveError::Malformed)?,
                sps: config.sps.clone(),
                pps: config.pps.clone(),
            },
            Event::HevcConfig { id, config } => Self::HevcConfig {
                id: id64(id)?,
                width: config.width.try_into().map_err(|_| LiveError::Malformed)?,
                height: config.height.try_into().map_err(|_| LiveError::Malformed)?,
                bit_depth: config.bit_depth.into(),
                vps: config.vps.clone(),
                sps: config.sps.clone(),
                pps: config.pps.clone(),
            },
            Event::AacConfig { id, config } => Self::AacConfig {
                id: id64(id)?,
                sample_rate: config
                    .sample_rate
                    .try_into()
                    .map_err(|_| LiveError::Malformed)?,
                channels: config.channels.into(),
                asc: config.asc.clone(),
            },
            Event::Sample(sample) => Self::Sample {
                video: sample.track == Track::Video,
                config_id: id64(sample.config_id)?,
                timeline: id64(sample.timeline)?,
                dts_us: micros(sample.dts_ms)?,
                pts_us: micros(sample.pts_ms)?,
                keyframe: sample.keyframe,
                data: sample.data,
            },
        })
    }
}

impl FlvEvent {
    fn bytes(&self) -> usize {
        match self {
            Self::Header { .. } | Self::VideoEnd => 0,
            Self::AvcConfig { sps, pps, .. } => sps.len() + pps.len(),
            Self::HevcConfig { vps, sps, pps, .. } => vps.len() + sps.len() + pps.len(),
            Self::AacConfig { asc, .. } => asc.len(),
            Self::Sample { data, .. } => data.len(),
        }
    }
}

#[derive(Default)]
struct Pending {
    chunk: Vec<u8>,
    offset: usize,
    next: Option<FlvEvent>,
}

impl Pending {
    fn more(&self) -> bool {
        self.next.is_some() || self.offset < self.chunk.len()
    }

    fn event(&mut self, parser: &mut Demuxer) -> Result<Option<FlvEvent>, LiveError> {
        if let Some(event) = self.next.take() {
            return Ok(Some(event));
        }
        let mut input = &self.chunk[self.offset..];
        let next = parser.next(&mut input).map_err(error)?;
        self.offset = self.chunk.len() - input.len();
        next.map(FlvEvent::try_from).transpose()
    }
}

#[derive(Default)]
struct Input {
    parser: Demuxer,
    pending: Pending,
}

impl Input {
    fn batch(&mut self, data: Option<Vec<u8>>) -> Result<FlvBatch, LiveError> {
        // 沿用本次输入的所有权。容量不足时只暂存游标和一个事件，不复制尾部。
        let mut pending = match data {
            Some(chunk) if !self.pending.more() && (1..=MAX_INPUT).contains(&chunk.len()) => {
                Pending {
                    chunk,
                    ..Default::default()
                }
            }
            None if self.pending.more() => std::mem::take(&mut self.pending),
            _ => return Err(LiveError::InvalidInput),
        };
        let mut events = Vec::new();
        let mut bytes = 0;
        while events.len() < MAX_EVENTS && bytes < MAX_INPUT && pending.more() {
            let Some(event) = pending.event(&mut self.parser)? else {
                break;
            };
            let size = event.bytes();
            // 跨输入块的大包必须整包交给解码器，单独占用一批。
            if !events.is_empty() && bytes + size > MAX_INPUT {
                pending.next = Some(event);
                break;
            }
            bytes += size;
            events.push(event);
        }
        let more = pending.more();
        if more {
            self.pending = pending;
        }
        Ok(FlvBatch { events, more })
    }
}

#[derive(uniffi::Object)]
pub struct FlvDemuxer {
    input: Mutex<Input>,
    cancelled: AtomicBool,
    token: Cancellation,
}

impl FlvDemuxer {
    fn lock(&self) -> Result<MutexGuard<'_, Input>, LiveError> {
        check(&self.cancelled)?;
        self.input.try_lock().map_err(|err| match err {
            TryLockError::WouldBlock => LiveError::InvalidInput,
            TryLockError::Poisoned(_) => LiveError::Malformed,
        })
    }

    fn batch(&self, data: Option<Vec<u8>>) -> Result<FlvBatch, LiveError> {
        let batch = self.lock()?.batch(data);
        check(&self.cancelled)?;
        batch
    }
}

#[uniffi::export]
impl FlvDemuxer {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        let input = Input::default();
        Arc::new(Self {
            token: input.parser.cancellation(),
            input: Mutex::new(input),
            cancelled: AtomicBool::new(false),
        })
    }

    /// 提交 1 到 65536 字节。空事件列表只表示还需更多数据。
    pub fn push(&self, data: Vec<u8>) -> Result<FlvBatch, LiveError> {
        self.batch(Some(data))
    }

    pub fn drain(&self) -> Result<FlvBatch, LiveError> {
        self.batch(None)
    }

    /// 只在上游明确到达 EOF 且已取完事件时调用。重复正常结束幂等。
    pub fn finish(&self) -> Result<(), LiveError> {
        let mut input = self.lock()?;
        if input.pending.more() {
            return Err(LiveError::InvalidInput);
        }
        input.parser.finish().map_err(error)
    }

    /// 读取本次解封装失败的固定代码。解析器忙或会话已取消时立即返回空。
    pub fn failure_detail(&self) -> Option<String> {
        let failed = self.lock().ok()?.parser.failure()?;
        let code = failure_code(failed)?.to_owned();
        check(&self.cancelled).ok()?;
        Some(code)
    }

    /// 不等待解析锁。宿主另行中断网络请求与解码器的队列等待。
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.token.cancel();
    }
}

#[cfg(test)]
mod tests;
