//! D3D11VA 解码和呈现共用一个启用多线程保护的即时上下文。
//! 解码器的帧租约至少覆盖 present_hardware 调用。提交读命令后，解码器才能
//! 回收切片；复用切片的写入也排在同一上下文中，因而在读取之后执行。
//! 事件查询仅用于限制在途工作和停机检查，不代替帧租约。

use super::*;
use player_core::ColorMatrix;
use std::time::Instant;

mod processor;
#[cfg(test)]
mod tests;
use processor::Processor;

/// 本应用显式发出的 GPU 工作，包含重绘。驱动内部行为不在计数范围内。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpuStats {
    /// 成功的 VideoProcessorBlt 次数。
    pub video_processes: u64,
    /// 显式同设备视频复制次数。当前直接读取 NV12，未发出 CopySubresourceRegion。
    pub gpu_copies: u64,
    /// 显式读取像素的次数，仅测试捕获使用。
    pub readbacks: u64,
    /// 跨设备共享的帧数。当前路径拒绝其他设备的纹理。
    pub shared_frames: u64,
    /// 三个 GPU 事件槽都在使用而推迟的提交次数。
    pub pool_exhaustions: u64,
    /// wait_idle 中 Flush 至完成或超时的累计墙钟微秒数。
    pub wait_us: u64,
    /// 硬件帧提交后尚未观察到 GPU 完成的事件数峰值。
    pub peak_in_flight: u64,
    pub waitable_active: bool,
    pub latency_deferrals: u64,
    pub gate_fallbacks: u64,
    pub pool_flushes: u64,
    /// 仅硬解路径实际调用 Present 后返回遮挡或仍在绘制的次数，保留旧统计口径。
    pub present_rejected: u64,
    /// 硬解渲染路径的 CPU 端调用耗时，含驱动开销，非 GPU 执行时间。
    pub draw_max_us: Option<u64>,
    pub present_max_us: Option<u64>,
    /// 以下覆盖硬解、软件帧、图案和重绘，按 Renderer 生命周期累计，设备重建不清零。
    /// 实际 Present 返回 DXGI_STATUS_OCCLUDED 的次数，不含最小化等绘制前跳过。
    pub present_occluded: u64,
    /// 实际 Present 返回 DXGI_ERROR_WAS_STILL_DRAWING 的次数，不含帧延迟门控。
    pub present_still_drawing: u64,
    /// 真实调用 DXGI_PRESENT_TEST 的次数，不计为视频提交、拒绝或提交耗时。
    pub visibility_probes: u64,
    /// TEST 返回 S_OK 并退出遮挡的次数；设备重建不计为测试恢复。
    pub visibility_recoveries: u64,
    /// 遮挡中因尚未达到探测间隔而跳过的探测请求次数。
    pub visibility_deferred: u64,
    /// 应用显式请求的单次遮挡注入，独立于实际 Present HRESULT。
    pub occlusion_injections: u64,
    /// CPU 端 Draw 和 Present 调用峰值（微秒），包含错误返回；未调用时为 None。
    pub all_draw_max_us: Option<u64>,
    pub all_present_max_us: Option<u64>,
}

pub struct HardwareView<'a> {
    pub texture: &'a ID3D11Texture2D,
    pub slice: u32,
    pub size: [u32; 2],
    pub crop_origin: [u32; 2],
    pub matrix: ColorMatrix,
    pub full_range: bool,
    pub sar: [u32; 2],
}

impl HardwareView<'_> {
    fn validate(&self, device: &ID3D11Device) -> Result<[u32; 2]> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: 调用方持有纹理和对应帧租约，查询不会修改资源。
        unsafe {
            if self.texture.GetDevice()?.as_raw() != device.as_raw() {
                bail!("D3D11VA 帧与渲染器不属于同一设备");
            }
            self.texture.GetDesc(&mut desc);
        }
        let [x, y] = self.crop_origin;
        let [w, h] = self.size;
        if desc.Format != DXGI_FORMAT_NV12
            || desc.MipLevels != 1
            || desc.SampleDesc.Count != 1
            || desc.Usage != D3D11_USAGE_DEFAULT
            || self.slice >= desc.ArraySize
            || self.size.contains(&0)
            || self.sar.contains(&0)
            || w > desc.Width.saturating_sub(x)
            || h > desc.Height.saturating_sub(y)
        {
            bail!("无效的 NV12 解码纹理、数组切片、裁剪范围或像素比例");
        }
        Ok([desc.Width, desc.Height])
    }
}

fn device_with_flags(
    flags: D3D11_CREATE_DEVICE_FLAG,
) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device = None;
    let mut context = None;
    // SAFETY: 系统选择硬件适配器，输出槽均为本次调用独占，返回 COM 引用交由 Rust 持有。
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            flags,
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .context("D3D11CreateDevice")?;
    }
    Ok((
        device.context("D3D11 device missing")?,
        context.context("D3D11 context missing")?,
    ))
}

fn video_device(flags: D3D11_CREATE_DEVICE_FLAG) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (device, context) = device_with_flags(flags | D3D11_CREATE_DEVICE_VIDEO_SUPPORT)?;
    let _: ID3D11VideoDevice = device.cast()?;
    let protection: ID3D11Multithread = context.cast()?;
    // SAFETY: 设备尚未共享给 FFmpeg。Set 返回旧值，因此另行检查生效状态。
    unsafe {
        let _ = protection.SetMultithreadProtected(true);
        if !protection.GetMultithreadProtected().as_bool() {
            bail!("D3D11 即时上下文多线程保护未启用");
        }
    }
    Ok((device, context))
}

/// 无窗口解码测试使用相同的设备创建和多线程保护策略。
pub fn create_decoder_device() -> Result<ID3D11Device> {
    Ok(video_device(D3D11_CREATE_DEVICE_BGRA_SUPPORT)?.0)
}

pub(super) fn create_device(debug: bool) -> Result<(ID3D11Device, ID3D11DeviceContext, bool)> {
    let mut flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
    if debug {
        flags |= D3D11_CREATE_DEVICE_DEBUG;
    }
    match video_device(flags) {
        Ok((device, context)) => Ok((device, context, true)),
        Err(err) => {
            eprintln!("D3D11 video device unavailable ({err:#}), retrying graphics only");
            let (device, context) = device_with_flags(flags)?;
            Ok((device, context, false))
        }
    }
}

impl Renderer {
    pub fn decoder_device(&self) -> Result<ID3D11Device> {
        let gpu = self.gpu.as_ref().context("D3D11 设备不可用")?;
        if !gpu.video_support {
            bail!("当前 D3D11 设备不支持视频解码或多线程保护");
        }
        Ok(gpu.device.clone())
    }

    pub fn gpu_stats(&self) -> GpuStats {
        GpuStats {
            wait_us: self.wait_us.get(),
            waitable_active: self.gpu.as_ref().is_some_and(|gpu| gpu.gate.is_some()),
            ..self.stats
        }
    }

    /// 换代时停止提交后轮询。旧帧租约由调用方持有至返回 true。
    /// 保留设备与交换链，移除视频处理器缓存的数组切片视图和旧软件平面。
    pub fn retire_video(&mut self) -> Result<bool> {
        let gpu = self.gpu.as_mut().context("D3D11 设备不可用")?;
        if let Some(hw) = &mut gpu.hardware {
            // 独立于热路径的三个复用槽，显式为最后一次 Present 后的命令流打标。
            if hw.pending > 0 {
                if hw.retiring.is_none() {
                    let event = query(&gpu.device)?;
                    // SAFETY: 事件与上下文来自同一设备。停发旧画面后只排入一次，不阻塞 UI。
                    unsafe {
                        gpu.context.End(&event);
                        gpu.context.Flush();
                    }
                    hw.retiring = Some(event);
                }
                if !ready(&gpu.context, hw.retiring.as_ref().unwrap())? {
                    return Ok(false);
                }
                hw.retiring = None;
            }
            hw.pending = 0;
            hw.release_output();
        }
        gpu.video = None;
        Ok(true)
    }

    /// false 表示不可见、交换链忙或 GPU 队列已满，调用方应保留租约以便重试。
    /// 硬件错误交给会话控制器，原设备上的 AVFrame 不会用于重建后的设备。
    pub fn present_hardware(&mut self, area: [u32; 4], frame: &HardwareView<'_>) -> Result<bool> {
        let size = client_size(self.hwnd)?;
        self.submit(size, area, Submission::Hardware(frame))
    }

    /// 仅在停止生产并离开窗口事件循环后调用。等待时间上限为两秒。
    pub fn wait_idle(&self) -> Result<()> {
        let gpu = self.gpu.as_ref().context("D3D11 设备不可用")?;
        let event = query(&gpu.device)?;
        let start = Instant::now();
        // SAFETY: 事件来自当前设备；先提交截至此处的命令，后续轮询不持有上下文锁。
        unsafe {
            gpu.context.End(&event);
            gpu.context.Flush();
        }
        let result = loop {
            match ready(&gpu.context, &event) {
                Ok(true) => break Ok(()),
                Err(e) => break Err(e),
                Ok(false) if start.elapsed() >= Duration::from_secs(2) => {
                    break Err(anyhow::anyhow!("D3D11 GPU idle timeout"));
                }
                Ok(false) => std::thread::sleep(Duration::from_millis(1)),
            }
        };
        self.wait_us.set(
            self.wait_us
                .get()
                .saturating_add(start.elapsed().as_micros() as u64),
        );
        result
    }
}

fn query(device: &ID3D11Device) -> Result<ID3D11Query> {
    let mut event = None;
    let desc = D3D11_QUERY_DESC {
        Query: D3D11_QUERY_EVENT,
        MiscFlags: 0,
    };
    // SAFETY: 描述符与输出引用在本次调用中有效。
    unsafe {
        device.CreateQuery(&desc, Some(&mut event))?;
    }
    event.context("D3D11 query missing")
}

fn ready(context: &ID3D11DeviceContext, event: &ID3D11Query) -> Result<bool> {
    // windows-rs 的 GetData 包装会把 S_FALSE 和 S_OK 都转为 Ok(())。
    // SAFETY: 通过同一 COM 接口的原始 HRESULT 区分尚未就绪。空输出且长度为零
    // 是 GetData 文档定义的只查询状态方式。Event 已在该上下文调用 End。
    let status = unsafe {
        (context.vtable().GetData)(
            context.as_raw(),
            event.as_raw(),
            std::ptr::null_mut(),
            0,
            D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32,
        )
    };
    status.ok()?;
    Ok(status == windows::Win32::Foundation::S_OK)
}

pub(super) struct Hardware {
    processor: Option<Processor>,
    retiring: Option<ID3D11Query>,
    events: [ID3D11Query; 3],
    pending: usize,
    flushed: bool,
}

impl Hardware {
    fn new(device: &ID3D11Device) -> Result<Self> {
        Ok(Self {
            processor: None,
            retiring: None,
            events: [query(device)?, query(device)?, query(device)?],
            pending: 0,
            flushed: false,
        })
    }

    pub(super) fn release_output(&mut self) {
        self.processor = None;
    }

    fn available(&mut self, context: &ID3D11DeviceContext, stats: &mut GpuStats) -> Result<bool> {
        while self.pending > 0 && ready(context, &self.events[0])? {
            self.events.rotate_left(1);
            self.pending -= 1;
        }
        if self.pending == self.events.len() {
            // 同一批在途事件只 Flush 一次，后续刷新只轮询 DONOTFLUSH。
            if !self.flushed {
                // SAFETY: 事件由此上下文发出，提交命令后不等待完成。
                unsafe {
                    context.Flush();
                }
                self.flushed = true;
                stats.pool_flushes += 1;
            }
            return Ok(false);
        }
        Ok(true)
    }

    fn draw(
        &mut self,
        gpu: &Gpu,
        frame: &HardwareView<'_>,
        storage: [u32; 2],
        viewport: [f32; 4],
        stats: &mut GpuStats,
    ) -> Result<()> {
        // 驱动无法直接处理时交由会话按解码模式失败或回退。此处不做隐式复制。
        Processor::process(&mut self.processor, gpu, frame, storage, viewport)?;
        stats.video_processes += 1;
        // SAFETY: 当前槽未在途，事件排在本帧的读取和绘制之后。
        unsafe {
            gpu.context.End(&self.events[self.pending]);
        }
        self.pending += 1;
        self.flushed = false;
        stats.peak_in_flight = stats.peak_in_flight.max(self.pending as u64);
        Ok(())
    }
}

impl Gpu {
    pub(super) fn draw_hardware(
        &mut self,
        size: [u32; 2],
        area: [u32; 4],
        frame: &HardwareView<'_>,
        stats: &mut GpuStats,
    ) -> Result<bool> {
        if !self.video_support {
            bail!("D3D11 视频支持不可用");
        }
        let storage = frame.validate(&self.device)?;
        let display = [
            frame.size[0] as f32 * frame.sar[0] as f32,
            frame.size[1] as f32 * frame.sar[1] as f32,
        ];
        let Some(viewport) = crate::viewport(area, size, display) else {
            return Ok(false);
        };
        self.resize(size)?;
        let mut hw = match self.hardware.take() {
            Some(hw) => hw,
            None => Box::new(Hardware::new(&self.device)?),
        };
        if !hw.available(&self.context, stats)? {
            stats.pool_exhaustions += 1;
            self.hardware = Some(hw);
            return Ok(false);
        }
        let result = hw.draw(self, frame, storage, viewport, stats);
        self.hardware = Some(hw);
        result?;
        Ok(true)
    }
}
