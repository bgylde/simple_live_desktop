//! D3D11VA 仅协商 AV_PIX_FMT_D3D11，软件回退由会话层重新打开输入。
use crate::{
    DecodeStats, MediaError, av, check,
    decode::{Backend, Feed, run},
    frame::{FrameInfo, Lease},
    input::Input,
};
use player_core::ColorMatrix;
use std::{
    ffi::c_void,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use windows::{
    Win32::Graphics::{
        Direct3D11::*,
        Dxgi::{
            Common::DXGI_FORMAT_NV12, DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED,
            DXGI_ERROR_DEVICE_RESET, DXGI_ERROR_DRIVER_INTERNAL_ERROR,
        },
    },
    core::Interface,
};

const DEVICE: av::AVHWDeviceType = av::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA;
const FORMAT: av::AVPixelFormat = av::AVPixelFormat::AV_PIX_FMT_D3D11;
static LIVE: AtomicUsize = AtomicUsize::new(0);

/// 进程内已交付且仍持有 AVFrame 的硬件帧数，不包含解码器内部参考帧。
pub fn live_hardware_frames() -> usize {
    LIVE.load(Ordering::Relaxed)
}

/// 单次解码调用交付的帧。计数器不持有设备、纹理或解码器，可在解码结束后继续检查。
#[derive(Clone, Default)]
pub struct HardwareLeases(Arc<AtomicUsize>);

impl HardwareLeases {
    pub fn current(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }

    fn acquire(&self) -> Live {
        LIVE.fetch_add(1, Ordering::Relaxed);
        // 在递增点记录占用数，避免消费者并发归还上一帧时漏记峰值。
        let at_delivery = self.0.fetch_add(1, Ordering::Relaxed) + 1;
        Live {
            leases: self.clone(),
            at_delivery,
        }
    }
}

struct Live {
    leases: HardwareLeases,
    at_delivery: usize,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.leases.0.fetch_sub(1, Ordering::Relaxed);
        LIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

/// 必须持有整帧直到同设备的读取命令已按顺序提交，或通过 GPU 信号确认消费完成。
/// 单独克隆纹理只会延长纹理对象的寿命，无法保留池中切片。
pub struct HardwareFrame {
    _lease: Lease,
    texture: ID3D11Texture2D,
    slice: u32,
    pool_size: u32,
    origin: [u32; 2],
    size: [u32; 2],
    info: FrameInfo,
    // Rust 按字段声明顺序析构，计数在帧租约和纹理均释放后减一。
    live: Live,
}

// SAFETY: 类型仅持有原生 D3D11VA 硬件帧，创建时验证设备允许多线程、即时上下文受保护。
// AVFrame 独占且不再修改，跨线程仅移动一次所有权；底层 AVBufferRef 引用计数线程安全。
// 内建 D3D11VA 池和 COM 纹理不绑定创建线程，无自定义帧释放回调，未实现 Sync。
unsafe impl Send for HardwareFrame {}

impl HardwareFrame {
    pub fn leases(&self) -> &HardwareLeases {
        &self.live.leases
    }
    pub fn leases_at_delivery(&self) -> usize {
        self.live.at_delivery
    }
    pub fn texture(&self) -> &ID3D11Texture2D {
        &self.texture
    }
    pub fn slice(&self) -> u32 {
        self.slice
    }
    pub fn pool_size(&self) -> u32 {
        self.pool_size
    }
    pub fn size(&self) -> [u32; 2] {
        self.size
    }
    pub fn crop_origin(&self) -> [u32; 2] {
        self.origin
    }
    pub fn pts_us(&self) -> Option<i64> {
        self.info.pts
    }
    pub fn duration_us(&self) -> i64 {
        self.info.duration
    }
    pub fn matrix(&self) -> ColorMatrix {
        self.info.matrix
    }
    pub fn full_range(&self) -> bool {
        self.info.full_range
    }
    pub fn sar(&self) -> [u32; 2] {
        self.info.sar
    }
    pub fn codec_name(&self) -> &'static str {
        self.info.codec.name()
    }
    pub fn pixel_format(&self) -> &'static str {
        "d3d11"
    }
    pub fn surface_format(&self) -> &'static str {
        "nv12"
    }
}

fn unsupported(description: &'static str) -> MediaError {
    MediaError::new("hardware", "unsupported", description)
}

fn native_error(error: windows::core::Error) -> MediaError {
    let kind = match error.code() {
        DXGI_ERROR_DEVICE_HUNG
        | DXGI_ERROR_DEVICE_REMOVED
        | DXGI_ERROR_DEVICE_RESET
        | DXGI_ERROR_DRIVER_INTERNAL_ERROR => "device_lost",
        _ => "d3d11",
    };
    MediaError {
        native_code: Some(error.code().0),
        ..MediaError::new("hardware", kind, "D3D11 设备操作失败")
    }
}

fn accepts_guid(id: av::AVCodecID, guid: windows::core::GUID) -> bool {
    match id {
        av::AVCodecID::AV_CODEC_ID_HEVC => guid == D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
        av::AVCodecID::AV_CODEC_ID_H264 => {
            guid == D3D11_DECODER_PROFILE_H264_VLD_NOFGT
                || guid == D3D11_DECODER_PROFILE_H264_VLD_FGT
        }
        _ => false,
    }
}

fn check_device(device: &ID3D11Device, par: &av::AVCodecParameters) -> Result<(), MediaError> {
    // HEVC Main 的 profile 和像素格式已在共用解码入口核对。AVC 保留原有硬解约束。
    if par.codec_id == av::AVCodecID::AV_CODEC_ID_H264
        && (!matches!(
            par.profile,
            av::AV_PROFILE_H264_BASELINE
                | av::AV_PROFILE_H264_CONSTRAINED_BASELINE
                | av::AV_PROFILE_H264_MAIN
                | av::AV_PROFILE_H264_HIGH
        ) || (par.format != av::AVPixelFormat::AV_PIX_FMT_YUV420P as i32
            && par.format != av::AVPixelFormat::AV_PIX_FMT_YUVJ420P as i32))
    {
        return Err(unsupported(
            "硬解要求 H.264 Baseline、Main 或 High 的 8 位 4:2:0 视频",
        ));
    }
    if !(1..=4096).contains(&par.width) || !(1..=2304).contains(&par.height) {
        return Err(unsupported("视频尺寸超出硬解范围"));
    }
    // SAFETY: 调用方保留设备引用，查询得到的 COM 对象由本函数持有；描述符只读且在调用期有效。
    unsafe {
        if device.GetCreationFlags() & D3D11_CREATE_DEVICE_SINGLETHREADED.0 != 0 {
            return Err(unsupported("不能跨线程使用单线程 D3D11 设备"));
        }
        let context = device.GetImmediateContext().map_err(native_error)?;
        let guard: ID3D11Multithread = context.cast().map_err(native_error)?;
        if !guard.GetMultithreadProtected().as_bool() {
            return Err(unsupported("即时上下文未启用多线程保护"));
        }
        let video: ID3D11VideoDevice = device.cast().map_err(native_error)?;
        for i in 0..video.GetVideoDecoderProfileCount() {
            let guid = video.GetVideoDecoderProfile(i).map_err(native_error)?;
            if !accepts_guid(par.codec_id, guid) {
                continue;
            }
            let desc = D3D11_VIDEO_DECODER_DESC {
                Guid: guid,
                SampleWidth: par.width as u32,
                SampleHeight: par.height as u32,
                OutputFormat: DXGI_FORMAT_NV12,
            };
            if video
                .CheckVideoDecoderFormat(&guid, desc.OutputFormat)
                .map_err(native_error)?
                .as_bool()
                && video
                    .GetVideoDecoderConfigCount(&desc)
                    .map_err(native_error)?
                    > 0
            {
                return Ok(());
            }
        }
    }
    Err(unsupported("设备不支持此视频规格的 VLD 与 NV12 输出"))
}

// SAFETY: 仅由以下 get_format 回调调用。FFmpeg 保证列表以 AV_PIX_FMT_NONE 结尾。
unsafe extern "C" fn select_format(
    context: *mut av::AVCodecContext,
    mut candidate: *const av::AVPixelFormat,
) -> av::AVPixelFormat {
    // SAFETY: 指针按 C 契约逐项推进，遇结束标志立即停止。只做常量比较和原子写入，
    // 不分配、不索引切片、不调用用户代码，不能从回调展开 panic。
    unsafe {
        while !candidate.is_null() && *candidate != av::AVPixelFormat::AV_PIX_FMT_NONE {
            if *candidate == FORMAT {
                return FORMAT;
            }
            candidate = candidate.add(1);
        }
        // 硬件初始化失败时 FFmpeg 可能删除硬件候选后再次协商，此时明确拒绝。
        if let Some(ctx) = context.as_ref()
            && let Some(rejected) = ctx.opaque.cast::<AtomicBool>().as_ref()
        {
            rejected.store(true, Ordering::Relaxed);
        }
    }
    av::AVPixelFormat::AV_PIX_FMT_NONE
}

struct D3d11va<'a> {
    device: &'a ID3D11Device,
    leases: HardwareLeases,
    rejected: Arc<AtomicBool>,
    // 持有当前池纹理的一个引用，以便可靠地按对象身份缓存不可变描述符。
    pool: Option<(ID3D11Texture2D, D3D11_TEXTURE2D_DESC)>,
}

impl D3d11va<'_> {
    fn describe(&mut self, texture: &ID3D11Texture2D) -> Result<D3D11_TEXTURE2D_DESC, MediaError> {
        if let Some((known, desc)) = &self.pool
            && known == texture
        {
            return Ok(*desc);
        }
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: texture 的所有者仍存活，GetDevice 返回独立引用，GetDesc 填充本地输出。
        unsafe {
            if texture.GetDevice().map_err(native_error)? != *self.device {
                return Err(unsupported("解码纹理来自另一台 D3D11 设备"));
            }
            texture.GetDesc(&mut desc);
        }
        if desc.Format != DXGI_FORMAT_NV12
            || desc.BindFlags & D3D11_BIND_DECODER.0 as u32 == 0
            || desc.CPUAccessFlags != 0
            || desc.MipLevels != 1
        {
            return Err(unsupported("未获得仅供 GPU 使用的 NV12 解码表面"));
        }
        self.pool = Some((texture.clone(), desc));
        Ok(desc)
    }
}

impl Backend for D3d11va<'_> {
    type Output = HardwareFrame;

    fn configure(
        &self,
        ctx: &mut av::AVCodecContext,
        codec: &av::AVCodec,
        par: &av::AVCodecParameters,
    ) -> Result<(), MediaError> {
        check_device(self.device, par)?;
        // SAFETY: codec 是 FFmpeg 返回的静态编解码器描述符，越界索引返回 NULL。
        let supported = (0..)
            .map_while(|i| unsafe { av::avcodec_get_hw_config(codec, i).as_ref() })
            .any(|config| {
                config.device_type == DEVICE
                    && config.pix_fmt == FORMAT
                    && config.methods & av::AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX as i32 != 0
            });
        if !supported {
            return Err(unsupported("当前视频解码器不支持 D3D11VA 设备协商"));
        }
        // SAFETY: 上下文尚未打开，由 Codec 独占。AVBufferRef 一经赋值即由 FFmpeg 持有，
        // 包括 init 和 open 失败路径都会在 avcodec_free_context 中归还。
        unsafe {
            ctx.hw_device_ctx = av::av_hwdevice_ctx_alloc(DEVICE);
            let hw = ctx
                .hw_device_ctx
                .as_ref()
                .and_then(|buffer| buffer.data.cast::<av::AVHWDeviceContext>().as_ref())
                .filter(|hw| !hw.hwctx.is_null())
                .ok_or_else(|| unsupported("无法分配 D3D11VA 设备上下文"))?;
            // 已核对 SDK libavutil/hwcontext_d3d11va.h。绑定未导出平台结构，仅读写首字段
            // AVD3D11VADeviceContext.device。clone 增加一次 COM 引用，into_raw 把对应的
            // Release 交给 FFmpeg。其他字段由库初始化，保留其内部递归锁。
            hw.hwctx
                .cast::<*mut c_void>()
                .write(self.device.clone().into_raw());
            check("hardware", av::av_hwdevice_ctx_init(ctx.hw_device_ctx))?;
        }
        // Arc 内地址稳定，后端晚于 AVCodecContext 析构，不在回调内增加或释放引用。
        ctx.opaque = Arc::as_ptr(&self.rejected).cast_mut().cast();
        ctx.get_format = Some(select_format);
        ctx.thread_count = 1;
        ctx.extra_hw_frames = 4; // 解码器要求之外，为有界呈现通道和当前提交保留的切片。
        ctx.apply_cropping = 0; // 保留 coded size 和四边裁剪，不能在 CPU 上偏移 GPU 指针。
        Ok(())
    }

    fn check_result(&self, code: i32) -> Result<(), MediaError> {
        if code >= 0 {
            return Ok(());
        }
        // SAFETY: 设备借用覆盖整个解码过程，错误时只查询移除原因。
        if let Err(removed) = unsafe { self.device.GetDeviceRemovedReason() } {
            return Err(MediaError {
                kind: "device_lost",
                ..native_error(removed)
            });
        }
        if self.rejected.load(Ordering::Relaxed) {
            return Err(MediaError {
                native_code: Some(code),
                ..unsupported("D3D11 像素格式协商失败")
            });
        }
        check(
            if code == av::AVERROR_INVALIDDATA {
                "decode"
            } else {
                "hardware"
            },
            code,
        )
    }

    fn wrap(&mut self, lease: Lease, info: FrameInfo) -> Result<HardwareFrame, MediaError> {
        let f = lease.data();
        if f.format != FORMAT as i32 || f.buf[0].is_null() || f.hw_frames_ctx.is_null() {
            return Err(unsupported("解码器未返回 D3D11 硬件帧"));
        }
        // SAFETY: AV_PIX_FMT_D3D11 的 data[0] 指向池持有的 ID3D11Texture2D。
        // 借用期间 lease 保持缓冲和设备存活，clone 给公开只读纹理句柄增加独立引用。
        let raw = f.data[0].cast::<c_void>();
        let texture = unsafe { ID3D11Texture2D::from_raw_borrowed(&raw) }
            .ok_or_else(|| unsupported("D3D11 纹理为空"))?
            .clone();
        let desc = self.describe(&texture)?;
        // SDK libavutil/pixfmt.h 定义 data[1] 是以 intptr_t 存放的切片索引，0 合法。
        let slice = u32::try_from(f.data[1].addr())
            .ok()
            .filter(|s| *s < desc.ArraySize)
            .ok_or_else(|| unsupported("纹理切片索引越界"))?;
        let crop = |coded: i32, limit: u32, start: usize, end: usize| {
            visible_axis(coded, limit, start, end).ok_or_else(|| unsupported("解码帧裁剪区域无效"))
        };
        let (x, w) = crop(f.width, desc.Width, f.crop_left, f.crop_right)?;
        let (y, h) = crop(f.height, desc.Height, f.crop_top, f.crop_bottom)?;
        Ok(HardwareFrame {
            _lease: lease,
            texture,
            slice,
            pool_size: desc.ArraySize,
            origin: [x, y],
            size: [w, h],
            info,
            live: self.leases.acquire(),
        })
    }
}

fn visible_axis(coded: i32, limit: u32, start: usize, end: usize) -> Option<(u32, u32)> {
    let coded = u32::try_from(coded).ok()?;
    let start = u32::try_from(start).ok()?;
    let len = coded
        .checked_sub(start)?
        .checked_sub(u32::try_from(end).ok()?)?;
    (coded <= limit && len > 0).then_some((start, len))
}

/// 只在渲染器提供并启用多线程保护的同一个设备上解码。调用方应保持有界的帧队列。
pub fn decode_hardware(
    path: &Path,
    device: &ID3D11Device,
    cancelled: &AtomicBool,
    on_frame: impl FnMut(HardwareFrame) -> bool,
) -> Result<DecodeStats, MediaError> {
    run_hardware(
        || Input::open(path).map(Feed::Local),
        device,
        cancelled,
        on_frame,
    )
}

pub(crate) fn run_hardware<'a>(
    open: impl FnOnce() -> Result<Feed<'a>, MediaError>,
    device: &ID3D11Device,
    cancelled: &AtomicBool,
    on_frame: impl FnMut(HardwareFrame) -> bool,
) -> Result<DecodeStats, MediaError> {
    let backend = D3d11va {
        device,
        leases: HardwareLeases::default(),
        rejected: Arc::default(),
        pool: None,
    };
    run(open, cancelled, backend, on_frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{
        Foundation::HMODULE,
        Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0},
    };

    #[test]
    fn decoder_profiles_never_cross_codec_boundaries() {
        use av::AVCodecID::{AV_CODEC_ID_H264, AV_CODEC_ID_HEVC};
        let avc = D3D11_DECODER_PROFILE_H264_VLD_NOFGT;
        let hevc = D3D11_DECODER_PROFILE_HEVC_VLD_MAIN;
        assert!(accepts_guid(AV_CODEC_ID_H264, avc));
        assert!(accepts_guid(AV_CODEC_ID_HEVC, hevc));
        assert!(!accepts_guid(AV_CODEC_ID_H264, hevc));
        assert!(!accepts_guid(AV_CODEC_ID_HEVC, avc));
        assert!(!accepts_guid(
            AV_CODEC_ID_HEVC,
            D3D11_DECODER_PROFILE_HEVC_VLD_MAIN10
        ));
    }

    #[test]
    fn leases_are_independent_before_first_delivery_and_after_retirement() {
        let other_window = HardwareLeases::default();
        let held = other_window.acquire();
        let cancelled_before_video = HardwareLeases::default();
        assert_eq!(cancelled_before_video.current(), 0);
        let generation = HardwareLeases::default();
        let first = generation.acquire();
        let second = generation.acquire();
        assert_eq!((first.at_delivery, second.at_delivery), (1, 2));
        let observer = generation.clone();
        drop(generation);
        std::thread::spawn(move || drop(first)).join().unwrap();
        assert_eq!(observer.current(), 1);
        assert_eq!(second.at_delivery, 2);
        drop(second);
        assert_eq!(observer.current(), 0);
        assert_eq!(other_window.current(), 1);
        drop(held);
        assert_eq!(other_window.current(), 0);
    }

    #[test]
    fn format_callback_never_accepts_software_or_legacy_d3d11() {
        use av::AVPixelFormat::*;
        let only_software = [AV_PIX_FMT_D3D11VA_VLD, AV_PIX_FMT_YUV420P, AV_PIX_FMT_NONE];
        let available = [AV_PIX_FMT_NV12, FORMAT, AV_PIX_FMT_YUV420P, AV_PIX_FMT_NONE];
        // SAFETY: 两个只读数组都包含结束标志；空上下文表示无错误接收者。
        unsafe {
            assert_eq!(
                select_format(std::ptr::null_mut(), available.as_ptr()),
                FORMAT
            );
            assert_eq!(
                select_format(std::ptr::null_mut(), only_software.as_ptr()),
                AV_PIX_FMT_NONE
            );
        }
        assert_eq!(unsupported("测试").exit_code(), 4);
    }

    #[test]
    fn device_loss_keeps_hresult() {
        let error = native_error(windows::core::Error::from_hresult(
            DXGI_ERROR_DEVICE_REMOVED,
        ));
        assert_eq!(error.stage, "hardware");
        assert_eq!(error.kind, "device_lost");
        assert_eq!(error.native_code, Some(DXGI_ERROR_DEVICE_REMOVED.0));
    }

    #[test]
    fn crop_bounds_are_checked() {
        assert_eq!(visible_axis(1088, 1088, 0, 8), Some((0, 1080)));
        assert_eq!(visible_axis(1088, 1088, 4, 4), Some((4, 1080)));
        assert_eq!(visible_axis(1088, 1080, 0, 0), None);
        assert_eq!(visible_axis(1088, 1088, 0, usize::MAX), None);
        assert_eq!(visible_axis(1088, 1088, 1000, 88), None);
    }

    fn new_device() -> ID3D11Device {
        let mut device = None;
        // SAFETY: 默认硬件适配器，输出槽有效；返回的 COM 引用只转交一次。
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
            .unwrap();
        }
        device.unwrap()
    }

    fn release_device(device: ID3D11Device) -> u32 {
        // SAFETY: 所有测试帧、上下文和辅助接口已释放。测试用 Release 代替封装的 Drop，
        // into_raw 交出且只交出一次最终引用；Release 返回后不再访问此设备。
        unsafe {
            let context = device.GetImmediateContext().unwrap();
            context.ClearState();
            context.Flush();
            drop(context);
            let release = device.vtable().base__.Release;
            release(device.into_raw())
        }
    }

    #[test]
    #[ignore = "需要支持 HEVC Main 的 D3D11VA 显卡和 SIMPLE_LIVE_DESKTOP_HEVC_FIXTURE"]
    fn fixture_a04_hardware() {
        let path = crate::decode::hevc_fixture();
        let mut reference = Vec::new();
        let expected = crate::decode(&path, |frame| {
            let yuv = frame.view();
            reference.push((frame.pts_us(), [yuv.width, yuv.height]));
            true
        })
        .unwrap();
        let device = new_device();
        // SAFETY: 设备尚未交给工作线程。开启多线程保护后立即释放临时上下文引用。
        unsafe {
            let mt: ID3D11Multithread = device.GetImmediateContext().unwrap().cast().unwrap();
            let _ = mt.SetMultithreadProtected(true);
        }
        let mut leases = None;
        let mut actual = Vec::new();
        let stats = decode_hardware(&path, &device, &AtomicBool::new(false), |frame| {
            assert_eq!(frame.codec_name(), "hevc");
            assert_eq!(frame.surface_format(), "nv12");
            assert!(frame.slice() < frame.pool_size());
            leases.get_or_insert_with(|| frame.leases().clone());
            actual.push((frame.pts_us(), frame.size()));
            true
        })
        .unwrap();
        assert_eq!(stats.frames, expected.frames);
        assert_eq!(actual, reference);
        assert!(!stats.cancelled && !stats.partial);
        assert_eq!(leases.unwrap().current(), 0);
        assert_eq!(release_device(device), 0);
        println!("hardware {stats:?}");
    }

    #[test]
    #[ignore = "需要支持 D3D11VA 的 Windows 显卡和 target/fixtures/av.flv"]
    fn fixture_v04() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/fixtures/av.flv");
        let cancelled = AtomicBool::new(false);
        let mut peak = 0;
        for cycle in 0..30 {
            let device = new_device();
            // SAFETY: 还没有开始并发使用设备，在本地配置后释放临时接口。
            unsafe {
                let mt: ID3D11Multithread = device.GetImmediateContext().unwrap().cast().unwrap();
                if cycle == 0 {
                    let dxgi: windows::Win32::Graphics::Dxgi::IDXGIDevice = device.cast().unwrap();
                    let adapter = dxgi.GetAdapter().unwrap().GetDesc().unwrap();
                    let name = String::from_utf16_lossy(&adapter.Description);
                    println!(
                        "adapter={} LUID={:08X}:{:08X}",
                        name.trim_end_matches('\0'),
                        adapter.AdapterLuid.HighPart,
                        adapter.AdapterLuid.LowPart
                    );
                    let _ = mt.SetMultithreadProtected(false);
                    let error = decode_hardware(&path, &device, &cancelled, |_| unreachable!())
                        .unwrap_err();
                    assert_eq!((error.stage, error.kind), ("hardware", "unsupported"));
                }
                let _ = mt.SetMultithreadProtected(true);
            }
            let mut held: Option<HardwareFrame> = None;
            let mut delivered = 0;
            let stats = decode_hardware(&path, &device, &cancelled, |frame| {
                delivered += 1;
                peak = peak.max(live_hardware_frames());
                assert_eq!(frame.size(), [1920, 1080]);
                assert_eq!(frame.crop_origin(), [0, 0]);
                assert_eq!(frame.matrix(), ColorMatrix::Bt709);
                assert!(!frame.full_range());
                assert_eq!(frame.sar(), [1, 1]);
                assert!(frame.duration_us() > 0);
                assert!(frame.slice() < frame.pool_size());
                if let Some(first) = &held {
                    // 首帧仍由消费者持有，绝不能复用同一个纹理切片。
                    assert!(first.texture() != frame.texture() || first.slice() != frame.slice());
                } else {
                    if cycle == 0 {
                        let mut desc = D3D11_TEXTURE2D_DESC::default();
                        // SAFETY: frame 仍持有已验证的纹理，输出结构体在调用期间独占。
                        unsafe { frame.texture().GetDesc(&mut desc) };
                        println!(
                            "first surface={desc:?} visible={:?} crop={:?} slice={}",
                            frame.size(),
                            frame.crop_origin(),
                            frame.slice()
                        );
                    }
                    held = Some(frame);
                }
                cycle == 0 || delivered < 5
            })
            .unwrap();
            if cycle == 0 {
                println!("D3D11VA {stats:?}");
                assert_eq!(stats.frames, 720);
                assert!(stats.drained > 0);
                assert_eq!(stats.first_pts_us, Some(33000));
                assert_eq!(stats.last_pts_us, Some(12016000));
                assert_eq!((stats.missing_pts, stats.non_monotonic), (0, 0));
                assert!(!stats.partial && !stats.cancelled);
            } else {
                assert!(stats.cancelled);
                assert_eq!((stats.frames, stats.drained), (5, 0));
            }
            assert_eq!(live_hardware_frames(), 1);
            let leases = held.as_ref().unwrap().leases().clone();
            assert_eq!(leases.current(), 1);
            std::thread::spawn(move || {
                let frame = held.unwrap();
                assert_eq!(frame.pts_us(), Some(33000));
                assert_eq!(frame.pixel_format(), "d3d11");
                assert_eq!(frame.surface_format(), "nv12");
                assert!(frame.pool_size() > 4);
            })
            .join()
            .unwrap();
            assert_eq!(live_hardware_frames(), 0);
            assert_eq!(leases.current(), 0);
            let refs = release_device(device);
            println!(
                "cycle={} frames={} live={} release={refs}",
                cycle + 1,
                stats.frames,
                live_hardware_frames()
            );
            assert_eq!(refs, 0);
        }
        println!("peak_live={peak}");
    }
}
