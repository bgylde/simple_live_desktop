//! 单个连续音频段的 libswresample 状态。复用一块交错 PCM 缓冲区。
use super::{AudioFormat, invalid};
use crate::{MediaError, av, check};
use std::{mem, ptr};

impl AudioFormat {
    pub(super) fn validate(self) -> Result<(), MediaError> {
        if !(8_000..=384_000).contains(&self.rate)
            || !(1..=18).contains(&self.channels)
            || (self.mask != 0 && self.mask.count_ones() != u32::from(self.channels))
            || self.mask & !0x0003_ffff != 0
        {
            return Err(MediaError::new(
                "audio",
                "unsupported_format",
                "无效的输出采样率或扬声器布局",
            ));
        }
        Ok(())
    }
}

struct Layout(av::AVChannelLayout);

impl Layout {
    fn empty() -> Self {
        // SAFETY: AV_CHANNEL_ORDER_UNSPEC 值为零。空布局可传入 FFmpeg 初始化或清理。
        Self(unsafe { mem::zeroed() })
    }

    fn output(format: AudioFormat) -> Result<Self, MediaError> {
        let mut result = Self::empty();
        // SAFETY: result 为空且独占，format 已校验过声道数和掩码。
        unsafe {
            if format.mask == 0 {
                av::av_channel_layout_default(&mut result.0, i32::from(format.channels));
            } else {
                check(
                    "audio",
                    av::av_channel_layout_from_mask(&mut result.0, u64::from(format.mask)),
                )?;
            }
            if av::av_channel_layout_check(&result.0) != 1 {
                return Err(invalid("输出声道布局无效"));
            }
        }
        Ok(result)
    }
}

impl Drop for Layout {
    fn drop(&mut self) {
        // SAFETY: Layout 独占可能由 FFmpeg 分配的自定义声道映射。
        unsafe { av::av_channel_layout_uninit(&mut self.0) }
    }
}

pub(super) struct Resampler {
    ptr: *mut av::SwrContext,
    layout: Layout,
    rate: u32,
    output: AudioFormat,
    buffer: Vec<f32>,
}

impl Drop for Resampler {
    fn drop(&mut self) {
        // SAFETY: ptr 为本线程独占的上下文或空指针，两者都可由 swr_free 释放。
        unsafe { av::swr_free(&mut self.ptr) }
    }
}

const PLANAR: av::AVSampleFormat = av::AVSampleFormat::AV_SAMPLE_FMT_FLTP;

impl Resampler {
    pub(super) fn new(frame: &av::AVFrame, output: AudioFormat) -> Result<Self, MediaError> {
        if frame.format != PLANAR as i32
            || !(7_350..=384_000).contains(&frame.sample_rate)
            || !(1..=32).contains(&frame.ch_layout.nb_channels)
        {
            return Err(invalid("不支持的 AAC 解码输出格式"));
        }
        let out_layout = Layout::output(output)?;
        let mut swr = Self {
            ptr: ptr::null_mut(),
            layout: Layout::empty(),
            rate: frame.sample_rate as u32,
            output,
            buffer: Vec::new(),
        };
        // SAFETY: frame 来自成功的 receive_frame。独立复制布局后可复用帧头。
        // swr_alloc_set_opts2 持有自己的布局副本，失败时上下文指针置空。
        unsafe {
            if av::av_channel_layout_check(&frame.ch_layout) != 1 {
                return Err(invalid("AAC 声道布局无效"));
            }
            check(
                "audio",
                av::av_channel_layout_copy(&mut swr.layout.0, &frame.ch_layout),
            )?;
            check(
                "audio",
                av::swr_alloc_set_opts2(
                    &mut swr.ptr,
                    &out_layout.0,
                    av::AVSampleFormat::AV_SAMPLE_FMT_FLT,
                    output.rate as i32,
                    &swr.layout.0,
                    PLANAR,
                    frame.sample_rate,
                    0,
                    ptr::null_mut(),
                ),
            )?;
            check("audio", av::swr_init(swr.ptr))?;
        }
        Ok(swr)
    }

    pub(super) fn input_rate(&self) -> u32 {
        self.rate
    }

    /// 只在本地定位后、转换第一帧前调用。前缀与真实的预卷样本都会被丢弃。
    pub(super) fn align_phase(&mut self, input: u64) -> Result<u64, MediaError> {
        let (mut a, mut b) = (self.rate, self.output.rate);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let period = u64::from(self.rate / a);
        let prefix = input % period;
        // 非常规互质采样率不能令临时缓冲无界增长，改走顺序路径。
        if prefix > 1024 {
            return Err(super::resume::unaligned());
        }
        if prefix > 0 {
            // SAFETY: 刚初始化且由本线程独占的 SwrContext。补入至多 1024 个输入采样帧。
            check("audio", unsafe {
                av::swr_inject_silence(self.ptr, prefix as i32)
            })?;
        }
        (input / period)
            .checked_mul(u64::from(self.output.rate / a))
            .ok_or_else(super::resume::unaligned)
    }

    pub(super) fn matches(&self, frame: &av::AVFrame) -> bool {
        self.rate == frame.sample_rate as u32
            && frame.format == PLANAR as i32
            // SAFETY: 两个布局都在借用期间存活，只比较声道映射。
            && unsafe { av::av_channel_layout_compare(&self.layout.0, &frame.ch_layout) == 0 }
    }

    pub(super) fn convert(
        &mut self,
        frame: Option<&av::AVFrame>,
    ) -> Result<(&[f32], i64), MediaError> {
        let (planes, count) = if let Some(f) = frame {
            if f.extended_data.is_null() || !(1..=8192).contains(&f.nb_samples) {
                return Err(invalid("无效的 AAC 采样数据"));
            }
            (
                f.extended_data.cast::<*const u8>().cast_const(),
                f.nb_samples,
            )
        } else {
            (ptr::null(), 0)
        };
        // SAFETY: 独占上下文，查询到 convert 之间没有改变滤波器状态。
        let capacity = unsafe { av::swr_get_out_samples(self.ptr, count) };
        check("audio", capacity)?;
        let capacity = capacity.max(1);
        // 限制单次变换的内存。低采样率的单个 AAC 帧也可能超过 100 ms。
        if capacity as u32 > self.output.rate / 5 + 4096 {
            return Err(invalid("音频重采样缓冲区超过限制"));
        }
        let channels = usize::from(self.output.channels);
        let length = capacity as usize * channels;
        if self.buffer.len() < length {
            self.buffer.resize(length, 0.0);
        }
        let dst = self.buffer.as_mut_ptr().cast::<u8>();
        // SAFETY: 输出是单平面交错 f32，容量为每声道 capacity 个样本。
        // 输入为本次借用期间存活的解码帧的全部平面，或 EOF 排空所需的空指针。
        let produced = unsafe { av::swr_convert(self.ptr, &dst, capacity, planes, count) };
        check("audio", produced)?;
        // SAFETY: 已初始化的同一上下文，基数为微秒。
        let delay = unsafe { av::swr_get_delay(self.ptr, 1_000_000) };
        Ok((&self.buffer[..produced as usize * channels], delay))
    }
}
