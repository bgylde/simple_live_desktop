//! 只验证硬件解码到离屏后缓冲。此测试不调用 Present，不能证明显示器呈现。
use super::*;
use player_ffmpeg::{HardwareFrame, decode_hardware, live_hardware_frames};
use std::{path::Path, sync::atomic::AtomicBool};

mod resize;

const POINTS: usize = 32 * 18;
type Pixels = [[u8; 3]; POINTS];

fn view(frame: &HardwareFrame) -> HardwareView<'_> {
    HardwareView {
        texture: frame.texture(),
        slice: frame.slice(),
        size: frame.size(),
        crop_origin: frame.crop_origin(),
        matrix: frame.matrix(),
        full_range: frame.full_range(),
        sar: frame.sar(),
    }
}

// 同一设备的在途事件和帧租约均不超过 3 个。保留整批租约直到 GPU 完成。
fn process(renderer: &mut Renderer, batch: &mut Vec<HardwareFrame>) -> Result<()> {
    let reads = renderer.gpu_stats().readbacks;
    let gpu = renderer.gpu.as_mut().context("没有 D3D11 设备")?;
    assert_eq!(gpu.size, [320, 180]);
    for frame in batch.iter() {
        assert_eq!(frame.codec_name(), "h264");
        assert_eq!(frame.pixel_format(), "d3d11");
        assert_eq!(frame.surface_format(), "nv12");
        assert_eq!(frame.size(), [1920, 1080]);
        let input = view(frame);
        // 生产入口内部的 validate 也验证纹理归属，设备不一致即失败。
        assert!(gpu.draw_hardware(gpu.size, AREA, &input, &mut renderer.stats)?);
    }
    renderer.wait_idle()?;
    assert_eq!(renderer.gpu_stats().readbacks, reads);
    batch.clear();
    Ok(())
}

fn capture(renderer: &mut Renderer) -> Result<Pixels> {
    let samples = std::array::from_fn(|index| {
        let i = index as u32;
        [i % 32 * 10 + 5, i / 32 * 10 + 5]
    });
    read_target(renderer, samples)
}

fn verify(captures: &[Pixels]) {
    assert_eq!(captures.len(), 3);
    for (n, pixels) in captures.iter().enumerate() {
        let lit = pixels
            .iter()
            .filter(|rgb| rgb.iter().any(|&c| c > 32))
            .count();
        // live_fixture.py 在每秒前 50ms 的左上角绘制 180×180 白块。
        // 1920×1080 缩至 320×180 后，九个点均在 30×30 标记内部。
        let white = pixels
            .iter()
            .enumerate()
            .filter(|(i, rgb)| i % 32 < 3 && i / 32 < 3 && rgb.iter().all(|&c| c >= 220))
            .count();
        eprintln!(
            "offscreen sample={} lit={lit}/{POINTS} marker_white={white}/9",
            n + 1
        );
        assert!(lit > POINTS / 2);
        assert!(if n == 1 { white <= 2 } else { white >= 8 });
    }
    for pair in captures.windows(2) {
        // 排除闪烁标记，另检验 testsrc2 的运动内容。忽略轻微量化差异。
        let changed = pair[0]
            .iter()
            .zip(&pair[1])
            .enumerate()
            .filter(|(i, (a, b))| {
                (i % 32 >= 3 || i / 32 >= 3)
                    && a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 24)
            })
            .count();
        eprintln!("offscreen changed_outside_marker={changed}/{}", POINTS - 9);
        assert!(changed >= 5);
    }
}

#[test]
#[ignore = "需要 DevKit av.flv、D3D11VA H.264 和 VideoProcessor，仅测试离屏，显式读回三次"]
fn fixture_d3d11va_offscreen() -> Result<()> {
    let _guard = GPU_TEST.lock().unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/fixtures/av.flv");
    let window = HiddenWindow::new()?;
    let mut renderer = window.renderer()?;
    let device = renderer.decoder_device()?;
    assert_eq!(live_hardware_frames(), 0);
    let mut batch = Vec::with_capacity(3);
    let mut captures = Vec::with_capacity(3);
    let mut count = 0;
    let mut failure = None;
    let mut leases = None;
    let mut pts = Vec::with_capacity(3);
    let decoded = decode_hardware(&path, &device, &AtomicBool::new(false), |frame| {
        count += 1;
        leases.get_or_insert_with(|| frame.leases().clone());
        assert_eq!(frame.leases_at_delivery(), batch.len() + 1);
        if matches!(count, 1 | 31 | 61) {
            pts.push(frame.pts_us().expect("DevKit 帧缺少 PTS"));
        }
        batch.push(frame);
        if count == 61 {
            // 最后一批在解码器关闭后继续使用，验证池中切片的租约。
            return false;
        }
        if count == 1 || batch.len() == 3 {
            let result = process(&mut renderer, &mut batch).and_then(|()| {
                if matches!(count, 1 | 31) {
                    captures.push(capture(&mut renderer)?);
                }
                Ok(())
            });
            if let Err(error) = result {
                failure = Some(error);
                return false;
            }
        }
        true
    })?;
    if let Some(error) = failure {
        return Err(error);
    }
    assert!(decoded.cancelled);
    assert_eq!(
        (decoded.frames, decoded.non_monotonic, decoded.missing_pts),
        (61, 0, 0)
    );
    assert_eq!(pts, [33_000, 533_000, 1_033_000]);
    let leases = leases.context("没有交付硬解帧")?;
    assert_eq!(leases.current(), 3);
    process(&mut renderer, &mut batch)?;
    captures.push(capture(&mut renderer)?);
    assert_eq!(leases.current(), 0);
    assert_eq!(live_hardware_frames(), 0);
    let stats = renderer.gpu_stats();
    let capture_reads = captures.len() as u64;
    let video_reads = stats
        .readbacks
        .checked_sub(capture_reads)
        .context("测试读回计数缺失")?;
    eprintln!(
        "offscreen pts_us={pts:?} decoded={} video_processes={} gpu_copies={} shared_frames={} uploads={} capture_readbacks={capture_reads} video_readbacks={video_reads} peak_in_flight={} submitted={} present_max_us={:?}",
        decoded.frames,
        stats.video_processes,
        stats.gpu_copies,
        stats.shared_frames,
        renderer.uploads(),
        stats.peak_in_flight,
        renderer.submitted,
        stats.all_present_max_us
    );
    assert_eq!(stats.video_processes, decoded.frames);
    assert_eq!(
        (stats.gpu_copies, stats.shared_frames, renderer.uploads()),
        (0, 0, 0)
    );
    assert_eq!(video_reads, 0);
    assert_eq!(stats.pool_exhaustions, 0);
    assert!((1..=3).contains(&stats.peak_in_flight));
    assert_eq!(renderer.submitted, 0);
    assert_eq!(stats.all_present_max_us, None);
    assert_eq!(
        (stats.present_occluded, stats.present_still_drawing),
        (0, 0)
    );
    verify(&captures);

    retire(&mut renderer)?;
    drop(renderer);
    drop(window);
    let refs = release_device(device)?;
    eprintln!(
        "offscreen hardware_leases={} device_release={refs}",
        leases.current()
    );
    assert_eq!(refs, 0);
    Ok(())
}

fn retire(renderer: &mut Renderer) -> Result<()> {
    let limit = Instant::now() + Duration::from_secs(2);
    while !renderer.retire_video()? {
        anyhow::ensure!(Instant::now() < limit, "GPU 租约回收超时");
        std::thread::sleep(Duration::from_millis(1));
    }
    let hw = renderer.gpu.as_ref().unwrap().hardware.as_ref().unwrap();
    assert!(hw.pending == 0 && hw.processor.is_none() && hw.retiring.is_none());
    Ok(())
}

fn release_device(device: ID3D11Device) -> Result<u32> {
    // SAFETY: 测试独占设备的最后一个引用，解码器、帧、处理器及交换链都已释放。
    // into_raw 只转移一次所有权，用 Release 代替 Drop，之后绝不再访问该设备。
    let refs = unsafe {
        let context = device.GetImmediateContext()?;
        context.ClearState();
        context.Flush();
        drop(context);
        let release = device.vtable().base__.Release;
        release(device.into_raw())
    };
    Ok(refs)
}
