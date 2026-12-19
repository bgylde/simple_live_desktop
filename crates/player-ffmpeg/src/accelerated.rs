//! 在解码线程映射或回读 NV12，向播放器交付独立的 CPU 帧。
use crate::{
    DecodeStats, Frame, MediaError, av, check,
    decode::{self, Backend, Feed},
    frame::{FrameInfo, Lease, RawFrame},
    input::Input,
};
use player_core::DecoderMode;
use std::{path::Path, ptr, sync::atomic::AtomicBool};

struct Device {
    kind: av::AVHWDeviceType,
    format: av::AVPixelFormat,
    name: &'static str,
}

static DEVICES: &[Device] = &[
    #[cfg(target_os = "macos")]
    Device {
        kind: av::AVHWDeviceType::AV_HWDEVICE_TYPE_VIDEOTOOLBOX,
        format: av::AVPixelFormat::AV_PIX_FMT_VIDEOTOOLBOX,
        name: "videotoolbox",
    },
    #[cfg(target_os = "linux")]
    Device {
        kind: av::AVHWDeviceType::AV_HWDEVICE_TYPE_CUDA,
        format: av::AVPixelFormat::AV_PIX_FMT_CUDA,
        name: "nvdec",
    },
    #[cfg(target_os = "linux")]
    Device {
        kind: av::AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI,
        format: av::AVPixelFormat::AV_PIX_FMT_VAAPI,
        name: "vaapi",
    },
];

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
    decode::run(open, cancelled, Accelerated { mode }, on_frame)
}

fn unsupported(description: &'static str) -> MediaError {
    MediaError::new("hardware", "unsupported", description)
}

// FFmpeg 在硬件初始化失败后删除失败的候选再协商。Auto 可以在同一包上继续软解，
// 避免为回退重建连接、错过直播关键帧。只接受已成功创建设备对应的硬件格式。
unsafe extern "C" fn select_format<const REQUIRED: bool>(
    ctx: *mut av::AVCodecContext,
    mut candidate: *const av::AVPixelFormat,
) -> av::AVPixelFormat {
    use av::AVPixelFormat::*;
    let mut software = AV_PIX_FMT_NONE;
    // SAFETY: configure 仅在写入静态 Device 指针后设置回调。FFmpeg 保证候选列表
    // 以 AV_PIX_FMT_NONE 结束。回调只读，不分配，不跨 FFI 展开 panic。
    unsafe {
        let device = &*(*ctx).opaque.cast::<Device>();
        while !candidate.is_null() && *candidate != AV_PIX_FMT_NONE {
            match *candidate {
                format if format == device.format => return format,
                AV_PIX_FMT_YUV420P | AV_PIX_FMT_YUVJ420P if !REQUIRED => software = *candidate,
                _ => {}
            }
            candidate = candidate.add(1);
        }
    }
    software
}

struct Accelerated {
    mode: DecoderMode,
}

impl Backend for Accelerated {
    type Output = Frame;

    fn configure(
        &self,
        ctx: &mut av::AVCodecContext,
        codec: &av::AVCodec,
        _: &av::AVCodecParameters,
    ) -> Result<(), MediaError> {
        let mut error = unsupported("当前 FFmpeg 未启用适用的硬件解码器");
        for device in DEVICES {
            // SAFETY: 静态解码器描述符，最后一项之后返回空指针。
            let available = (0..)
                .map_while(|i| unsafe { av::avcodec_get_hw_config(codec, i).as_ref() })
                .any(|cfg| {
                    cfg.device_type == device.kind
                        && cfg.pix_fmt == device.format
                        && cfg.methods & av::AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX as i32 != 0
                });
            if !available {
                continue;
            }
            // SAFETY: 失败时 FFmpeg 清空输出指针，可以继续尝试下一设备。成功后由
            // 编解码上下文独占设备引用，包含打开失败的路径，均在 free_context 中归还。
            let status = unsafe {
                av::av_hwdevice_ctx_create(
                    &mut ctx.hw_device_ctx,
                    device.kind,
                    ptr::null(),
                    ptr::null_mut(),
                    0,
                )
            };
            if status < 0 {
                error = MediaError::native("hardware", status);
                continue;
            }
            ctx.thread_count = 1;
            ctx.opaque = ptr::from_ref(device).cast_mut().cast();
            ctx.get_format = Some(if self.mode == DecoderMode::Hardware {
                select_format::<true>
            } else {
                select_format::<false>
            });
            return Ok(());
        }
        if self.mode == DecoderMode::Hardware {
            return Err(error);
        }
        Ok(())
    }

    fn check_result(&self, code: i32) -> Result<(), MediaError> {
        if code < 0 && self.mode == DecoderMode::Hardware {
            #[cfg(target_os = "macos")]
            let error = MediaError::new("hardware", "videotoolbox", "VideoToolbox 硬解失败");
            #[cfg(target_os = "linux")]
            let error = MediaError::new("hardware", "decode", "硬件解码失败");
            return Err(MediaError {
                native_code: Some(code),
                ..error
            });
        }
        // 运行中丢失硬件会话时允许上层按软件模式重新打开。
        let stage = if matches!(code, av::AVERROR_EXTERNAL | av::AVERROR_UNKNOWN) {
            "hardware"
        } else {
            "decode"
        };
        check(stage, code)
    }

    fn wrap(&mut self, lease: Lease, info: FrameInfo) -> Result<Frame, MediaError> {
        let source = lease.data();
        let Some(device) = DEVICES.iter().find(|d| source.format == d.format as i32) else {
            return if self.mode == DecoderMode::Hardware {
                Err(unsupported("未获得硬件帧"))
            } else {
                Frame::new(lease, info)
            };
        };
        let cpu = download(source, device)?;
        Frame::downloaded(lease, info, cpu, device.name)
    }
}

fn download(source: &av::AVFrame, device: &Device) -> Result<RawFrame, MediaError> {
    // SAFETY: 只接收原生硬件帧，源帧租约保持 AVHWFramesContext 和视频表面存活。
    let surfaces = unsafe {
        source
            .hw_frames_ctx
            .as_ref()
            .and_then(|r| r.data.cast::<av::AVHWFramesContext>().as_ref())
    }
    .ok_or_else(|| unsupported("缺少硬件帧上下文"))?;
    if source.buf[0].is_null()
        || surfaces.format != device.format
        || surfaces.sw_format != av::AVPixelFormat::AV_PIX_FMT_NV12
        || !(1..=surfaces.width).contains(&source.width)
        || !(1..=surfaces.height).contains(&source.height)
        || (source.crop_left | source.crop_right | source.crop_top | source.crop_bottom) != 0
    {
        return Err(unsupported("需要有效的 8 位 NV12 视频表面"));
    }
    let mapped = RawFrame::allocate()?;
    // SAFETY: FFmpeg 管理表面及帧缓冲。macOS 映射在 planar 拷贝期间保持有效，
    // Linux 的 transfer_data 分配独立的 CPU 缓冲，由返回值持有。
    unsafe {
        #[cfg(target_os = "macos")]
        if source.data[3].is_null() {
            return Err(unsupported("缺少 VideoToolbox 视频表面"));
        }
        #[cfg(target_os = "macos")]
        check(
            "hardware",
            av::av_hwframe_map(mapped.0, source, av::AV_HWFRAME_MAP_READ as i32),
        )?;
        #[cfg(target_os = "linux")]
        {
            // CUDA 的 NV12 回读按 height >> 1 复制色度行，不能把未写入的末行
            // 当作有效像素。交给上层按自动模式回退软解。
            if source.height % 2 != 0 || source.width % 2 != 0 {
                return Err(unsupported("硬件回读需要偶数宽高的 NV12 表面"));
            }
            (*mapped.0).format = av::AVPixelFormat::AV_PIX_FMT_NV12 as i32;
            check(
                "hardware",
                av::av_hwframe_transfer_data(mapped.0, source, 0),
            )?;
            let cpu = &*mapped.0;
            if cpu.format != av::AVPixelFormat::AV_PIX_FMT_NV12 as i32
                || (cpu.width, cpu.height) != (source.width, source.height)
                || !cpu.hw_frames_ctx.is_null()
            {
                return Err(unsupported("硬解回读的 NV12 格式或尺寸异常"));
            }
            Ok(mapped)
        }
        #[cfg(target_os = "macos")]
        planar(&*mapped.0)
    }
}

/// 调用方须保持 NV12 两平面映射有效，逐行的可见像素均可读取。
#[cfg(target_os = "macos")]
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
        crate::versions().unwrap();
        let all = [
            AV_PIX_FMT_YUV420P,
            AV_PIX_FMT_VAAPI,
            AV_PIX_FMT_CUDA,
            AV_PIX_FMT_VIDEOTOOLBOX,
            AV_PIX_FMT_NONE,
        ];
        let software = [AV_PIX_FMT_D3D11, AV_PIX_FMT_YUV420P, AV_PIX_FMT_NONE];
        let incompatible = [AV_PIX_FMT_YUV420P10LE, AV_PIX_FMT_NONE];
        // SAFETY: 独占未打开的上下文，静态设备与候选项在回调期间有效。
        unsafe {
            let ctx = decode::Codec(av::avcodec_alloc_context3(ptr::null()));
            assert!(!ctx.0.is_null());
            for device in DEVICES {
                (*ctx.0).opaque = ptr::from_ref(device).cast_mut().cast();
                assert_eq!(select_format::<true>(ctx.0, all.as_ptr()), device.format);
                assert_eq!(select_format::<false>(ctx.0, all.as_ptr()), device.format);
                assert_eq!(
                    select_format::<true>(ctx.0, software.as_ptr()),
                    AV_PIX_FMT_NONE
                );
                assert_eq!(
                    select_format::<false>(ctx.0, software.as_ptr()),
                    AV_PIX_FMT_YUV420P
                );
                assert_eq!(
                    select_format::<false>(ctx.0, incompatible.as_ptr()),
                    AV_PIX_FMT_NONE
                );
            }
        }
    }

    #[test]
    fn cancelled_before_open_skips_device_and_input() {
        let cancelled = AtomicBool::new(true);
        for mode in [
            DecoderMode::Auto,
            DecoderMode::Hardware,
            DecoderMode::Software,
        ] {
            let stats = run(|| unreachable!(), mode, &cancelled, |_| unreachable!()).unwrap();
            assert!(stats.cancelled);
            assert_eq!(stats.frames, 0);
        }
    }

    #[cfg(target_os = "macos")]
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

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "需要 SIMPLE_LIVE_DESKTOP_VT_FIXTURE 指向 VideoToolbox 支持的 H.264 或 HEVC Main 8 位视频"]
    fn fixture_videotoolbox() {
        check_hardware_fixture("SIMPLE_LIVE_DESKTOP_VT_FIXTURE");
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "需要 NVDEC 或 VA-API，SIMPLE_LIVE_DESKTOP_LINUX_FIXTURE 指向 H.264 或 HEVC Main 8 位视频"]
    fn fixture_linux_hardware() {
        check_hardware_fixture("SIMPLE_LIVE_DESKTOP_LINUX_FIXTURE");
    }

    fn check_hardware_fixture(variable: &str) {
        let path = std::env::var_os(variable).unwrap();
        let path = Path::new(&path);
        let cancel = AtomicBool::new(false);
        let mut reference = None;
        for mode in [
            DecoderMode::Hardware,
            DecoderMode::Auto,
            DecoderMode::Software,
        ] {
            let mut held = None;
            let stats = decode_with_mode(path, mode, &cancel, |frame| {
                assert_eq!(frame.is_hardware(), mode != DecoderMode::Software);
                assert!(frame.view().validate());
                #[cfg(target_os = "linux")]
                assert_eq!(
                    matches!(frame.view().chroma, crate::Chroma::Interleaved(_)),
                    frame.is_hardware()
                );
                held = Some(frame);
                true
            })
            .unwrap();
            assert!(stats.frames > 0 && !stats.cancelled);
            let frame = held.unwrap();
            let view = frame.view();
            assert!(view.validate());
            let result = (
                stats.frames,
                stats.first_pts_us,
                stats.last_pts_us,
                view.width,
                view.height,
            );
            assert_eq!(*reference.get_or_insert(result), result);
            println!("{mode:?} {:?} {stats:?}", frame.hardware_name());
            let early = decode_with_mode(path, mode, &cancel, |_| false).unwrap();
            assert!(early.cancelled && early.frames == 1);
        }
    }
}
