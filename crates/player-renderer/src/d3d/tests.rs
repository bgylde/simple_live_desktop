use super::*;
use player_core::{ColorMatrix, Plane};
use raw_window_handle::{Win32WindowHandle, WindowHandle};
use std::num::NonZeroIsize;
use windows::{Win32::UI::WindowsAndMessaging::*, core::w};

// 避免同一进程并发重建设备与回读，降低驱动资源争用并保证输出可复查。
pub(super) static GPU_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn present_status_counters_separate_occlusion_busy_and_device_loss() -> Result<()> {
    use windows::Win32::Foundation::S_OK;

    // 驱动不一定对隐藏的 flip 窗口返回 OCCLUDED，直接验证原始 HRESULT 分支。
    let mut stats = GpuStats::default();
    let us = Duration::from_micros;
    assert!(stats.record_present(false, us(2), S_OK)?);
    assert!(!stats.record_present(false, us(9), DXGI_STATUS_OCCLUDED)?);
    assert_eq!(
        (stats.present_occluded, stats.present_still_drawing),
        (1, 0)
    );
    assert!(!stats.record_present(false, us(11), DXGI_ERROR_WAS_STILL_DRAWING)?);
    assert_eq!(
        (stats.present_occluded, stats.present_still_drawing),
        (1, 1)
    );
    assert_eq!(stats.present_rejected, 0);
    assert_eq!(stats.present_max_us, None);
    assert_eq!(stats.all_present_max_us, Some(11));

    assert!(!stats.record_present(true, us(5), DXGI_ERROR_WAS_STILL_DRAWING)?);
    assert_eq!(
        (stats.present_occluded, stats.present_still_drawing),
        (1, 2)
    );
    assert!(!stats.record_present(true, us(4), DXGI_STATUS_OCCLUDED)?);
    assert!(stats.record_present(true, us(1), S_OK)?);
    assert!(
        stats
            .record_present(true, us(15), DXGI_ERROR_DEVICE_REMOVED)
            .is_err()
    );
    assert_eq!(
        (stats.present_occluded, stats.present_still_drawing),
        (2, 2)
    );
    assert_eq!(stats.present_rejected, 2);
    assert_eq!(stats.present_max_us, Some(5));
    assert_eq!(stats.all_present_max_us, Some(15));
    Ok(())
}

#[test]
fn drawing_or_skipping_without_present_does_not_count_a_rejection() -> Result<()> {
    let mut stats = GpuStats::default();
    assert!(!stats.record_draw(false, Duration::from_micros(22), Ok(false))?);
    assert_eq!(stats.draw_max_us, None);
    assert!(stats.record_draw(true, Duration::from_micros(3), Ok(true))?);
    assert_eq!(stats.draw_max_us, Some(3));
    assert_eq!(stats.all_draw_max_us, Some(22));
    assert_eq!(stats.present_max_us, None);
    assert_eq!(stats.all_present_max_us, None);
    assert_eq!(stats.present_rejected, 0);
    assert_eq!(
        (stats.present_occluded, stats.present_still_drawing),
        (0, 0)
    );
    Ok(())
}

fn check_shader_submits(renderer: &Renderer, attempts: u64) {
    let stats = renderer.gpu_stats();
    assert_eq!(
        renderer.submitted + stats.present_occluded + stats.present_still_drawing,
        attempts
    );
    assert!(stats.all_draw_max_us.is_some());
    assert_eq!(stats.all_present_max_us.is_some(), attempts > 0);
    assert_eq!(stats.present_rejected, 0);
    assert_eq!(stats.draw_max_us, None);
    assert_eq!(stats.present_max_us, None);
}

#[test]
fn compile_pattern() -> Result<()> {
    compile(PATTERN, s!("vertex"), s!("vs_5_0"))?;
    compile(PATTERN, s!("pixel"), s!("ps_5_0"))?;
    Ok(())
}

pub(super) struct HiddenWindow(pub(super) HWND);
impl Drop for HiddenWindow {
    fn drop(&mut self) {
        // SAFETY: 只在创建线程销毁测试独占的隐藏窗口，此时 Renderer 均已释放。
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

impl HiddenWindow {
    pub(super) fn new() -> Result<Self> {
        // SAFETY: 使用系统 STATIC 窗口类，无自定义过程、外部指针或可见窗口。
        Ok(Self(unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                320,
                180,
                None,
                None,
                None,
                None,
            )?
        }))
    }

    pub(super) fn renderer(&self) -> Result<Renderer> {
        self.create_renderer(false)
    }

    pub(super) fn create_renderer(&self, debug: bool) -> Result<Renderer> {
        let raw =
            Win32WindowHandle::new(NonZeroIsize::new(self.0.0 as isize).context("null HWND")?);
        // SAFETY: 渲染器创建期间本窗口存活，WindowHandle 不逃逸。
        let handle = unsafe { WindowHandle::borrow_raw(raw.into()) };
        if debug {
            Renderer::new_debug(&handle)
        } else {
            Renderer::new(&handle)
        }
    }
}

// 同一 HWND 只能关联一条 flip 交换链。反复创建可检测后缓冲未解绑、
// 交换链未释放等生命周期错误，不能代替 GPU 存活对象检查。
#[test]
#[ignore = "需要 Windows 桌面和 D3D11 硬件"]
fn reuse_hwnd_after_drop() -> Result<()> {
    let _guard = GPU_TEST.lock().unwrap();
    let window = HiddenWindow::new()?;
    for _ in 0..10 {
        let mut renderer = window.renderer()?;
        assert!(!renderer.occluded());
        assert!(renderer.probe_visibility()?);
        assert_eq!(renderer.gpu_stats().visibility_probes, 0);
        // 第一次检查拿到的信号在下一次有效提交前应一直可用。
        assert!(renderer.frame_ready());
        assert!(renderer.frame_ready());
        assert!(!renderer.present([0; 4], Duration::ZERO)?);
        check_shader_submits(&renderer, 0);
        assert!(renderer.frame_ready());
        assert!(renderer.present([0, 0, 320, 180], Duration::ZERO)?);
        let (last, _) = renderer.present_counts();
        assert!(last.is_some_and(|n| n >= 1));
        for (w, h) in [(640, 360), (320, 180)] {
            // SAFETY: 只改变当前测试拥有的同线程隐藏窗口大小。
            unsafe {
                SetWindowPos(
                    window.0,
                    None,
                    0,
                    0,
                    w,
                    h,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                )?;
            }
            let size = [w as u32, h as u32];
            renderer.present([0, 0, size[0], size[1]], Duration::from_secs(1))?;
            assert_eq!(renderer.gpu.as_ref().unwrap().size, size);
        }
        check_shader_submits(&renderer, 3);
        assert!(!renderer.rebuilt);
    }
    Ok(())
}

// 只在显式硬件测试中回读 Present 前的后缓冲。先用缓存的纹理重绘一次，
// 避免读取 FLIP_DISCARD 已交给窗口合成器的上一帧。
fn read_colors<const N: usize>(
    renderer: &mut Renderer,
    points: [[u32; 2]; N],
) -> Result<[[u8; 3]; N]> {
    let gpu = renderer.gpu.as_mut().unwrap();
    let [w, h] = gpu.size;
    assert!(gpu.draw(
        [w, h],
        [0, 0, w, h],
        Input::Video(None),
        &mut renderer.uploads
    )?);
    read_target(renderer, points)
}

pub(super) fn read_target<const N: usize>(
    renderer: &mut Renderer,
    points: [[u32; 2]; N],
) -> Result<[[u8; 3]; N]> {
    let gpu = renderer.gpu.as_mut().unwrap();
    let [w, h] = gpu.size;
    assert!(points.iter().all(|[x, y]| *x < w && *y < h));
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        ..Default::default()
    };
    let mut staging = None;
    let mut map = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: 相同尺寸和格式。Map 在复制完成后才返回，读取位置已经过边界检查，
    // 使用驱动给出的行距，Unmap 后仅返回像素值。
    unsafe {
        gpu.context.OMSetRenderTargets(None, None);
        let back: ID3D11Texture2D = gpu.swap.GetBuffer(0)?;
        gpu.device
            .CreateTexture2D(&desc, None, Some(&mut staging))?;
        let staging = staging.context("staging texture missing")?;
        gpu.context.CopyResource(&staging, &back);
        gpu.context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let pixels = points.map(|[x, y]| {
            let offset = y as usize * map.RowPitch as usize + x as usize * 4;
            let bgra = map.pData.cast::<u8>().add(offset);
            [*bgra.add(2), *bgra.add(1), *bgra]
        });
        gpu.context.Unmap(&staging, 0);
        renderer.stats.readbacks += 1;
        Ok(pixels)
    }
}

pub(super) type Colors = [[u8; 3]; 6];
pub(super) fn color_vectors() -> (Colors, [(ColorMatrix, bool, Colors); 4]) {
    use ColorMatrix::*;
    // 预先量化的 8 位黑、白、红、绿、蓝、肤色。允许 YUV 量化和 RGB 舍入误差。
    let expected = [
        [0, 0, 0],
        [255, 255, 255],
        [255, 0, 0],
        [0, 255, 0],
        [0, 0, 255],
        [210, 155, 117],
    ];
    let vectors = [
        (
            Bt601,
            false,
            [
                [16, 128, 128],
                [235, 128, 128],
                [81, 90, 240],
                [145, 54, 34],
                [41, 240, 110],
                [160, 103, 155],
            ],
        ),
        (
            Bt601,
            true,
            [
                [0, 128, 128],
                [255, 128, 128],
                [76, 85, 255],
                [150, 44, 21],
                [29, 255, 107],
                [167, 100, 159],
            ],
        ),
        (
            Bt709,
            false,
            [
                [16, 128, 128],
                [235, 128, 128],
                [63, 102, 240],
                [173, 42, 26],
                [32, 240, 118],
                [157, 106, 154],
            ],
        ),
        (
            Bt709,
            true,
            [
                [0, 128, 128],
                [255, 128, 128],
                [54, 99, 255],
                [182, 30, 12],
                [18, 255, 116],
                [164, 103, 157],
            ],
        ),
    ];
    (expected, vectors)
}

#[test]
#[ignore = "需要 Windows 桌面和 D3D11 硬件，显式回读测试像素"]
fn yuv_colors_stride_and_redraw() -> Result<()> {
    use ColorMatrix::*;
    let _guard = GPU_TEST.lock().unwrap();
    let window = HiddenWindow::new()?;
    let mut renderer = window.renderer()?;
    let area = [0, 0, 320, 180];
    assert!(!renderer.present_yuv(area, None)?);
    check_shader_submits(&renderer, 0);
    let (expected, vectors) = color_vectors();
    for (matrix, full_range, bars) in vectors {
        let y = bars.map(|p| [p[0]; 8]).as_flattened().repeat(16);
        let u = bars.map(|p| [p[1]; 4]).as_flattened().repeat(8);
        let v = bars.map(|p| [p[2]; 4]).as_flattened().repeat(8);
        let frame = Yuv420 {
            width: 48,
            height: 16,
            matrix,
            full_range,
            sar: [1, 1],
            planes: [
                Plane::new(&y, 48, 48, 16).unwrap(),
                Plane::new(&u, 24, 24, 8).unwrap(),
                Plane::new(&v, 24, 24, 8).unwrap(),
            ],
        };
        renderer.present_yuv(area, Some(&frame))?;
        let rgb = read_colors(&mut renderer, [27, 80, 133, 187, 240, 293].map(|x| [x, 90]))?;
        eprintln!("{matrix:?} full={full_range} RGB={rgb:?}");
        for (actual, target) in rgb.into_iter().zip(expected) {
            assert!(actual.iter().zip(target).all(|(a, b)| a.abs_diff(b) <= 2));
        }
    }
    // 切换到奇数宽、非方形像素、带行填充、独立翻转 Y/U 的红蓝图。
    let frame = Yuv420 {
        width: 5,
        height: 4,
        matrix: Bt601,
        full_range: false,
        sar: [2, 1],
        planes: [
            Plane::new(
                &[
                    41, 41, 41, 41, 41, 0, 0, 41, 41, 41, 41, 41, 0, 0, 81, 81, 81, 81, 81, 0, 0,
                    81, 81, 81, 81, 81,
                ],
                -7,
                5,
                4,
            )
            .unwrap(),
            Plane::new(&[240, 240, 240, 0, 90, 90, 90], -4, 3, 2).unwrap(),
            Plane::new(&[240, 240, 240, 0, 110, 110, 110], 4, 3, 2).unwrap(),
        ],
    };
    assert!(!renderer.present_yuv([0; 4], Some(&frame))?);
    check_shader_submits(&renderer, 4);
    assert!(renderer.has_yuv());
    assert!(renderer.present_yuv(area, None)?);
    let [black, red, blue] = read_colors(&mut renderer, [[160, 24], [160, 30], [160, 150]])?;
    assert_eq!(black, [0, 0, 0]);
    assert!(red[0] >= 253 && red[1] <= 2 && red[2] <= 2);
    assert!(blue[0] <= 2 && blue[1] <= 2 && blue[2] >= 253);
    assert!(
        renderer
            .present_yuv(area, Some(&Yuv420 { width: 6, ..frame }))
            .is_err()
    );
    assert_eq!(renderer.uploads(), 5);
    check_shader_submits(&renderer, 5);
    // 直接调用提交入口也必须受遮挡保护。Some 的缓存契约不依赖可见性。
    assert!(renderer.inject_occlusion_once(Duration::from_secs(30)));
    assert!(!renderer.frame_ready());
    assert!(!renderer.present_yuv(area, Some(&frame))?);
    assert_eq!(renderer.uploads(), 6);
    assert!(renderer.has_yuv());
    assert!(!renderer.present_yuv(area, None)?);
    assert!(!renderer.present(area, Duration::ZERO)?);
    check_shader_submits(&renderer, 5);
    Ok(())
}
