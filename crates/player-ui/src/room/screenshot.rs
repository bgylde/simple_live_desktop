//! 仅显式 F10 / F3 / Shift+F10 创建捕获设备。WGC 限本进程的指定 HWND，
//! 从该窗口裁出视频区域。工作线程独占 WinRT、GPU 映射及 PNG 写入。
use super::{Layout, Room, native};
use anyhow::{Result, anyhow, bail, ensure};
use futures_channel::oneshot;
use gpui::{Context, Div, Task, Window, div, prelude::*, px};
use simple_live_fluent::{glyph, tip_body};
use std::{
    cell::{Cell, RefCell},
    fs::{self, File},
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::{
    Graphics::{
        Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem},
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::*,
            Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Dxgi::{Common::*, IDXGIDevice},
            Gdi::ClientToScreen,
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
            RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize,
        },
        UI::WindowsAndMessaging::{GetClientRect, GetWindowRect, GetWindowThreadProcessId},
    },
    core::{Interface, factory},
};

#[derive(Default, Clone)]
pub(super) struct Capture {
    pending: Rc<RefCell<Option<JoinHandle<()>>>>,
    counts: Arc<[AtomicU64; 2]>,
}

impl Capture {
    pub fn reads(&self) -> [u64; 2] {
        self.counts.each_ref().map(|c| c.load(Relaxed))
    }
    pub fn ready(&self) -> bool {
        self.pending
            .borrow()
            .as_ref()
            .is_none_or(JoinHandle::is_finished)
    }

    // 事件循环退出后，或已确认后台线程结束时，回收截图线程。
    pub fn finish(&self) -> Result<()> {
        if let Some(job) = self.pending.borrow_mut().take() {
            job.join().map_err(|_| anyhow!("截图线程异常退出"))?;
        }
        Ok(())
    }
}

/// 截图期间若重新布局或换代，不沿用上次呈现的裁剪区，以免包含右侧互动栏。
pub(super) struct Request {
    pub overlay: bool,
    layout: Layout,
    generation: u64,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Request {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Request {
    pub fn cancel(&self) {
        self.cancelled.store(true, Relaxed);
    }

    pub fn validate(&self, layout: Layout, generation: u64, valid: bool) {
        if !valid || self.layout != layout || self.generation != generation {
            self.cancel();
        }
    }
}

const TIP_DURATION: Duration = Duration::from_secs(2);

pub(super) struct Tip {
    since: Instant,
    generation: u64,
    saved: bool,
    traced: Cell<bool>,
    _expiry: Task<()>,
}

impl Room {
    fn show_screenshot_tip(&mut self, saved: bool, cx: &mut Context<Self>) {
        let since = Instant::now();
        let expiry = cx.spawn(async move |view, cx| {
            while let Some(left) = TIP_DURATION.checked_sub(since.elapsed()) {
                cx.background_executor()
                    .timer(left.max(Duration::from_millis(1)))
                    .await;
            }
            let _ = view.update(cx, |room, cx| {
                if room
                    .capture_tip
                    .as_ref()
                    .is_some_and(|tip| tip.since == since)
                {
                    room.capture_tip = None;
                    if room.is_pattern {
                        println!(
                            "screenshot_tip=expired elapsed_ms={}",
                            since.elapsed().as_millis()
                        );
                    }
                    cx.notify();
                }
            });
        });
        self.capture_tip = Some(Tip {
            since,
            generation: self.session.generation(),
            saved,
            traced: Cell::new(false),
            _expiry: expiry,
        });
        cx.notify();
    }

    pub(super) fn screenshot_tip(&self) -> Option<Div> {
        let tip = self.capture_tip.as_ref()?;
        if self.capture_mode.is_some()
            || self.closing
            || tip.generation != self.session.generation()
            || tip.since.elapsed() >= TIP_DURATION
        {
            return None;
        }
        if self.is_pattern && !tip.traced.replace(true) {
            println!("screenshot_tip=shown saved={}", u8::from(tip.saved));
        }
        let p = self.palette;
        // 仅展示固定文案，无文件路径、错误详情或鼠标命中层。
        Some(
            div()
                .absolute()
                .top(px(18.))
                .w_full()
                .flex()
                .justify_center()
                .child(
                    tip_body()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(14.))
                        .when(p.high_contrast, |v| {
                            v.bg(p.background)
                                .text_color(p.text)
                                .border_1()
                                .border_color(p.text)
                        })
                        .child(glyph(if tip.saved { "\u{e73e}" } else { "\u{e7ba}" }, 16.))
                        .child(if tip.saved {
                            "截图已保存"
                        } else {
                            "截图失败"
                        }),
                ),
        )
    }

    fn complete_capture(&mut self, saved: bool, cx: &mut Context<Self>) {
        let Some(request) = self.capture_mode.take() else {
            return;
        };
        if self.closing || request.generation != self.session.generation() {
            cx.notify();
            return;
        }
        self.show_screenshot_tip(saved, cx);
    }

    pub(super) fn can_capture(&self) -> bool {
        self.last_layout.is_some() && (self.live.is_none() || self.local.is_some())
    }

    pub(super) fn capture(
        &mut self,
        window: &Window,
        overlay: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if let Err(error) = self.start_capture(window, overlay, cx) {
            if !self.closing && self.capture_mode.is_none() {
                self.show_screenshot_tip(false, cx);
            }
            return Err(error);
        }
        Ok(())
    }

    fn start_capture(
        &mut self,
        window: &Window,
        overlay: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(
            !self.closing && self.capture_mode.is_none() && self.screenshots.ready(),
            "正在截图"
        );
        self.screenshots.finish()?;
        ensure!(
            self.can_capture() && window.is_visible(),
            "等待有效视频帧后截图"
        );
        let layout = self.layout(window);
        ensure!(self.last_layout == Some(layout), "布局变化中，请稍后截图");
        let hwnd = native::handle(window)
            .map_err(|_| anyhow!("截图窗口不可用"))?
            .0 as usize;
        let overlay = overlay && self.enabled;
        let counts = self.screenshots.counts.clone();
        let area = layout.area();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.capture_tip = None;
        self.capture_mode = Some(Request {
            overlay,
            layout,
            generation: self.session.generation(),
            cancelled: cancelled.clone(),
        });
        self.menu = false;
        cx.notify();
        // 先提交隐藏控件的一帧。后台完成之前不恢复控件，暂停中也能截图。
        let view = cx.weak_entity();
        window.on_next_frame(move |_, app| {
            let _ = view.update(app, |room, cx| {
                if room.closing || cancelled.load(Relaxed) {
                    room.complete_capture(false, cx);
                    return;
                }
                let (done, completion) = oneshot::channel();
                let result = thread::Builder::new()
                    .name("screenshot".into())
                    .spawn(move || {
                        let saved = save(
                            hwnd,
                            area,
                            overlay,
                            &counts[usize::from(overlay)],
                            &cancelled,
                        )
                        .is_ok();
                        if saved {
                            println!("screenshot=saved overlay={overlay}");
                        } else {
                            eprintln!("screenshot=failed overlay={overlay}");
                        }
                        let _ = done.send(saved);
                    });
                match result {
                    Ok(job) => *room.screenshots.pending.borrow_mut() = Some(job),
                    Err(_) => {
                        room.complete_capture(false, cx);
                        eprintln!("创建截图线程失败");
                        return;
                    }
                }
                cx.spawn(async move |view, cx| {
                    let saved = completion.await.unwrap_or(false);
                    let _ = view.update(cx, |room, cx| room.complete_capture(saved, cx));
                })
                .detach();
            });
        });
        Ok(())
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: 仅成功初始化的调用才创建本守卫，所有 WinRT 对象先在同一线程释放。
        unsafe { RoUninitialize() };
    }
}

fn save(
    raw: usize,
    area: [u32; 4],
    overlay: bool,
    reads: &AtomicU64,
    cancelled: &AtomicBool,
) -> Result<()> {
    let [_, _, width, height] = area;
    ensure!(!cancelled.load(Relaxed), "截图已取消");
    ensure!(
        width > 0 && height > 0 && u64::from(width) * u64::from(height) <= 36_000_000,
        "截图尺寸异常"
    );
    let hwnd = HWND(raw as *mut _);
    // SAFETY: 由单独的新线程初始化 MTA。句柄由 GPUI 借出，调用系统 API 前验证 PID。
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let _apt = Apartment;
    let rgb = grab(hwnd, area, reads)?;
    ensure!(!cancelled.load(Relaxed), "截图期间窗口或播放状态已改变");
    let kind = if overlay { "danmaku" } else { "video" };
    let millis = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let dir = PathBuf::from("screenshots");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!(
        "{}-{millis}-{kind}.png",
        simple_live_fluent::APP_NAME
    ));
    let file = File::create_new(&path)?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut png = encoder.write_header()?;
    png.write_image_data(&rgb)?;
    png.finish()?;
    Ok(())
}

fn grab(hwnd: HWND, region: [u32; 4], reads: &AtomicU64) -> Result<Vec<u8>> {
    let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    let mut pid = 0;
    let mut device = None;
    let mut context = None;
    // SAFETY: 限定本次进程窗口，仅使用已初始化的 COM 输出变量。D3D11 设备和
    // 上下文均在本线程创建并持有，捕获帧使用同一个 DXGI 设备。
    let item: GraphicsCaptureItem = unsafe {
        ensure!(
            GetWindowThreadProcessId(hwnd, Some(&mut pid)) != 0 && pid == std::process::id(),
            "窗口已关闭"
        );
        let item = interop.CreateForWindow(hwnd)?;
        ensure!(
            GetWindowThreadProcessId(hwnd, Some(&mut pid)) != 0 && pid == std::process::id(),
            "窗口已改变"
        );
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        item
    };
    let device = device.ok_or_else(|| anyhow!("无法创建截图设备"))?;
    let context = context.ok_or_else(|| anyhow!("无法创建截图上下文"))?;
    // SAFETY: device 在帧池关闭之前一直存活，cast 取得强引用。
    let direct: IDirect3DDevice =
        unsafe { CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?.cast()? };
    let size = item.Size()?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &direct,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        1,
        size,
    )?;
    let session = pool.CreateCaptureSession(&item)?;
    let result = (|| -> Result<_> {
        session.SetIsCursorCaptureEnabled(false)?;
        session.StartCapture()?;
        let start = Instant::now();
        let frame = loop {
            if let Ok(frame) = pool.TryGetNextFrame() {
                break frame;
            }
            if start.elapsed() > Duration::from_secs(2) {
                bail!("等待截图超时")
            }
            thread::sleep(Duration::from_millis(8));
        };
        let result = (|| -> Result<_> {
            ensure!(frame.ContentSize()? == size, "截图时窗口大小发生变化");
            let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
            // SAFETY: 当前捕获帧在 read_region 完成后才归还帧池。
            let texture: ID3D11Texture2D = unsafe { access.GetInterface()? };
            let area = crop(hwnd, [size.Width, size.Height], region)?;
            read_region(&device, &context, &texture, area, reads)
        })();
        frame.Close()?;
        result
    })();
    let closed = session.Close();
    pool.Close()?;
    closed?;
    result
}

fn crop(hwnd: HWND, image: [i32; 2], area: [u32; 4]) -> Result<D3D11_BOX> {
    let mut client = RECT::default();
    let mut rect = RECT::default();
    let mut point = POINT::default();
    // SAFETY: 所有输出指针都指向栈上对应类型，API 同步执行且检查返回值。
    unsafe {
        GetClientRect(hwnd, &mut client)?;
        ClientToScreen(hwnd, &mut point).ok()?;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut rect).cast(),
            size_of::<RECT>() as u32,
        )?;
        if [rect.right - rect.left, rect.bottom - rect.top] != image {
            GetWindowRect(hwnd, &mut rect)?;
        }
    }
    let (left, top) = if [client.right, client.bottom] == image {
        (0, 0)
    } else {
        (
            u32::try_from(point.x - rect.left)?,
            u32::try_from(point.y - rect.top)?,
        )
    };
    crop_box([client.right, client.bottom], image, [left, top], area)
}

fn crop_box(
    client: [i32; 2],
    image: [i32; 2],
    origin: [u32; 2],
    area: [u32; 4],
) -> Result<D3D11_BOX> {
    let [x, y, width, height] = area;
    let [left, top] = origin;
    let w = x
        .checked_add(width)
        .ok_or_else(|| anyhow!("无效视频区域"))?;
    let h = y
        .checked_add(height)
        .ok_or_else(|| anyhow!("无效视频区域"))?;
    ensure!(
        width > 0
            && height > 0
            && w <= u32::try_from(client[0])?
            && h <= u32::try_from(client[1])?
            && w <= u32::try_from(image[0])?.saturating_sub(left)
            && h <= u32::try_from(image[1])?.saturating_sub(top),
        "窗口大小已改变"
    );
    Ok(D3D11_BOX {
        left: left + x,
        top: top + y,
        right: left + w,
        bottom: top + h,
        front: 0,
        back: 1,
    })
}

fn read_region(
    device: &ID3D11Device,
    ctx: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
    area: D3D11_BOX,
    reads: &AtomicU64,
) -> Result<Vec<u8>> {
    let width = area.right - area.left;
    let height = area.bottom - area.top;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    let mut stage = None;
    let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
    // SAFETY: 同设备同 BGRA 格式，先验证源矩形在纹理内。只在 Map 成功至 Unmap
    // 之间逐行借用宽度×4 字节，RowPitch 可包含填充。引用和映射不离开该线程。
    unsafe {
        texture.GetDesc(&mut desc);
        ensure!(
            desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM
                && desc.Width >= area.right
                && desc.Height >= area.bottom,
            "不支持当前截图表面"
        );
        desc.Width = width;
        desc.Height = height;
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.MiscFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        device.CreateTexture2D(&desc, None, Some(&mut stage))?;
        let stage = stage.ok_or_else(|| anyhow!("截图纹理不可用"))?;
        ctx.CopySubresourceRegion(&stage, 0, 0, 0, 0, texture, 0, Some(&area));
        ctx.Map(&stage, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        reads.fetch_add(1, Relaxed);
        let valid = !mapped.pData.is_null() && mapped.RowPitch >= width * 4;
        if valid {
            for row in 0..height as usize {
                let p = mapped
                    .pData
                    .cast::<u8>()
                    .add(row * mapped.RowPitch as usize);
                for bgra in std::slice::from_raw_parts(p, width as usize * 4)
                    .as_chunks::<4>()
                    .0
                {
                    rgb.extend_from_slice(&[bgra[2], bgra[1], bgra[0]]);
                }
            }
        }
        ctx.Unmap(&stage, 0);
        ensure!(valid, "无效的截图映射");
    }
    Ok(rgb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_crop_handles_titlebar_frame_and_sidebar() -> Result<()> {
        let area = [0, 56, 1299, 945];
        let client = [1803, 1085];
        let b = crop_box(client, client, [0, 0], area)?;
        assert_eq!((b.left, b.top, b.right, b.bottom), (0, 56, 1299, 1001));
        let b = crop_box(client, [1827, 1123], [12, 20], area)?;
        assert_eq!((b.left, b.top, b.right, b.bottom), (12, 76, 1311, 1021));
        assert!(crop_box(client, [1803, 998], [0, 0], area).is_err());
        assert!(crop_box(client, client, [0, 0], [0, u32::MAX, 12, 10]).is_err());
        Ok(())
    }

    #[test]
    fn leaving_the_room_retires_capture_before_hwnd_reuse() {
        let cancelled = Arc::default();
        let request = Request {
            overlay: false,
            layout: Layout::new(1030., 620., 1.75, 280., true),
            generation: 1,
            cancelled: Arc::clone(&cancelled),
        };
        drop(request);
        assert!(cancelled.load(Relaxed));
    }

    #[test]
    fn reject_resized_or_retired_capture_even_if_layout_returns() {
        let layout = Layout::new(1280., 720., 1.75, 280., true);
        let request = || Request {
            overlay: true,
            layout,
            generation: 3,
            cancelled: Arc::default(),
        };
        let resized = request();
        resized.validate(layout, 3, true);
        assert!(!resized.cancelled.load(Relaxed));
        resized.validate(Layout::new(1280., 720., 1.75, 344., true), 3, true);
        resized.validate(layout, 3, true);
        assert!(resized.cancelled.load(Relaxed));
        let switched = request();
        switched.validate(layout, 4, true);
        assert!(switched.cancelled.load(Relaxed));
    }
}
