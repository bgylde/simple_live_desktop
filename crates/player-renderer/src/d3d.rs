use std::{
    slice,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use player_core::Yuv420;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    Win32::{
        Foundation::{
            DXGI_STATUS_OCCLUDED, HANDLE, HMODULE, HWND, RECT, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Graphics::{
            Direct3D::{
                D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0,
                D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
                Fxc::{D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile},
                ID3DBlob,
            },
            Direct3D11::*,
            DirectComposition::{
                DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget,
                IDCompositionVisual,
            },
            Dxgi::{Common::*, *},
        },
        System::Threading::WaitForSingleObject,
        UI::WindowsAndMessaging::{GetClientRect, IsIconic},
    },
    core::{HRESULT, Interface, Owned, PCSTR, s},
};

mod hardware;
mod visibility;
mod yuv;
pub use hardware::{GpuStats, HardwareView, create_decoder_device};
use visibility::Visibility;
pub use visibility::VisibilityStats;

const PATTERN: &[u8] = include_bytes!("pattern.hlsl");

#[derive(Clone, Copy)]
enum Input<'a> {
    Pattern(Duration),
    Video(Option<&'a Yuv420<'a>>),
}

#[derive(Clone, Copy)]
enum Submission<'a> {
    Shader(Input<'a>),
    Hardware(&'a HardwareView<'a>),
}

impl GpuStats {
    fn record_draw(
        &mut self,
        hardware: bool,
        elapsed: Duration,
        drawn: Result<bool>,
    ) -> Result<bool> {
        let us = Some(elapsed.as_micros() as u64);
        self.all_draw_max_us = self.all_draw_max_us.max(us);
        if hardware && drawn.is_ok() {
            self.draw_max_us = self.draw_max_us.max(us);
        }
        drawn
    }

    fn record_present(&mut self, hardware: bool, elapsed: Duration, code: HRESULT) -> Result<bool> {
        let us = Some(elapsed.as_micros() as u64);
        self.all_present_max_us = self.all_present_max_us.max(us);
        // OCCLUDED 是成功类 HRESULT，必须在 .ok() 之前识别。只统计 DXGI 的实际返回值。
        let accepted = match code {
            DXGI_STATUS_OCCLUDED => {
                self.present_occluded += 1;
                false
            }
            DXGI_ERROR_WAS_STILL_DRAWING => {
                self.present_still_drawing += 1;
                false
            }
            other => {
                other.ok().context("DXGI Present")?;
                true
            }
        };
        if hardware {
            self.present_rejected += u64::from(!accepted);
            self.present_max_us = self.present_max_us.max(us);
        }
        Ok(accepted)
    }
}

/// 独立窗口使用 HWND 交换链。复用窗口使用可卸载的下层 DComp 目标。
/// HWND 限定了线程归属。窗口所有者应在关闭窗口时一并销毁渲染器。
pub struct Renderer {
    hwnd: HWND,
    gpu: Option<Gpu>,
    embedded: bool,
    debug: bool,
    rebuilt: bool,
    submitted: u64,
    uploads: u64,
    stats: GpuStats,
    visibility_stats: VisibilityStats,
    wait_us: std::cell::Cell<u64>,
}

impl Renderer {
    /// `window` 需要使用 DirectComposition，不可已有另一个 HWND 翻转交换链。
    pub fn new(window: &impl HasWindowHandle) -> Result<Self> {
        Self::create(window, false, false)
    }

    /// 内嵌窗口必须将下层 DComp 目标留给视频。GPUI 占用上层目标。
    /// 释放后 DWM 再次显示原窗口材质，不能用不可移除的 HWND 画面代替。
    pub fn embedded(window: &impl HasWindowHandle) -> Result<Self> {
        Self::create(window, false, true)
    }

    /// 仅供安装 D3D11 调试层的开发机检查存活对象。调试层不可用时显式失败。
    pub fn new_debug(window: &impl HasWindowHandle) -> Result<Self> {
        Self::create(window, true, false)
    }

    fn create(window: &impl HasWindowHandle, debug: bool, embedded: bool) -> Result<Self> {
        let window = window
            .window_handle()
            .map_err(|e| anyhow::anyhow!("window_handle: {e}"))?;
        let RawWindowHandle::Win32(handle) = window.as_raw() else {
            bail!("需要 Win32 窗口");
        };
        let hwnd = HWND(handle.hwnd.get() as *mut _);
        let gpu = Gpu::new(hwnd, debug, embedded)?;
        Ok(Self {
            hwnd,
            embedded,
            gpu: Some(gpu),
            debug,
            rebuilt: false,
            submitted: 0,
            uploads: 0,
            stats: GpuStats::default(),
            visibility_stats: VisibilityStats::default(),
            wait_us: std::cell::Cell::new(0),
        })
    }

    /// 窗口线程只轮询，不阻塞。一次成功的检查为下一次提交保留配额。
    /// GPUI 调度回调与实际绘制可重复检查，不能消耗两次信号。
    /// 遮挡期间返回 false，调用方应先用 probe_visibility 尝试恢复。
    pub fn frame_ready(&mut self) -> bool {
        let Some(gpu) = &mut self.gpu else {
            return true;
        };
        if gpu.visibility.occluded() {
            return false;
        }
        if let Some(gate) = &mut gpu.gate {
            match gate.poll() {
                Some(ready) => {
                    self.stats.latency_deferrals += u64::from(!ready);
                    return ready;
                }
                None => {
                    // 驱动未发信号或句柄失效。让普通非阻塞 Present 检测设备丢失。
                    gpu.gate = None;
                    self.stats.gate_fallbacks += 1;
                }
            }
        }
        true
    }

    /// 只在低频指标快照中查询当前交换链的提交序号和 DXGI 帧统计。
    /// 设备重建会重置序号，统计不可用或不连续时返回 None。
    pub fn present_counts(&self) -> (Option<u32>, Option<u32>) {
        let Some(gpu) = &self.gpu else {
            return (None, None);
        };
        let mut stats = DXGI_FRAME_STATISTICS::default();
        // SAFETY: 窗口线程持有交换链，帧统计输出仅在调用期间写入。
        unsafe {
            (
                gpu.swap.GetLastPresentCount().ok(),
                gpu.swap
                    .GetFrameStatistics(&mut stats)
                    .ok()
                    .map(|_| stats.PresentCount),
            )
        }
    }

    pub fn adapter(&self) -> &str {
        self.gpu.as_ref().map_or("unavailable", |gpu| &gpu.adapter)
    }

    /// `area` 是物理像素 [左, 上, 宽, 高]。true 仅表示 DXGI 接受了提交。
    /// 客户区不可见、为空或交换链忙时返回 false，调用方可在下次刷新重试。
    pub fn present(&mut self, area: [u32; 4], time: Duration) -> Result<bool> {
        self.present_input(area, Input::Pattern(time))
    }

    /// Some 上传一帧，包括暂时不可见时。None 用于重试 Present 或缩放重绘。
    /// 无缓存时返回 false。设备丢失后通过 has_yuv 判断是否需要重新上传。
    pub fn present_yuv(&mut self, area: [u32; 4], frame: Option<&Yuv420<'_>>) -> Result<bool> {
        self.present_input(area, Input::Video(frame))
    }

    /// 三个平面全部提交一次记一次上传，包括设备恢复后的重新上传。
    pub fn uploads(&self) -> u64 {
        self.uploads
    }

    pub fn has_yuv(&self) -> bool {
        self.gpu.as_ref().is_some_and(|gpu| gpu.video.is_some())
    }

    /// 先停止向旧设备提交解码任务。新设备只能接收基于新设备创建的帧。
    pub fn recover(&mut self) -> Result<()> {
        if self.rebuilt {
            bail!("D3D11 设备重建次数已耗尽");
        }
        self.rebuilt = true;
        self.release();
        self.gpu =
            Some(Gpu::new(self.hwnd, self.debug, self.embedded).context("D3D11 重建设备失败")?);
        Ok(())
    }

    fn present_input(&mut self, area: [u32; 4], input: Input<'_>) -> Result<bool> {
        let size = client_size(self.hwnd)?;
        let source = Submission::Shader(input);
        match self.submit(size, area, source) {
            Ok(accepted) => Ok(accepted),
            Err(error) => {
                let Some(gpu) = &self.gpu else {
                    return Err(error);
                };
                // SAFETY: 当前线程独占仍存活的设备，只读取丢失原因。
                let Err(reason) = (unsafe { gpu.device.GetDeviceRemovedReason() }) else {
                    return Err(error);
                };
                let error = error.context(format!("D3D11 device lost ({reason})"));
                if self.rebuilt {
                    return Err(error);
                }
                eprintln!("{error:#}, rebuilding once");
                self.recover()?;
                self.submit(size, area, source)
            }
        }
    }

    // 所有路径共用计时和提交入口。只有着色器输入可在设备恢复后重试；
    // 硬解纹理属于原设备，错误必须交还上层会话。
    fn submit(&mut self, size: [u32; 2], area: [u32; 4], source: Submission<'_>) -> Result<bool> {
        let gpu = self.gpu.as_mut().context("D3D11 设备不可用")?;
        // 不依赖宿主是否使用帧门控。遮挡中不触碰后缓冲，也不提交硬解纹理。
        if !gpu.probe_visibility(&mut self.stats, &mut self.visibility_stats)? {
            if let Submission::Shader(Input::Video(Some(frame))) = source {
                // 保持 present_yuv(Some) 后可用 None 重绘最新帧的约定。
                gpu.hardware = None;
                gpu.upload(frame, &mut self.uploads)?;
            }
            return Ok(false);
        }
        let hardware = matches!(source, Submission::Hardware(_));
        let begin = Instant::now();
        let drawn = match source {
            Submission::Shader(input) => gpu.draw(size, area, input, &mut self.uploads),
            Submission::Hardware(frame) => gpu.draw_hardware(size, area, frame, &mut self.stats),
        };
        if !self.stats.record_draw(hardware, begin.elapsed(), drawn)? {
            return Ok(false);
        }
        let accepted = gpu.present(&mut self.stats, &mut self.visibility_stats, hardware)?;
        self.submitted += u64::from(accepted);
        Ok(accepted)
    }

    fn release(&mut self) {
        if let Some(gpu) = self.gpu.take() {
            // SAFETY: 窗口线程独占交换链。清除绑定并释放所有后缓冲引用，
            // 再提交延迟销毁请求，让同一 HWND 能创建新交换链。驱动保留在途引用。
            unsafe {
                gpu.context.ClearState();
                drop(gpu.hardware);
                drop(gpu.target);
                drop(gpu.layer);
                drop(gpu.swap);
                gpu.context.Flush();
            }
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        self.release();
        eprintln!(
            "renderer dropped: submitted={} device_rebuild={} uploads={}",
            self.submitted, self.rebuilt, self.uploads
        );
    }
}

fn client_size(hwnd: HWND) -> Result<[u32; 2]> {
    let mut rect = RECT::default();
    // SAFETY: 仅查询本线程窗口；句柄不解引用，RECT 在整个调用期间可写。
    unsafe {
        if IsIconic(hwnd).as_bool() {
            return Ok([0, 0]);
        }
        GetClientRect(hwnd, &mut rect)?;
    }
    Ok([rect.right.max(0) as u32, rect.bottom.max(0) as u32])
}

struct FrameGate {
    handle: Owned<HANDLE>,
    reserved: bool,
    stalled: Option<Instant>,
}

impl FrameGate {
    fn new(swap: &IDXGISwapChain1) -> Option<Self> {
        let chain: IDXGISwapChain2 = swap.cast().ok()?;
        // SAFETY: 交换链使用 FRAME_LATENCY_WAITABLE_OBJECT 创建。有效句柄由
        // 调用方 CloseHandle，Owned 独占并在重建或退出时释放。
        unsafe {
            chain.SetMaximumFrameLatency(1).ok()?;
            let handle = chain.GetFrameLatencyWaitableObject();
            if handle.is_invalid() {
                return None;
            }
            Some(Self {
                handle: Owned::new(handle),
                reserved: false,
                stalled: None,
            })
        }
    }

    fn poll(&mut self) -> Option<bool> {
        if self.reserved {
            return Some(true);
        }
        // SAFETY: 当前线程持有有效句柄，超时为 0，不阻塞事件循环。
        match unsafe { WaitForSingleObject(*self.handle, 0) } {
            WAIT_OBJECT_0 => {
                self.stalled = None;
                self.reserved = true;
                Some(true)
            }
            WAIT_TIMEOUT
                if self.stalled.get_or_insert_with(Instant::now).elapsed()
                    < Duration::from_millis(250) =>
            {
                Some(false)
            }
            _ => None,
        }
    }
}

/// 与交换链同寿命，仅在建立与拆除时提交树变化。逐帧更新只需 Present。
struct VideoLayer {
    target: IDCompositionTarget,
    device: IDCompositionDevice,
}

impl VideoLayer {
    fn attach(hwnd: HWND, dxgi: &IDXGIDevice1, swap: &IDXGISwapChain1) -> Result<Self> {
        // SAFETY: 同一 GUI 线程持有 HWND 和同一适配器创建的设备与交换链。
        // SetRoot 持有 visual，SetContent 持有 swap，目标在交换链之前解除。
        unsafe {
            let device: IDCompositionDevice = DCompositionCreateDevice(dxgi)?;
            let target = device.CreateTargetForHwnd(hwnd, false)?;
            let visual = device.CreateVisual()?;
            visual.SetContent(swap)?;
            target.SetRoot(&visual)?;
            device.Commit()?;
            Ok(Self { target, device })
        }
    }
}

impl Drop for VideoLayer {
    fn drop(&mut self) {
        // SAFETY: 在窗口线程上只清空自己的下层目标，不借用 HWND 或 GPUI 的树。
        // 已移除设备可以拒绝提交，随后照常释放所有 COM 引用。
        let detached = unsafe {
            self.target
                .SetRoot(None::<&IDCompositionVisual>)
                .and_then(|()| self.device.Commit())
        };
        if let Err(error) = detached {
            eprintln!("video_layer_detach_failed={:?}", error.code());
        }
    }
}

struct Gpu {
    adapter: String,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    pattern: Option<PixelShader<1>>,
    video: Option<yuv::Video>,
    hardware: Option<Box<hardware::Hardware>>,
    video_support: bool,
    layer: Option<VideoLayer>,
    swap: IDXGISwapChain1,
    swap_flags: DXGI_SWAP_CHAIN_FLAG,
    gate: Option<FrameGate>,
    visibility: Visibility,
    size: [u32; 2],
    vertex_bound: bool,
    target: Option<ID3D11RenderTargetView>,
}

impl Gpu {
    fn new(hwnd: HWND, debug: bool, embedded: bool) -> Result<Self> {
        let size = client_size(hwnd)?.map(|v| v.max(1));
        let (device, context, video_support) = hardware::create_device(debug)?;
        let dxgi: IDXGIDevice1 = device.cast()?;
        let mut desc = DXGI_SWAP_CHAIN_DESC1 {
            Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
            Width: size[0],
            Height: size[1],
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: if embedded {
                DXGI_SCALING_STRETCH
            } else {
                DXGI_SCALING_NONE
            },
            SwapEffect: if embedded {
                DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL
            } else {
                DXGI_SWAP_EFFECT_FLIP_DISCARD
            },
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };
        // SAFETY: 工厂与设备来自相同 DXGI 适配器；窗口在本线程，描述符只在调用内读取。
        let (swap, info) = unsafe {
            dxgi.SetMaximumFrameLatency(1)?;
            let adapter = dxgi.GetAdapter()?;
            let factory: IDXGIFactory2 = adapter.GetParent()?;
            let create = |desc: &DXGI_SWAP_CHAIN_DESC1| {
                if embedded {
                    factory.CreateSwapChainForComposition(&device, desc, None)
                } else {
                    factory.CreateSwapChainForHwnd(&device, hwnd, desc, None, None)
                }
            };
            let swap = match create(&desc) {
                Ok(swap) => swap,
                Err(_) => {
                    desc.Flags = 0;
                    create(&desc).context("创建视频交换链")?
                }
            };
            factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;
            (swap, adapter.GetDesc()?)
        };
        let name = String::from_utf16_lossy(&info.Description);
        let adapter = format!(
            "{} LUID={:08X}:{:08X}",
            name.trim_end_matches('\0'),
            info.AdapterLuid.HighPart,
            info.AdapterLuid.LowPart
        );
        let layer = embedded
            .then(|| VideoLayer::attach(hwnd, &dxgi, &swap))
            .transpose()
            .context("绑定独立视频层")?;
        let kind = if embedded { "DComp" } else { "HWND" };
        eprintln!("renderer created: D3D11 DXGI {kind} {adapter}");
        Ok(Self {
            adapter,
            layer,
            device,
            context,
            pattern: None,
            video: None,
            hardware: None,
            video_support,
            swap_flags: DXGI_SWAP_CHAIN_FLAG(desc.Flags as i32),
            gate: if desc.Flags != 0 {
                FrameGate::new(&swap)
            } else {
                None
            },
            swap,
            visibility: Visibility::default(),
            size,
            vertex_bound: false,
            target: None,
        })
    }

    fn present(
        &mut self,
        stats: &mut GpuStats,
        detail: &mut VisibilityStats,
        hardware: bool,
    ) -> Result<bool> {
        let begin = Instant::now();
        // SAFETY: 后缓冲在本线程完成绘制，交换链和对应窗口仍存活。
        let code = unsafe { self.swap.Present(0, DXGI_PRESENT_DO_NOT_WAIT) };
        let end = Instant::now();
        self.visibility.observe(detail, code, end);
        let accepted = stats.record_present(hardware, end - begin, code)?;
        // 未提交时保留本次配额，避免重试等待一个不会到达的新信号。
        if accepted && let Some(gate) = &mut self.gate {
            gate.reserved = false;
        }
        Ok(accepted)
    }

    fn upload(&mut self, frame: &Yuv420<'_>, uploads: &mut u64) -> Result<()> {
        yuv::upload(&mut self.video, &self.device, &self.context, frame)?;
        *uploads += 1;
        Ok(())
    }

    fn draw(
        &mut self,
        size: [u32; 2],
        area: [u32; 4],
        input: Input<'_>,
        uploads: &mut u64,
    ) -> Result<bool> {
        // 软件回退或切回图案后不再持有解码纹理、处理器和旧输出视图。
        self.hardware = None;
        let display = match input {
            Input::Pattern(_) => [16., 9.],
            Input::Video(frame) => {
                if let Some(frame) = frame {
                    self.upload(frame, uploads)?;
                }
                let Some(video) = &self.video else {
                    return Ok(false);
                };
                video.display
            }
        };
        let Some([x, y, w, h]) = super::viewport(area, size, display) else {
            return Ok(false);
        };
        let viewport = D3D11_VIEWPORT {
            TopLeftX: x,
            TopLeftY: y,
            Width: w,
            Height: h,
            MinDepth: 0.,
            MaxDepth: 1.,
        };
        self.ensure_shader_target(size)?;
        match input {
            Input::Pattern(time) => {
                let pattern = match &mut self.pattern {
                    Some(shader) => shader,
                    None => self
                        .pattern
                        .insert(PixelShader::new(&self.device, PATTERN)?),
                };
                // 扫描条按时间定位，不依赖刷新率。
                pattern.bind(
                    &self.context,
                    &[[
                        time.as_secs_f32(),
                        1. / w,
                        1. / h,
                        (time.as_secs_f64() % 8. / 8.) as f32,
                    ]],
                );
            }
            Input::Video(_) => self
                .video
                .as_ref()
                .context("YUV surface missing")?
                .bind(&self.context),
        }
        self.draw_triangle(viewport, matches!(input, Input::Video(_)))?;
        Ok(true)
    }

    fn resize(&mut self, size: [u32; 2]) -> Result<()> {
        // SAFETY: 交换链属于当前线程。ResizeBuffers 前解除全部后缓冲绑定与引用。
        unsafe {
            if self.size != size {
                self.context.OMSetRenderTargets(None, None);
                if let Some(hw) = self.hardware.as_mut() {
                    hw.release_output();
                }
                self.target = None;
                self.swap
                    .ResizeBuffers(0, size[0], size[1], DXGI_FORMAT_UNKNOWN, self.swap_flags)
                    .context("ResizeBuffers")?;
                self.size = size;
            }
        }
        Ok(())
    }

    fn ensure_shader_target(&mut self, size: [u32; 2]) -> Result<()> {
        self.resize(size)?;
        if self.target.is_none() {
            // VideoProcessor 直接持有自己的输出视图，只有软件或图案路径需要
            // 全屏三角形。ResizeBuffers 使 RTV 失效，但不解除顶点着色器绑定。
            if !self.vertex_bound {
                bind_vertex(&self.device, &self.context)?;
                self.vertex_bound = true;
            }
            // SAFETY: 在交换链所属线程为当前后缓冲创建视图，尺寸变化时先释放。
            unsafe {
                let back: ID3D11Texture2D = self.swap.GetBuffer(0)?;
                self.device
                    .CreateRenderTargetView(&back, None, Some(&mut self.target))?;
            }
        }
        Ok(())
    }

    fn draw_triangle(&self, viewport: D3D11_VIEWPORT, sampled: bool) -> Result<()> {
        // SAFETY: 图形状态仅由窗口线程管理。绘制后解除纹理绑定以便下次上传。
        unsafe {
            let target = self.target.as_ref().context("D3D11 target missing")?;
            self.context
                .OMSetRenderTargets(Some(slice::from_ref(&self.target)), None);
            self.context
                .ClearRenderTargetView(target, &[0., 0., 0., 1.]);
            self.context.RSSetViewports(Some(&[viewport]));
            self.context.Draw(3, 0);

            if sampled {
                self.context
                    .PSSetShaderResources(0, Some(&[None, None, None]));
            }
        }
        Ok(())
    }
}

fn bind_vertex(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Result<()> {
    let vs = compile(PATTERN, s!("vertex"), s!("vs_5_0"))?;
    let mut vertex = None;
    // SAFETY: 着色器字节码在创建期间由局部 blob 持有。上下文持有绑定对象的 COM 引用，
    // 生成顶点基于 SV_VertexID，无外部顶点缓冲或输入布局。
    unsafe {
        device.CreateVertexShader(bytes(&vs), None, Some(&mut vertex))?;
        context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        context.VSSetShader(vertex.as_ref().context("vertex shader missing")?, None);
    }
    Ok(())
}

struct PixelShader<const ROWS: usize> {
    shader: ID3D11PixelShader,
    constants: ID3D11Buffer,
}

impl<const ROWS: usize> PixelShader<ROWS> {
    fn new(device: &ID3D11Device, source: &'static [u8]) -> Result<Self> {
        let ps = compile(source, s!("pixel"), s!("ps_5_0"))?;
        let mut shader = None;
        let mut constants = None;
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<[[f32; 4]; ROWS]>() as u32,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            Usage: D3D11_USAGE_DEFAULT,
            ..Default::default()
        };
        // SAFETY: 编译器 blob 在创建期间有效，输出为同一设备的自持有 COM 对象。
        unsafe {
            device.CreatePixelShader(bytes(&ps), None, Some(&mut shader))?;
            device.CreateBuffer(&desc, None, Some(&mut constants))?;
        }
        Ok(Self {
            shader: shader.context("pixel shader missing")?,
            constants: constants.context("D3D11 constants missing")?,
        })
    }

    fn bind(&self, context: &ID3D11DeviceContext, params: &[[f32; 4]; ROWS]) {
        // SAFETY: 源数组大小与常量缓冲精确匹配。UpdateSubresource 返回前完成源数据复制。
        unsafe {
            context.UpdateSubresource(&self.constants, 0, None, params.as_ptr().cast(), 0, 0);
            context.PSSetShader(&self.shader, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
        }
    }
}

fn bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: 本模块只接收编译器创建的只读 blob。切片长度由 blob 提供，借用不超过其寿命。
    unsafe { slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}

fn compile(source: &'static [u8], entry: PCSTR, profile: PCSTR) -> Result<ID3DBlob> {
    let mut code = None;
    let mut diagnostics = None;
    // SAFETY: 源码、以 NUL 结尾的入口名和目标名均为静态数据，输出只写入本地 COM 容器。
    unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("player.hlsl"),
            None,
            None,
            entry,
            profile,
            D3DCOMPILE_ENABLE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut diagnostics),
        )
    }
    .with_context(|| {
        diagnostics
            .as_ref()
            .map(|d| String::from_utf8_lossy(bytes(d)).into_owned())
            .unwrap_or_else(|| "D3DCompile".into())
    })?;
    code.context("HLSL bytecode missing")
}

#[cfg(test)]
mod tests;
