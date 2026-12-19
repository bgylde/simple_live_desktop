//! 只改变本测试隐藏交换链的后缓冲尺寸。不显示窗口、不调用 Present。
use super::*;
use player_core::Plane;

fn first(device: &ID3D11Device, name: &str, size: [u32; 2]) -> Result<HardwareFrame> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/fixtures")
        .join(name);
    let mut saved = None;
    let report = decode_hardware(&path, device, &AtomicBool::new(false), |frame| {
        saved = Some(frame);
        false
    })?;
    assert!(report.cancelled && report.frames == 1);
    let frame = saved.context("未收到 D3D11VA 帧")?;
    assert_eq!(frame.size(), size);
    assert_eq!(frame.surface_format(), "nv12");
    Ok(frame)
}

fn shader_objects(gpu: &Gpu) -> (bool, bool) {
    let mut vertex = None;
    // SAFETY: 测试独占设备，输出引用由当前栈帧持有并释放，不请求类实例。
    unsafe { gpu.context.VSGetShader(&mut vertex, None, None) };
    (vertex.is_some(), gpu.target.is_some())
}

fn draw(
    renderer: &mut Renderer,
    frame: &HardwareFrame,
    size: [u32; 2],
    area: [u32; 4],
    expected: [u32; 4],
) -> Result<()> {
    let before = renderer.gpu_stats();
    let gpu = renderer.gpu.as_mut().unwrap();
    assert!(gpu.draw_hardware(size, area, &view(frame), &mut renderer.stats)?);
    assert_eq!(gpu.size, size);
    let objects = shader_objects(gpu);
    renderer.wait_idle()?;
    let after = renderer.gpu_stats();
    assert_eq!(after.video_processes, before.video_processes + 1);
    assert_eq!(after.readbacks, before.readbacks);
    let [x, y, w, h] = expected;
    // 两种 DevKit 源首帧左上均为 180×180 白块。第二点映到 720p 的
    // x=150 和 1080p 的 x=225，能发现换源后误用旧纹理或旧裁剪范围。
    let [white, split, corner] = read_target(
        renderer,
        [
            [x + w / 20, y + h / 20],
            [x + w * 15 / 128, y + h / 20],
            [4, 4],
        ],
    )?;
    let is_white = |rgb: [u8; 3]| rgb.into_iter().all(|c| c >= 220);
    eprintln!(
        "offscreen_resize source={:?} size={size:?} dst={expected:?} marker={white:?} split={split:?} corner={corner:?} vs_rtv={objects:?}",
        frame.size()
    );
    assert!(is_white(white));
    assert_eq!(is_white(split), frame.size()[0] == 1280);
    if x > 4 || y > 4 {
        assert_eq!(corner, [0; 3]);
    } else {
        assert!(is_white(corner));
    }
    assert_eq!(objects, (false, false));
    Ok(())
}

fn shader_fallback(renderer: &mut Renderer) -> Result<()> {
    let gpu = renderer.gpu.as_mut().unwrap();
    let frame = Yuv420 {
        width: 2,
        height: 2,
        matrix: ColorMatrix::Bt709,
        full_range: false,
        sar: [1, 1],
        planes: [
            Plane::new(&[235; 4], 2, 2, 2).unwrap(),
            Plane::new(&[128], 1, 1, 1).unwrap(),
            Plane::new(&[128], 1, 1, 1).unwrap(),
        ],
    };
    assert!(gpu.draw(
        [320, 180],
        AREA,
        Input::Video(Some(&frame)),
        &mut renderer.uploads
    )?);
    assert_eq!(shader_objects(gpu), (true, true));
    let [bar, center] = read_target(renderer, [[8, 90], [160, 90]])?;
    assert_eq!(bar, [0; 3]);
    assert!(center.iter().all(|c| *c >= 253));
    let gpu = renderer.gpu.as_mut().unwrap();
    assert!(gpu.draw(
        [640, 360],
        [0, 0, 640, 360],
        Input::Pattern(Duration::ZERO),
        &mut renderer.uploads
    )?);
    let [sky] = read_target(renderer, [[320, 30]])?;
    assert!(sky.into_iter().any(|c| c > 32));
    Ok(())
}

#[test]
#[ignore = "DevKit av.flv、p05-720p30.flv、D3D11VA 和调试层；离屏验证读回"]
fn resize_sources_and_rebuild_offscreen() -> Result<()> {
    let _guard = GPU_TEST.lock().unwrap();
    let window = HiddenWindow::new()?;
    let mut renderer = window.create_renderer(true)?;
    let old = renderer.decoder_device()?;
    let debug: ID3D11InfoQueue = old.cast()?;
    assert_eq!(live_hardware_frames(), 0);
    let hd = first(&old, "av.flv", [1920, 1080])?;
    let small = first(&old, "p05-720p30.flv", [1280, 720])?;
    assert_eq!(live_hardware_frames(), 2);
    draw(&mut renderer, &hd, [320, 180], AREA, AREA)?;
    // 保持后缓冲，仅缩小显示区。旧白块所在的左上角必须清为黑色。
    let inset = [80, 40, 160, 90];
    draw(&mut renderer, &hd, [320, 180], inset, inset)?;
    draw(&mut renderer, &small, [320, 180], AREA, AREA)?;
    let wide = [0, 0, 1536, 864];
    draw(&mut renderer, &small, [1536, 864], wide, wide)?;
    draw(&mut renderer, &hd, [1536, 864], wide, wide)?;
    draw(
        &mut renderer,
        &hd,
        [320, 240],
        [0, 0, 320, 240],
        [0, 30, 320, 180],
    )?;
    check_messages(&debug)?;
    drop(small);
    drop(debug);
    let before = renderer.gpu_stats();
    // 正常设备上主动调用一次恢复路径，保留旧解码帧验证设备隔离。
    renderer.recover()?;
    let gpu = renderer.gpu.as_mut().unwrap();
    assert!(
        gpu.draw_hardware([320, 180], AREA, &view(&hd), &mut renderer.stats)
            .is_err()
    );
    assert!(gpu.hardware.is_none());
    assert_eq!(before, renderer.gpu_stats());
    drop(hd);
    assert_eq!(live_hardware_frames(), 0);
    let old_refs = release_device(old)?;
    assert_eq!(old_refs, 0);

    let new = renderer.decoder_device()?;
    let debug: ID3D11InfoQueue = new.cast()?;
    let fresh = first(&new, "p05-720p30.flv", [1280, 720])?;
    draw(
        &mut renderer,
        &fresh,
        [480, 180],
        [0, 0, 480, 180],
        [80, 0, 320, 180],
    )?;
    retire(&mut renderer)?;
    drop(fresh);
    assert_eq!(live_hardware_frames(), 0);
    assert_eq!(renderer.uploads(), 0);
    let stats = renderer.gpu_stats();
    assert_eq!((stats.video_processes, stats.readbacks), (7, 7));
    assert_eq!(
        (
            stats.gpu_copies,
            stats.shared_frames,
            stats.pool_exhaustions
        ),
        (0, 0, 0)
    );
    shader_fallback(&mut renderer)?;
    renderer.wait_idle()?;
    check_messages(&debug)?;
    let reads = renderer.gpu_stats().readbacks;
    assert_eq!((reads, renderer.uploads()), (9, 1));
    assert_eq!(
        (renderer.submitted, renderer.gpu_stats().all_present_max_us),
        (0, None)
    );
    drop(debug);
    drop(renderer);
    drop(window);
    let new_refs = release_device(new)?;
    assert_eq!(new_refs, 0);
    eprintln!(
        "offscreen_resize video_processes={} validation_reads={reads} shader_uploads=1 leases={} device_refs={old_refs}/{new_refs}",
        stats.video_processes,
        live_hardware_frames()
    );
    Ok(())
}
