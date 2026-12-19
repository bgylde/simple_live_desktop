//! H.264 / HEVC VideoToolbox。只在解码线程映射 NV12，向播放器交付独立的 YUV420P。
use crate::{
    DecodeStats, Frame, MediaError, av, check,
    decode::{self, Backend, Feed},
    frame::{FrameInfo, Lease, RawFrame},
    input::Input,
};
use player_core::DecoderMode;
use std::{path::Path, ptr, sync::atomic::AtomicBool};

const DEVICE: av::AVHWDeviceType = av::AVHWDeviceType::AV_HWDEVICE_TYPE_VIDEOTOOLBOX;
const FORMAT: av::AVPixelFormat = av::AVPixelFormat::AV_PIX_FMT_VIDEOTOOLBOX;

/// 与软件解码入口相同的取消、时间戳和排空语义。Auto 优先硬解，Hardware 禁止静默回退。
pub fn decode_with_mode(
    path: &Path,
    mode: DecoderMode,
    cancelled: &AtomicBool,
    on_frame: impl FnMut(Frame) -> bool,
) -> Result<DecodeStats, MediaError> {
    run(
        || Input::open(path).map(Feed::Local),
        mode,
        cancelled,
        on_frame,
    )
}

pub(crate) fn run<'a>(
    open: impl FnOnce() -> Result<Feed<'a>, MediaError>,
    mode: DecoderMode,
    cancelled: &AtomicBool,
    on_frame: impl FnMut(Frame) -> bool,
) -> Result<DecodeStats, MediaError> {
    if mode == DecoderMode::Software {
        return decode::run(open, cancelled, decode::Software, on_frame);
    }
    decode::run(open, cancelled, VideoToolbox { mode }, on_frame)
}

fn unsupported(description: &'static str) -> MediaError {
    MediaError::new("hardware", "unsupported", description)
}

// FFmpeg 在硬件初始化失败后删除失败的候选再协商。Auto 可以在同一包上继续软解，
// 避免为回退重建连接、错过直播关键帧。强制硬解时只接受 VideoToolbox。
unsafe extern "C" fn select_format<const REQUIRED: bool>(
    _: *mut av::AVCodecContext,
    mut candidate: *const av::AVPixelFormat,
) -> av::AVPixelFormat {
    use av::AVPixelFormat::*;
    let mut software = AV_PIX_FMT_NONE;
    // SAFETY: FFmpeg 保证候选以 AV_PIX_FMT_NONE 结束。回调无分配，不跨 FFI 展开 panic。
    unsafe {
        while !candidate.is_null() && *candidate != AV_PIX_FMT_NONE {
            match *candidate {
                FORMAT => return FORMAT,
                AV_PIX_FMT_YUV420P | AV_PIX_FMT_YUVJ420P if !REQUIRED => software = *candidate,
                _ => {}
            }
            candidate = candidate.add(1);
        }
    }
    software
}

struct VideoToolbox {
    mode: DecoderMode,
}

impl Backend for VideoToolbox {
    type Output = Frame;

    fn configure(
        &self,
        ctx: &mut av::AVCodecContext,
        codec: &av::AVCodec,
        _: &av::AVCodecParameters,
    ) -> Result<(), MediaError> {
        // SAFETY: 静态解码器描述符，最后一项之后返回空指针。
        let available = (0..)
            .map_while(|i| unsafe { av::avcodec_get_hw_config(codec, i).as_ref() })
            .any(|cfg| {
                cfg.device_type == DEVICE
                    && cfg.pix_fmt == FORMAT
                    && cfg.methods & av::AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX as i32 != 0
            });
        if !available {
            return if self.mode == DecoderMode::Hardware {
                Err(unsupported("当前 FFmpeg 未启用 VideoToolbox 解码器"))
            } else {
                Ok(())
            };
        }
        // SAFETY: 尚未打开的上下文由当前线程独占，默认设备无参数。成功后 FFmpeg
        // 接管唯一引用，在 avcodec_free_context 中归还，包含后续打开失败的路径。
        let status = unsafe {
            av::av_hwdevice_ctx_create(
                &mut ctx.hw_device_ctx,
                DEVICE,
                ptr::null(),
                ptr::null_mut(),
                0,
            )
        };
        if status < 0 {
            if self.mode == DecoderMode::Auto {
                return Ok(());
            }
            return Err(MediaError::native("hardware", status));
        }
        ctx.thread_count = 1;
        ctx.get_format = Some(if self.mode == DecoderMode::Hardware {
            select_format::<true>
        } else {
            select_format::<false>
        });
        Ok(())
    }

    fn check_result(&self, code: i32) -> Result<(), MediaError> {
        if code < 0 && self.mode == DecoderMode::Hardware {
            return Err(MediaError {
                native_code: Some(code),
                ..MediaError::new("hardware", "videotoolbox", "VideoToolbox 硬解失败")
            });
        }
        // VideoToolbox 运行中丢失会话时允许上层按软件模式重新打开。
        let stage = if matches!(code, av::AVERROR_EXTERNAL | av::AVERROR_UNKNOWN) {
            "hardware"
        } else {
            "decode"
        };
        check(stage, code)
    }

    fn wrap(&mut self, lease: Lease, info: FrameInfo) -> Result<Frame, MediaError> {
        let source = lease.data();
        if source.format != FORMAT as i32 {
            return if self.mode == DecoderMode::Hardware {
                Err(unsupported("未获得 VideoToolbox 硬件帧"))
            } else {
                Frame::new(lease, info)
            };
        }
        let cpu = download(source)?;
        Frame::downloaded(lease, info, cpu)
    }
}

fn download(source: &av::AVFrame) -> Result<RawFrame, MediaError> {
    // SAFETY: 只接收原生 VideoToolbox 帧，租约保持 AVHWFramesContext 和
    // data[3] 指向的 CVPixelBuffer 存活。映射结束前不释放源帧。
    let surfaces = unsafe {
        source
            .hw_frames_ctx
            .as_ref()
            .and_then(|r| r.data.cast::<av::AVHWFramesContext>().as_ref())
    }
    .ok_or_else(|| unsupported("缺少 VideoToolbox 帧上下文"))?;
    if source.data[3].is_null()
        || source.buf[0].is_null()
        || surfaces.format != FORMAT
        || surfaces.sw_format != av::AVPixelFormat::AV_PIX_FMT_NV12
        || !(1..=surfaces.width).contains(&source.width)
        || !(1..=surfaces.height).contains(&source.height)
        || (source.crop_left | source.crop_right | source.crop_top | source.crop_bottom) != 0
    {
        return Err(unsupported("需要有效的 8 位 NV12 视频表面"));
    }
    let mapped = RawFrame::allocate()?;
    // SAFETY: 空帧只读映射，FFmpeg 核对像素格式及表面尺寸并锁定 Core Video 基址。
    // mapped 在此函数返回前释放，av_frame_free 会配对解锁。
    unsafe {
        check(
            "hardware",
            av::av_hwframe_map(mapped.0, source, av::AV_HWFRAME_MAP_READ as i32),
        )?;
        planar(&*mapped.0)
    }
}

/// 调用方须保持 NV12 两平面映射有效，逐行的可见像素均可读取。
unsafe fn planar(nv12: &av::AVFrame) -> Result<RawFrame, MediaError> {
    let (w, h) = (nv12.width, nv12.height);
    if nv12.format != av::AVPixelFormat::AV_PIX_FMT_NV12 as i32
        || w <= 0
        || h <= 0
        || w.saturating_mul(h) > 4096 * 2304
        || nv12.data[0].is_null()
        || nv12.data[1].is_null()
        || nv12.linesize[0] < w
        || nv12.linesize[1] < w + (w & 1)
    {
        return Err(unsupported("NV12 映射格式或行距无效"));
    }
    let out = RawFrame::allocate()?;
    // SAFETY: 只对新帧写入分配参数。av_frame_get_buffer 为每面分配足够行距和
    // ceil 宽高的独立存储。输入 stride 已验证，不访问输入行间填充。
    unsafe {
        (*out.0).width = w;
        (*out.0).height = h;
        (*out.0).format = av::AVPixelFormat::AV_PIX_FMT_YUV420P as i32;
        check("hardware", av::av_frame_get_buffer(out.0, 0))?;
        let dst = &*out.0;
        av::av_image_copy_plane(
            dst.data[0],
            dst.linesize[0],
            nv12.data[0],
            nv12.linesize[0],
            w,
            h,
        );
        let columns = (w as usize).div_ceil(2);
        for r in 0..(h as usize).div_ceil(2) {
            let uv = nv12.data[1].add(r * nv12.linesize[1] as usize);
            let u = dst.data[1].add(r * dst.linesize[1] as usize);
            let v = dst.data[2].add(r * dst.linesize[2] as usize);
            for c in 0..columns {
                u.add(c).write(*uv.add(c * 2));
                v.add(c).write(*uv.add(c * 2 + 1));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use av::AVPixelFormat::*;

    #[test]
    fn negotiation_permits_software_only_in_auto() {
        let both = [AV_PIX_FMT_YUV420P, FORMAT, AV_PIX_FMT_NONE];
        let software = [AV_PIX_FMT_YUV420P, AV_PIX_FMT_NONE];
        let incompatible = [AV_PIX_FMT_YUV420P10LE, AV_PIX_FMT_NONE];
        // SAFETY: 采用与 FFmpeg 相同的列表终止标志，回调不访问上下文。
        unsafe {
            assert_eq!(
                select_format::<true>(ptr::null_mut(), both.as_ptr()),
                FORMAT
            );
            assert_eq!(
                select_format::<false>(ptr::null_mut(), both.as_ptr()),
                FORMAT
            );
            assert_eq!(
                select_format::<true>(ptr::null_mut(), software.as_ptr()),
                AV_PIX_FMT_NONE
            );
            assert_eq!(
                select_format::<false>(ptr::null_mut(), software.as_ptr()),
                AV_PIX_FMT_YUV420P
            );
            assert_eq!(
                select_format::<false>(ptr::null_mut(), incompatible.as_ptr()),
                AV_PIX_FMT_NONE
            );
        }
    }

    #[test]
    fn odd_nv12_with_padding_preserves_luma_and_separates_chroma() {
        crate::versions().unwrap();
        let mut y = [1, 2, 3, 0, 4, 5, 6, 0, 7, 8, 9, 0];
        let mut uv = [10, 20, 11, 21, 0, 0, 12, 22, 13, 23, 0, 0];
        let raw = RawFrame::allocate().unwrap();
        // SAFETY: 原始帧仅借用当前作用域的两个数组，无 AVBufferRef，不转移所有权。
        unsafe {
            let input = &mut *raw.0;
            input.width = 3;
            input.height = 3;
            input.format = AV_PIX_FMT_NV12 as i32;
            input.data[0] = y.as_mut_ptr();
            input.data[1] = uv.as_mut_ptr();
            input.linesize[0] = 4;
            input.linesize[1] = 6;
            let cpu = planar(input).unwrap();
            let f = &*cpu.0;
            for (index, expected) in [vec![7, 8, 9], vec![12, 13], vec![22, 23]]
                .iter()
                .enumerate()
            {
                let row = if index == 0 { 2 } else { 1 };
                let start = f.data[index].add(row * f.linesize[index] as usize);
                assert_eq!(std::slice::from_raw_parts(start, expected.len()), expected);
            }
        }
    }

    #[test]
    #[ignore = "需要 SIMPLE_LIVE_DESKTOP_VT_FIXTURE 指向 VideoToolbox 支持的 H.264 或 HEVC Main 8 位视频"]
    fn fixture_videotoolbox() {
        let path = std::env::var_os("SIMPLE_LIVE_DESKTOP_VT_FIXTURE").unwrap();
        let cancel = AtomicBool::new(false);
        for mode in [
            DecoderMode::Hardware,
            DecoderMode::Auto,
            DecoderMode::Software,
        ] {
            let mut held = None;
            let stats = decode_with_mode(Path::new(&path), mode, &cancel, |frame| {
                assert_eq!(frame.is_videotoolbox(), mode != DecoderMode::Software);
                assert!(frame.view().validate());
                held = Some(frame);
                true
            })
            .unwrap();
            assert!(stats.frames > 0 && !stats.cancelled);
            assert!(held.unwrap().view().validate());
            println!("{mode:?} {stats:?}");
        }
    }
}
