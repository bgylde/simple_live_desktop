use crate::{MediaError, av, decode::VideoCodec};
use player_core::{ColorMatrix, Plane, Yuv420, pts_micros};
use std::{
    mem::{self, MaybeUninit},
    slice,
    sync::mpsc::{self, Receiver, SyncSender},
};

pub(crate) struct RawFrame(pub *mut av::AVFrame);

impl RawFrame {
    pub fn allocate() -> Result<Self, MediaError> {
        // SAFETY: FFmpeg 分配空帧，非空后立即交由本类型唯一管理。
        let ptr = unsafe { av::av_frame_alloc() };
        if ptr.is_null() {
            return Err(MediaError::decode("无法分配视频帧"));
        }
        Ok(Self(ptr))
    }
}

impl Drop for RawFrame {
    fn drop(&mut self) {
        if self.0.is_null() {
            return;
        }
        // SAFETY: 每个帧头只有一位所有者，free 同时释放本帧持有的所有缓冲引用。
        unsafe { av::av_frame_free(&mut self.0) }
    }
}

struct EmptyHeader(RawFrame);

// SAFETY: 只在 av_frame_unref 解除所有缓冲引用后构造，通道转移空帧头的唯一所有权。
unsafe impl Send for EmptyHeader {}

pub(crate) struct HeaderPool {
    recycle: SyncSender<EmptyHeader>,
    available: Receiver<EmptyHeader>,
}

impl HeaderPool {
    pub fn new() -> Self {
        let (recycle, available) = mpsc::sync_channel(3);
        Self { recycle, available }
    }

    pub fn take(&self) -> Result<RawFrame, MediaError> {
        match self.available.try_recv() {
            Ok(empty) => Ok(empty.0),
            Err(_) => RawFrame::allocate(),
        }
    }

    pub fn lease(&self, raw: RawFrame) -> Lease {
        Lease {
            raw,
            recycle: self.recycle.clone(),
        }
    }
}

pub(crate) struct Timing {
    pub codec: VideoCodec,
    pub time_base: av::AVRational,
    pub fps: [u32; 2],
    pub sar: [u32; 2],
}

impl Timing {
    fn micros(&self, value: i64) -> Result<Option<i64>, MediaError> {
        pts_micros(
            (value != av::AV_NOPTS_VALUE).then_some(value),
            self.time_base.num as u32,
            self.time_base.den as u32,
        )
        .map_err(|_| MediaError::decode("时间戳超出范围"))
    }

    fn duration_us(&self, duration: i64) -> Result<i64, MediaError> {
        if duration > 0
            && let Some(us) = self.micros(duration)?
            && us > 0
        {
            return Ok(us);
        }
        let [num, den] = self.fps;
        if num == 0 || den == 0 {
            return Ok(0);
        }
        Ok((1_000_000 * i64::from(den) + i64::from(num) / 2) / i64::from(num))
    }
}

/// 独占帧头和所有 AVBufferRef。硬解帧归还前，其对应切片不能被解码器复用。
pub(crate) struct Lease {
    raw: RawFrame,
    recycle: SyncSender<EmptyHeader>,
}

impl Lease {
    pub fn data(&self) -> &av::AVFrame {
        // SAFETY: 帧头在 receive_frame 成功后才进入 Lease，归还前只读。
        unsafe { &*self.raw.0 }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let raw = RawFrame(mem::take(&mut self.raw.0));
        // SAFETY: 视图借用均已结束。释放缓冲后才归还帧头，池满或已关闭则自动释放。
        unsafe { av::av_frame_unref(raw.0) };
        let _ = self.recycle.try_send(EmptyHeader(raw));
    }
}

pub(crate) struct FrameInfo {
    pub codec: VideoCodec,
    pub pts: Option<i64>,
    pub duration: i64,
    #[cfg(target_os = "macos")]
    fps: [u32; 2],
    pub matrix: ColorMatrix,
    pub full_range: bool,
    pub sar: [u32; 2],
}

impl FrameInfo {
    pub fn new(f: &av::AVFrame, timing: &Timing) -> Result<Self, MediaError> {
        use av::{AVColorSpace::*, AVColorTransferCharacteristic::*, AVPixelFormat::*};
        if f.flags & av::AV_FRAME_FLAG_CORRUPT != 0 || f.decode_error_flags != 0 {
            return Err(MediaError::decode("解码器报告视频帧损坏"));
        }
        let jpeg = f.format == AV_PIX_FMT_YUVJ420P as i32;
        if f.width <= 0 || f.height <= 0 {
            return Err(MediaError::decode("无效帧尺寸"));
        }
        if matches!(f.color_trc, AVCOL_TRC_SMPTE2084 | AVCOL_TRC_ARIB_STD_B67) {
            return Err(MediaError::new("decode", "hdr", "本阶段仅支持 SDR 画面"));
        }
        // 硬件帧保留裁剪信息，软件帧已经裁剪。缺少色彩标签时按同一可见高度推断。
        let visible_height = (f.height as usize)
            .saturating_sub(f.crop_top)
            .saturating_sub(f.crop_bottom);
        let matrix = match f.colorspace {
            AVCOL_SPC_BT709 => ColorMatrix::Bt709,
            AVCOL_SPC_BT470BG | AVCOL_SPC_SMPTE170M => ColorMatrix::Bt601,
            AVCOL_SPC_UNSPECIFIED if visible_height >= 720 => ColorMatrix::Bt709,
            AVCOL_SPC_UNSPECIFIED => ColorMatrix::Bt601,
            _ => {
                return Err(MediaError::new(
                    "decode",
                    "color_matrix",
                    "仅支持 BT.601 和 BT.709 色彩矩阵",
                ));
            }
        };
        let full_range = jpeg || f.color_range == av::AVColorRange::AVCOL_RANGE_JPEG;
        let sar = match f.sample_aspect_ratio {
            av::AVRational { num, den } if num > 0 && den > 0 => [num as u32, den as u32],
            _ => timing.sar,
        };
        let pts = timing
            .micros(f.best_effort_timestamp)?
            .or(timing.micros(f.pts)?);
        let duration = timing.duration_us(f.duration)?;
        Ok(Self {
            codec: timing.codec,
            pts,
            duration,
            #[cfg(target_os = "macos")]
            fps: timing.fps,
            matrix,
            full_range,
            sar,
        })
    }
}

/// 独占帧头并保持引用计数，接收者仅能在本帧存活时借用 YUV 数据。
pub struct Frame {
    lease: Lease,
    info: FrameInfo,
    pixel_format: &'static str,
    #[cfg(target_os = "macos")]
    videotoolbox: bool,
}

// SAFETY: 只允许原生 H.264 或 HEVC 软解或从 VideoToolbox 复制的、有 AVBufferRef 支持的 CPU 帧。
// AVFrame 独占且不共享可变数据，AVBuffer 引用计数跨线程安全。没有自定义分配器、
// 硬件表面或线程绑定回调。所有借用均短于帧，转移所有权后原线程不再使用帧头。
unsafe impl Send for Frame {}

impl Frame {
    pub(crate) fn new(lease: Lease, info: FrameInfo) -> Result<Self, MediaError> {
        let f = lease.data();
        let jpeg = f.format == av::AVPixelFormat::AV_PIX_FMT_YUVJ420P as i32;
        if (!jpeg && f.format != av::AVPixelFormat::AV_PIX_FMT_YUV420P as i32)
            || !f.hw_frames_ctx.is_null()
        {
            return Err(MediaError::new(
                "decode",
                "pixel_format",
                "仅支持 8 位 YUV420P 软件帧",
            ));
        }
        if f.crop_left | f.crop_right | f.crop_top | f.crop_bottom != 0 {
            return Err(MediaError::decode("仍有未应用的裁剪"));
        }
        let frame = Self {
            lease,
            info,
            pixel_format: if jpeg { "yuvj420p" } else { "yuv420p" },
            #[cfg(target_os = "macos")]
            videotoolbox: false,
        };
        if !frame.checked_view().is_some_and(|v| v.validate()) {
            return Err(MediaError::decode("视频平面超出缓冲范围"));
        }
        Ok(frame)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn downloaded(
        mut lease: Lease,
        info: FrameInfo,
        cpu: RawFrame,
    ) -> Result<Self, MediaError> {
        // 交付前在解码线程释放硬件引用，保留原始时间、颜色和像素比例。
        lease.raw = cpu;
        let mut frame = Self::new(lease, info)?;
        frame.videotoolbox = true;
        Ok(frame)
    }

    /// 仅从实际交付的硬件帧标记后端，自动回退后返回 false。
    #[cfg(target_os = "macos")]
    pub fn is_videotoolbox(&self) -> bool {
        self.videotoolbox
    }

    /// 读取当前视频轨道的帧率，避免在播放中为信息面板再次打开文件。
    #[cfg(target_os = "macos")]
    pub fn source_fps(&self) -> Option<f64> {
        let [n, d] = self.info.fps;
        (n > 0 && d > 0).then(|| f64::from(n) / f64::from(d))
    }

    pub fn codec_name(&self) -> &'static str {
        self.info.codec.name()
    }

    pub fn pixel_format(&self) -> &'static str {
        self.pixel_format
    }

    pub fn pts_us(&self) -> Option<i64> {
        self.info.pts
    }

    /// 帧和媒体轨道都不提供有效时长时返回 0。
    pub fn duration_us(&self) -> i64 {
        self.info.duration
    }

    pub fn view(&self) -> Yuv420<'_> {
        // new 已验证，之后没有能更改缓冲或几何信息的接口。
        self.checked_view().expect("已验证的只读视频帧")
    }

    fn checked_view(&self) -> Option<Yuv420<'_>> {
        let f = self.lease.data();
        let (width, height) = (f.width as u32, f.height as u32);
        let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
        Some(Yuv420 {
            width,
            height,
            planes: [
                self.plane(0, width, height)?,
                self.plane(1, cw, ch)?,
                self.plane(2, cw, ch)?,
            ],
            matrix: self.info.matrix,
            full_range: self.info.full_range,
            sar: self.info.sar,
        })
    }

    fn plane(&self, index: usize, width: u32, height: u32) -> Option<Plane<'_>> {
        let f = self.lease.data();
        // SAFETY: index 为 0..3，get_plane_buffer 返回由该 AVFrame 保持存活的只读引用。
        let storage = unsafe { av::av_frame_get_plane_buffer(f, index as i32).as_ref()? };
        if storage.data.is_null() || f.data[index].is_null() {
            return None;
        }
        let stride = f.linesize[index];
        let first = f.data[index].addr().checked_sub(storage.data.addr())?;
        let (start, len) = span(first, storage.size, stride, width, height)?;
        // SAFETY: span 证明从 start 起的 len 字节在同一 AVBufferRef 中，且不超过 isize::MAX。
        // 行间填充可能未初始化，因此仅借用 MaybeUninit，借用期受 self 限制。
        let bytes = unsafe {
            slice::from_raw_parts(storage.data.add(start).cast::<MaybeUninit<u8>>(), len)
        };
        // SAFETY: 仅接收原生解码成功且没有损坏标志的 YUV420P 帧。每行前 width 个
        // 可见像素均由解码器写入，行间未初始化的填充不属于可见像素。
        unsafe { Plane::from_storage(bytes, stride, width, height) }
    }
}

fn span(first: usize, size: usize, stride: i32, width: u32, height: u32) -> Option<(usize, usize)> {
    let pitch = stride.checked_abs()? as usize;
    if width == 0 || width as usize > pitch {
        return None;
    }
    let distance = pitch.checked_mul(height.checked_sub(1)? as usize)?;
    let start = if stride < 0 {
        first.checked_sub(distance)?
    } else {
        first
    };
    let len = distance.checked_add(width as usize)?;
    (start.checked_add(len)? <= size && len <= isize::MAX as usize).then_some((start, len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_span_handles_padding_and_negative_pitch() {
        assert_eq!(span(4, 24, 8, 4, 3), Some((4, 20)));
        assert_eq!(span(20, 24, -8, 4, 3), Some((4, 20)));
        for (first, size, stride) in [(4, 23, 8), (0, 24, -8), (0, 24, 3), (4, 24, i32::MIN)] {
            assert_eq!(span(first, size, stride, 4, 3), None);
        }
    }

    #[test]
    fn timestamp_and_duration_fallback() {
        let t = Timing {
            codec: VideoCodec::H264,
            time_base: av::AVRational { num: 1, den: 1000 },
            fps: [60, 1],
            sar: [1, 1],
        };
        assert_eq!(t.micros(av::AV_NOPTS_VALUE).unwrap(), None);
        assert_eq!(t.micros(-33).unwrap(), Some(-33000));
        assert_eq!(t.duration_us(0).unwrap(), 16667);
        assert_eq!(t.duration_us(17).unwrap(), 17000);
    }
}
