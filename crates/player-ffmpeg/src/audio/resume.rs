//! 本地端点重建。按音轨原始时间定位，先重建 AAC 窗状态和采样率转换相位，再交付 PCM。
use super::{
    AudioBlock, AudioFormat, AudioStats, Segment, at, run_from,
    timeline::{self, History},
};
use crate::{
    MediaError, av,
    decode::Feed,
    input::{Input, TrackInfo},
};
use std::{
    ffi::c_void,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

// 限制在首个可交付样本之前。两次尝试共用期限，FFmpeg 只能在 I/O 检查点中断。
const OPEN_BUDGET: Duration = Duration::from_millis(1500);
const PREROLL_US: i64 = 400_000;
pub(super) const MAX_PREROLL_FRAMES: u64 = 8192;

/// 一个本地播放会话独占，输出设备重建时保留同一个对象。
pub struct LocalAudio {
    path: PathBuf,
    history: Box<Mutex<History>>,
}

impl LocalAudio {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            history: Box::default(),
        }
    }

    pub fn decode(
        &self,
        output: AudioFormat,
        resume: Option<i64>,
        cancelled: &AtomicBool,
        sink: impl FnMut(AudioBlock<'_>) -> bool,
    ) -> Result<AudioStats, MediaError> {
        if cancelled.load(Ordering::Acquire) {
            return Ok(AudioStats {
                cancelled: true,
                ..Default::default()
            });
        }
        // 一次解码只取一次锁。只有该工作线程持有，不进入音频提交路径或 UI 回调。
        let mut history = self
            .history
            .try_lock()
            .map_err(|_| MediaError::new("audio", "busy", "本地音轨只能由一个解码线程持有"))?;
        match resume {
            Some(at) => {
                history.begin_resume();
                recover(&self.path, output, at, cancelled, Some(&mut history), sink)
            }
            None => {
                *history = History::default();
                run_from(
                    || Input::open(&self.path).map(Feed::Local),
                    output,
                    cancelled,
                    None,
                    Some(&mut history),
                    sink,
                )
            }
        }
    }
}

struct Budget<'a> {
    cancelled: &'a AtomicBool,
    deadline: Instant,
    delivered: AtomicBool,
}

impl Budget<'_> {
    fn expired(&self) -> bool {
        !self.delivered.load(Ordering::Acquire) && Instant::now() >= self.deadline
    }
}

unsafe extern "C" fn interrupted(opaque: *mut c_void) -> i32 {
    // SAFETY: decode_audio_from 在本地输入关闭前始终持有 Budget，仅共享读取原子量和单调时钟。
    let budget = unsafe { &*opaque.cast::<Budget<'_>>() };
    i32::from(
        std::panic::catch_unwind(|| budget.cancelled.load(Ordering::Acquire) || budget.expired())
            .unwrap_or(true),
    )
}

/// 本地输出重建专用。resume_us 是已播放的原始媒体时间（微秒），与 AudioBlock::pts_us 同轴。
/// 首次交付从最近的完整采样帧开始，已到音轨末尾时允许零输出。不会读网络或接入直播分流。
/// 不可精确定位时最多从头再尝试一次。首个样本前两次共用 1.5 秒 I/O 检查期限，
/// 每次最多解码 8192 个预卷帧。无法打断已进入系统的同步磁盘读取。
pub fn decode_audio_from(
    path: &Path,
    output: AudioFormat,
    resume_us: i64,
    cancelled: &AtomicBool,
    sink: impl FnMut(AudioBlock<'_>) -> bool,
) -> Result<AudioStats, MediaError> {
    recover(path, output, resume_us, cancelled, None, sink)
}

fn recover(
    path: &Path,
    output: AudioFormat,
    resume_us: i64,
    cancelled: &AtomicBool,
    mut history: Option<&mut History>,
    mut sink: impl FnMut(AudioBlock<'_>) -> bool,
) -> Result<AudioStats, MediaError> {
    let budget = Budget {
        cancelled,
        deadline: Instant::now() + OPEN_BUDGET,
        delivered: AtomicBool::new(false),
    };
    let interrupt = av::AVIOInterruptCB {
        callback: Some(interrupted),
        opaque: std::ptr::from_ref(&budget).cast_mut().cast(),
    };
    let mut attempt = |fast| {
        let request = Request {
            target: resume_us,
            fast,
        };
        run_from(
            || {
                // SAFETY: 本调用同步完成，Feed 在 run_from 返回前释放，回调及其借用均晚于它。
                unsafe { Input::open_interruptible(path, &interrupt) }.map(Feed::Local)
            },
            output,
            cancelled,
            Some(request),
            history.as_deref_mut(),
            |block| {
                if !budget.delivered.load(Ordering::Relaxed) {
                    if budget.expired() {
                        return false;
                    }
                    budget.delivered.store(true, Ordering::Release);
                }
                sink(block)
            },
        )
    };
    let mut result = attempt(true);
    // 定位失败后的 demux 状态不可信。只在尚未交付任何输出时从新句柄回退一次。
    if result.as_ref().is_err_and(|e| e.kind == "seek")
        && !budget.delivered.load(Ordering::Acquire)
        && !cancelled.load(Ordering::Acquire)
        && !budget.expired()
    {
        result = attempt(false);
    }
    if cancelled.load(Ordering::Acquire) {
        return Ok(result.unwrap_or(AudioStats {
            cancelled: true,
            ..Default::default()
        }));
    }
    if budget.expired() {
        return Err(MediaError::new(
            "audio",
            "timeout",
            "音频定位未在期限内完成",
        ));
    }
    result
}

pub(super) fn unaligned() -> MediaError {
    MediaError::new("audio", "seek", "AAC 定位点无法与原始采样时钟对齐")
}

pub(super) fn ambiguous() -> MediaError {
    MediaError::new("audio", "seek_ambiguous", "音轨时间戳回退，无法确认恢复段")
}

#[derive(Clone, Copy)]
pub(super) struct Request {
    pub target: i64,
    fast: bool,
}

impl Request {
    pub fn seek(
        self,
        file: &mut Input,
        stream: &TrackInfo,
        start: i64,
        history: Option<&History>,
        cancelled: &AtomicBool,
    ) -> Result<bool, MediaError> {
        if history.is_some_and(History::ambiguous) {
            return Err(ambiguous());
        }
        let base = stream.time_base;
        let par = stream.params();
        let landing = history.and_then(|h| h.landing(self.target));
        let target = landing.unwrap_or(self.target);
        if !self.fast
            || target.saturating_sub(start) <= PREROLL_US + 100_000
            || stream.start_time == av::AV_NOPTS_VALUE
            || par.codec_id != av::AVCodecID::AV_CODEC_ID_AAC
            || par.profile != av::AV_PROFILE_AAC_LOW
            || i64::from(base.num) * 1000 > i64::from(base.den)
        {
            return Ok(false);
        }
        if landing.is_none() {
            timeline::verify(file, stream, start, self.target, cancelled)?;
        }
        // 源 time_base 已校验。向负无穷取整，避免跨过预卷起点。
        let ticks = (i128::from(target - PREROLL_US) * i128::from(base.den))
            .div_euclid(i128::from(base.num) * 1_000_000);
        let ticks = i64::try_from(ticks).map_err(|_| unaligned())?;
        // SAFETY: 已探测、可定位的本地独占输入，stream 是该输入选中的参数副本。
        // 先定位再创建解码器，不复用任何旧帧、滤波历史或待排空包。
        let rc = unsafe {
            av::av_seek_frame(file.format, stream.index, ticks, av::AVSEEK_FLAG_BACKWARD)
        };
        if rc < 0 {
            return Err(MediaError {
                native_code: Some(rc),
                ..unaligned()
            });
        }
        Ok(true)
    }
}

pub(super) fn sample_index(anchor: i64, target: i64, rate: u32) -> u64 {
    let delta = (i128::from(target) - i128::from(anchor)).max(0);
    let index = (delta * i128::from(rate) + 500_000) / 1_000_000;
    u64::try_from(index).unwrap_or(u64::MAX)
}

pub(super) fn align(
    segment: &mut Segment,
    start: i64,
    target: i64,
    samples: i32,
) -> Result<(), MediaError> {
    // AAC-LC 常规帧每声道 1024 个采样。FLV 毫秒 PTS 有舍入误差，不能直接作为新原点。
    let rate = segment.swr.input_rate();
    let first = segment.anchor;
    if samples != 1024
        || first < start
        || !(120_000..=3_000_000).contains(&target.saturating_sub(first))
    {
        return Err(unaligned());
    }
    let nearest = sample_index(start, first, rate);
    let index = nearest.saturating_add(512) / 1024 * 1024;
    if at(start, index, rate)?.abs_diff(first) > 1_000 {
        return Err(unaligned());
    }
    segment.anchor = start;
    segment.input_samples = index;
    segment.output_samples = segment.swr.align_phase(index)?;
    Ok(())
}
