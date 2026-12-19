use super::super::tests::{Colors, GPU_TEST, HiddenWindow, color_vectors, read_target};
use super::*;
mod decoded;

const AREA: [u32; 4] = [0, 0, 320, 180];
const STORAGE: [u32; 2] = [256, 128];

// 复用一组 NV12 纹理数组。切片 0 仅灰色，其余在带边距的可见区域内填六条色带。
// 此处由 CPU 制作测试数据，仅检验 GPU 呈现路径，不作为硬解证据。
fn image(bars: Colors) -> Vec<u8> {
    let [w, h] = STORAGE.map(|s| s as usize);
    let mut image = vec![128u8; w * h * 3 / 2];
    for y in 16..112 {
        for x in 32..224 {
            let [luma, u, v] = bars[(x - 32) / 32];
            image[y * w + x] = luma;
            image[(h + y / 2) * w + x] = if x % 2 == 0 { u } else { v };
        }
    }
    image
}

fn texture(device: &ID3D11Device) -> Result<ID3D11Texture2D> {
    let [w, h] = STORAGE.map(|s| s as usize);
    let mut slices = vec![vec![128u8; w * h * 3 / 2]];
    slices.extend(color_vectors().1.map(|(_, _, bars)| image(bars)));
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w as u32,
        Height: h as u32,
        ArraySize: slices.len() as u32,
        MipLevels: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_DECODER.0 as u32,
        ..Default::default()
    };
    let data: Vec<_> = slices
        .iter()
        .map(|bytes| D3D11_SUBRESOURCE_DATA {
            pSysMem: bytes.as_ptr().cast(),
            SysMemPitch: w as u32,
            SysMemSlicePitch: bytes.len() as u32,
        })
        .collect();
    let mut texture = None;
    // SAFETY: 每个切片的两个 NV12 平面连续，数组和底层存储在调用期间存活。
    unsafe {
        device.CreateTexture2D(&desc, Some(data.as_ptr()), Some(&mut texture))?;
    }
    texture.context("NV12 test texture missing")
}

fn frame(texture: &ID3D11Texture2D) -> HardwareView<'_> {
    HardwareView {
        texture,
        slice: 1,
        size: [192, 96],
        crop_origin: [32, 16],
        sar: [2, 1],
        matrix: ColorMatrix::Bt709,
        full_range: false,
    }
}

fn check_messages(debug: &ID3D11InfoQueue) -> Result<()> {
    // SAFETY: 测试线程独占调试队列；先查询总字节数，再分配具有结构体所需对齐的缓冲。
    // 描述字符串借用同一缓冲中的数据，在缓冲销毁前读取。
    unsafe {
        for index in 0..debug.GetNumStoredMessagesAllowedByRetrievalFilter() {
            let mut len = 0;
            debug.GetMessage(index, None, &mut len)?;
            let mut buffer = vec![0usize; len.div_ceil(size_of::<usize>())];
            let ptr = buffer.as_mut_ptr().cast::<D3D11_MESSAGE>();
            debug.GetMessage(index, Some(ptr), &mut len)?;
            let msg = &*ptr;
            if msg.Severity.0 <= D3D11_MESSAGE_SEVERITY_WARNING.0 {
                let text = String::from_utf8_lossy(slice::from_raw_parts(
                    msg.pDescription,
                    msg.DescriptionByteLength,
                ));
                bail!("D3D11 debug layer {:?} {text}", msg.ID);
            }
        }
        debug.ClearStoredMessages();
    }
    Ok(())
}

#[test]
#[ignore = "需要 Windows D3D11 视频处理器和调试层，显式回读测试像素"]
fn nv12_processor_colors() -> Result<()> {
    let _guard = GPU_TEST.lock().unwrap();
    let window = HiddenWindow::new()?;
    let mut renderer = window.create_renderer(true)?;
    let device = renderer.decoder_device()?;
    let debug: ID3D11InfoQueue = device.cast()?;
    let texture = texture(&device)?;
    check_messages(&debug)?;
    let (expected, vectors) = color_vectors();
    for (index, (matrix, full_range, _)) in vectors.into_iter().enumerate() {
        let input = HardwareView {
            matrix,
            full_range,
            slice: index as u32 + 1,
            ..frame(&texture)
        };
        let gpu = renderer.gpu.as_mut().unwrap();
        assert!(gpu.draw_hardware(gpu.size, AREA, &input, &mut renderer.stats)?);
        check_messages(&debug)?;
        renderer.wait_idle()?;
        let [black, white, r, g, b, skin, border] = read_target(
            &mut renderer,
            [
                [27, 90],
                [80, 90],
                [133, 90],
                [187, 90],
                [240, 90],
                [293, 90],
                [160, 45],
            ],
        )?;
        let _ = renderer.gpu.as_mut().unwrap().present(
            &mut renderer.stats,
            &mut renderer.visibility_stats,
            true,
        )?;
        check_messages(&debug)?;
        let rgb = [black, white, r, g, b, skin];
        eprintln!("NV12 {matrix:?} full={full_range} RGB={rgb:?} border={border:?}");
        assert_eq!(border, [0, 0, 0]);
        for (actual, target) in rgb.into_iter().zip(expected) {
            assert!(
                actual.iter().zip(target).all(|(a, b)| a.abs_diff(b) <= 2),
                "actual {actual:?} expected {target:?}"
            );
        }
    }
    renderer.wait_idle()?;
    let stats = renderer.gpu_stats();
    eprintln!("NV12 synthetic {stats:?}");
    assert_eq!(stats.video_processes, 4);
    assert_eq!(
        stats.present_rejected,
        stats.present_occluded + stats.present_still_drawing
    );
    assert!(stats.present_max_us.is_some());
    assert_eq!(stats.present_max_us, stats.all_present_max_us);
    assert_eq!(stats.gpu_copies, 0);
    assert_eq!(stats.readbacks, 4);
    assert!((1..=3).contains(&stats.peak_in_flight));
    assert_eq!(renderer.uploads(), 0);
    Ok(())
}

#[test]
#[ignore = "需要支持 D3D11 视频的 Windows 硬件"]
fn nv12_recovery_and_boundaries() -> Result<()> {
    let _guard = GPU_TEST.lock().unwrap();
    let window = HiddenWindow::new()?;
    let mut renderer = window.renderer()?;
    let first = texture(&renderer.decoder_device()?)?;
    let mut input = frame(&first);
    input.slice = 5;
    assert!(renderer.present_hardware(AREA, &input).is_err());
    input.slice = 1;
    input.crop_origin = [u32::MAX, 0];
    assert!(renderer.present_hardware(AREA, &input).is_err());
    input.crop_origin = [32, 16];
    assert!(renderer.present_hardware(AREA, &input)?);
    renderer.wait_idle()?;
    assert!(renderer.inject_occlusion_once(Duration::from_secs(30)));
    assert!(renderer.occluded());
    assert!(!renderer.present_hardware(AREA, &input)?);
    let before = renderer.gpu_stats();
    assert_eq!(before.video_processes, 1);
    assert!(before.draw_max_us.is_some());
    assert!(before.all_draw_max_us >= before.draw_max_us);
    assert!(before.present_max_us.is_some());
    assert_eq!(before.all_present_max_us, before.present_max_us);
    renderer.recover()?;
    assert!(!renderer.occluded());
    assert!(renderer.probe_visibility()?);
    assert!(!renderer.inject_occlusion_once(Duration::from_secs(1)));
    assert_eq!(before, renderer.gpu_stats());
    assert!(renderer.present_hardware(AREA, &input).is_err());
    let second = texture(&renderer.decoder_device()?)?;
    assert!(renderer.present_hardware(AREA, &frame(&second))?);
    renderer.wait_idle()?;
    assert!(renderer.recover().is_err());
    let stats = renderer.gpu_stats();
    assert_eq!(stats.video_processes, 2);
    assert_eq!(
        renderer.submitted + stats.present_occluded + stats.present_still_drawing,
        2
    );
    assert_eq!(stats.gpu_copies, 0);
    assert_eq!(stats.readbacks, 0);
    Ok(())
}
