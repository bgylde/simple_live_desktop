//! 在独立工作线程打开本地音轨。AAC 和重采样器都在 EOF 时排空，取消时直接释放。
mod resample;
mod resume;
mod timeline;
pub use resume::{LocalAudio, decode_audio_from};
#[cfg(test)]
mod tests;

use crate::{
    MediaError, av, check,
    decode::{Codec, Consumer, Decoder, Feed},
    frame::RawFrame,
    input::Input,
};
use player_core::pts_micros;
use resample::Resampler;
use serde::Serialize;
use std::{
    path::Path,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AudioFormat {
    pub rate: u32,
    pub channels: u16,
    /// Windows WAVEFORMATEXTENSIBLE 扬声器掩码。0 使用对应声道数的默认布局。
    pub mask: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct AudioBlock<'a> {
    /// 本块首个输出样本的原始媒体时间，已包含重采样时序，不需再次减去滤波延迟。
    pub pts_us: i64,
    /// 交错 f32，最多 10 ms。仅在消费函数执行期间有效。
    pub samples: &'a [f32],
}

/// 样本数均按每声道的采样帧计算，end_pts_us 指向末尾样本的下一个位置。
#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct AudioStats {
    pub decoded_frames: u64,
    /// 只统计实际执行的最后一次解码。预卷计数以输出格式、每声道为单位。
    pub seeked: bool,
    pub preroll_samples: u64,
    pub decoder_drained_frames: u64,
    pub input_samples: u64,
    pub output_samples: u64,
    /// 从 libswresample 送入空输入后取回的样本。
    pub drained_samples: u64,
    pub first_pts_us: Option<i64>,
    pub end_pts_us: Option<i64>,
    pub missing_pts: u64,
    pub discontinuities: u64,
    pub peak_delay_us: i64,
    pub cancelled: bool,
}

fn invalid(description: &'static str) -> MediaError {
    MediaError::new("audio", "invalid_data", description)
}

fn micros(pts: i64, base: av::AVRational) -> Result<Option<i64>, MediaError> {
    pts_micros(
        (pts != av::AV_NOPTS_VALUE).then_some(pts),
        base.num as u32,
        base.den as u32,
    )
    .map_err(|_| invalid("音频时间戳超出范围"))
}

// 从同一锚点按累计采样数换算，避免 FLV 毫秒量化和逐帧舍入造成漂移。
fn at(anchor: i64, samples: u64, rate: u32) -> Result<i64, MediaError> {
    let delta = (u128::from(samples) * 1_000_000 + u128::from(rate / 2)) / u128::from(rate);
    i64::try_from(delta)
        .ok()
        .and_then(|us| anchor.checked_add(us))
        .ok_or_else(|| invalid("音频时间戳溢出"))
}

struct Segment {
    anchor: i64,
    input_samples: u64,
    output_samples: u64,
    swr: Resampler,
}

struct Audio<'a, F> {
    format: AudioFormat,
    time_base: av::AVRational,
    start: i64,
    resume: Option<i64>,
    history: Option<&'a mut timeline::History>,
    segment: Option<Segment>,
    stats: AudioStats,
    sink: F,
}

impl<F: FnMut(AudioBlock<'_>) -> bool> Consumer for Audio<'_, F> {
    const STAGE: &'static str = "audio";

    fn frame(&mut self, scratch: &mut RawFrame, draining: bool) -> Result<bool, MediaError> {
        // SAFETY: receive_frame 已返回成功，本回调结束前不会重用该帧头或释放数据。
        let f = unsafe { &*scratch.0 };
        if f.flags & av::AV_FRAME_FLAG_CORRUPT != 0 || f.decode_error_flags != 0 {
            return Err(invalid("AAC 帧已损坏"));
        }
        let pts =
            micros(f.pts, self.time_base)?.or(micros(f.best_effort_timestamp, self.time_base)?);
        let verifying = self.stats.seeked && self.resume.is_some();
        if self.resume.is_some() && self.stats.decoded_frames >= resume::MAX_PREROLL_FRAMES {
            return Err(MediaError::new(
                "audio",
                "seek_limit",
                "音频预卷超过解码帧上限",
            ));
        }
        if verifying && pts.is_none() {
            return Err(resume::unaligned());
        }
        self.stats.missing_pts += u64::from(pts.is_none());
        let mut anchor = pts.unwrap_or(self.start);
        if let Some(old) = &self.segment {
            let expected = at(old.anchor, old.input_samples, old.swr.input_rate())?;
            // 直播模式下放宽 FLV 封装抖动容忍至 40ms，避免手机户外流轻微时间戳抖动反复重建重采样器。
            // seek/resume 精确对齐校验仍保持 2ms 阈值。
            let next = pts.unwrap_or(expected);
            let tolerance = if self.resume.is_some() {
                2_000
            } else {
                40_000
            };
            let jump = next.abs_diff(expected) > tolerance;
            if jump || !old.swr.matches(f) {
                if self.resume.is_some() && jump && next < expected {
                    return Err(resume::ambiguous());
                }
                if verifying
                    && !self
                        .history
                        .as_ref()
                        .is_some_and(|h| h.accepts_jump(expected, next))
                {
                    return Err(resume::unaligned());
                }
                // 先交付旧段滤波器尾部，绝不把两个不连续的时段混入同一重采样状态。
                if !self.convert(None)? {
                    return Ok(false);
                }
                self.segment = None;
                self.stats.discontinuities += u64::from(jump);
                anchor = next;
            }
        }
        if self.segment.is_none() {
            let mut segment = Segment {
                anchor,
                input_samples: 0,
                output_samples: 0,
                swr: Resampler::new(f, self.format)?,
            };
            if let Some(target) = self
                .resume
                .filter(|_| self.stats.seeked && self.stats.decoded_frames == 0)
            {
                let (origin, landing) = if let Some(h) = &self.history
                    && let Some(point) = h.landing(target)
                {
                    (h.origin(anchor, segment.swr.input_rate())?, point)
                } else {
                    (self.start, target)
                };
                resume::align(&mut segment, origin, landing, f.nb_samples)?;
            }
            self.segment = Some(segment);
        }
        self.stats.decoded_frames += 1;
        self.stats.decoder_drained_frames += u64::from(draining);
        self.convert(Some(f))
    }
}

impl<F: FnMut(AudioBlock<'_>) -> bool> Audio<'_, F> {
    fn convert(&mut self, frame: Option<&av::AVFrame>) -> Result<bool, MediaError> {
        let Some(segment) = &mut self.segment else {
            return Ok(true);
        };
        let channels = usize::from(self.format.channels);
        let input_rate = segment.swr.input_rate();
        let block_len = (self.format.rate / 100) as usize * channels;
        if let Some(frame) = frame {
            let count = u64::try_from(frame.nb_samples).map_err(|_| invalid("音频采样数无效"))?;
            segment.input_samples += count;
            self.stats.input_samples += count;
        }
        loop {
            let (samples, delay) = segment.swr.convert(frame)?;
            self.stats.peak_delay_us = self.stats.peak_delay_us.max(delay);
            for chunk in samples.chunks(block_len) {
                let chunk = if let Some(target) = self.resume {
                    let skip = resume::sample_index(segment.anchor, target, self.format.rate)
                        .saturating_sub(segment.output_samples)
                        .min((chunk.len() / channels) as u64);
                    self.stats.preroll_samples += skip;
                    segment.output_samples += skip;
                    let retained = &chunk[skip as usize * channels..];
                    if retained.is_empty() {
                        continue;
                    }
                    self.resume = None;
                    retained
                } else {
                    chunk
                };
                let pts_us = at(segment.anchor, segment.output_samples, self.format.rate)?;
                if let Some(history) = &mut self.history {
                    history.record(segment.anchor, input_rate, pts_us);
                }
                if !(self.sink)(AudioBlock {
                    pts_us,
                    samples: chunk,
                }) {
                    return Ok(false);
                }
                let count = (chunk.len() / channels) as u64;
                segment.output_samples += count;
                self.stats.output_samples += count;
                if frame.is_none() {
                    self.stats.drained_samples += count;
                }
                self.stats.first_pts_us.get_or_insert(pts_us);
                self.stats.end_pts_us = Some(at(
                    segment.anchor,
                    segment.output_samples,
                    self.format.rate,
                )?);
            }
            if frame.is_some() || samples.is_empty() {
                return Ok(true);
            }
        }
    }
}

/// 阻塞式 AAC 解码。每次调用拥有独立的本地解封装器与重采样器。
/// sink 返回 false 会立即停止，不能从 WASAPI 提交线程调用此函数。
pub fn decode_audio(
    path: &Path,
    output: AudioFormat,
    cancelled: &AtomicBool,
    sink: impl FnMut(AudioBlock<'_>) -> bool,
) -> Result<AudioStats, MediaError> {
    run(
        || Input::open(path).map(Feed::Local),
        output,
        cancelled,
        sink,
    )
}

pub(crate) fn run<'a>(
    open: impl FnOnce() -> Result<Feed<'a>, MediaError>,
    output: AudioFormat,
    cancelled: &AtomicBool,
    sink: impl FnMut(AudioBlock<'_>) -> bool,
) -> Result<AudioStats, MediaError> {
    run_from(open, output, cancelled, None, None, sink)
}

fn run_from<'a>(
    open: impl FnOnce() -> Result<Feed<'a>, MediaError>,
    output: AudioFormat,
    cancelled: &AtomicBool,
    resume: Option<resume::Request>,
    history: Option<&mut timeline::History>,
    mut sink: impl FnMut(AudioBlock<'_>) -> bool,
) -> Result<AudioStats, MediaError> {
    let stopped = || cancelled.load(Ordering::Acquire);
    let aborted = || AudioStats {
        cancelled: true,
        ..Default::default()
    };
    if stopped() {
        return Ok(aborted());
    }
    output.validate()?;
    let mut input = open()?;
    let live = input.live();
    let stopped = || stopped() || live.is_some_and(|s| s.stopped(true));
    if stopped() {
        return Ok(aborted());
    }
    let stream = match input.select(true, cancelled) {
        Err(_) if stopped() => return Ok(aborted()),
        result => result?,
    };
    let time_base = stream.time_base;
    if time_base.num <= 0 || time_base.den <= 0 {
        return Err(invalid("音轨时基无效"));
    }
    let start = micros(stream.start_time, time_base)?.unwrap_or(0);
    let seeked = match (&mut input, resume) {
        (Feed::Local(file), Some(request)) => {
            request.seek(file, &stream, start, history.as_deref(), cancelled)?
        }
        _ => false,
    };
    // SAFETY: 参数快照在复制期间由本线程独占。Codec 独占上下文并释放。
    let codec = unsafe {
        let par = stream.params();
        if par.codec_id != av::AVCodecID::AV_CODEC_ID_AAC {
            return Err(MediaError::new(
                "audio",
                "unsupported_codec",
                "本阶段仅支持 AAC 音频",
            ));
        }
        let aac = av::avcodec_find_decoder_by_name(c"aac".as_ptr());
        if aac.is_null() {
            return Err(MediaError::native("audio", av::AVERROR_DECODER_NOT_FOUND));
        }
        let codec = Codec(av::avcodec_alloc_context3(aac));
        if codec.0.is_null() {
            return Err(invalid("分配 AAC 解码器失败"));
        }
        check("audio", av::avcodec_parameters_to_context(codec.0, par))?;
        // 保留默认 skip_samples 处理。已由解码器去除的 AAC priming 不再重复扣减。
        (*codec.0).pkt_timebase = time_base;
        (*codec.0).thread_count = 1;
        (*codec.0).err_recognition |= av::AV_EF_EXPLODE;
        check("audio", av::avcodec_open2(codec.0, aac, ptr::null_mut()))?;
        codec
    };
    let mut decoder = Decoder {
        codec,
        index: stream.index,
        scratch: RawFrame::allocate()
            .map_err(|_| MediaError::new("audio", "allocation", "分配音频帧失败"))?,
        consumer: Audio {
            format: output,
            time_base,
            start,
            resume: resume.map(|r| r.target),
            history,
            segment: None,
            stats: AudioStats {
                seeked,
                ..Default::default()
            },
            sink: |block: AudioBlock<'_>| !stopped() && sink(block),
        },
    };
    let drained = decoder.read(&mut input, cancelled).map_err(|error| {
        // TS 或分片容器可能报告定位成功，却从残缺的 AAC 帧开始。仅在尚未出声时允许
        // 重新打开顺序解码。正常路径的解码错误（包括顺序重试的错误）照常上报。
        if seeked
            && decoder.consumer.resume.is_some()
            && matches!(error.kind, "ffmpeg" | "corrupt_packet" | "invalid_data")
        {
            MediaError {
                native_code: error.native_code,
                ..resume::unaligned()
            }
        } else {
            error
        }
    })?;
    let complete = drained && !stopped() && decoder.consumer.convert(None)?;
    let mut stats = decoder.consumer.stats;
    if complete && stats.output_samples == 0 && stats.preroll_samples == 0 {
        if seeked {
            return Err(resume::unaligned());
        }
        return Err(invalid("音轨在输出有效 PCM 前已结束"));
    }
    stats.cancelled = !complete;
    Ok(stats)
}
