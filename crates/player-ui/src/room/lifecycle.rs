//! 仅在带有 D3D11 SDK Layers 的开发机显式执行。用同一隐藏窗口重复建立
//! 解码器、受保护的即时上下文、真实 NV12 表面、呈现队列和交换链。
use super::{Playback, Presented, Renderer, Workers};
use crate::decoder::Backend;
use anyhow::{Context, Result, ensure};
use player_core::DecoderMode;
use raw_window_handle::{Win32WindowHandle, WindowHandle};
use std::{
    num::NonZeroIsize,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{Foundation::HWND, Graphics::Direct3D11::*, UI::WindowsAndMessaging::*},
    core::{Interface, w},
};

struct TestWindow(HWND);

impl Drop for TestWindow {
    fn drop(&mut self) {
        // SAFETY: 测试线程唯一持有此隐藏窗口，所有关联的交换链先于窗口释放。
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

fn messages(queue: &ID3D11InfoQueue) -> Result<Vec<(D3D11_MESSAGE_ID, String)>> {
    let mut out = Vec::new();
    // SAFETY: 队列与设备仍存活。先查完整字节数，再用指针对齐的存储接收结构体和字符串。
    // 不跨调用保留队列内部引用，访问 Description 时缓冲仍存活。
    unsafe {
        for index in 0..queue.GetNumStoredMessagesAllowedByRetrievalFilter() {
            let mut bytes = 0;
            queue.GetMessage(index, None, &mut bytes)?;
            ensure!(bytes >= size_of::<D3D11_MESSAGE>() && bytes <= 1024 * 1024);
            let mut buf = vec![0usize; bytes.div_ceil(size_of::<usize>())];
            let msg = buf.as_mut_ptr().cast::<D3D11_MESSAGE>();
            queue.GetMessage(index, Some(msg), &mut bytes)?;
            let msg = &*msg;
            let text = std::slice::from_raw_parts(msg.pDescription, msg.DescriptionByteLength);
            let text = String::from_utf8_lossy(text)
                .trim_end_matches('\0')
                .to_owned();
            ensure!(
                !matches!(
                    msg.Severity,
                    D3D11_MESSAGE_SEVERITY_ERROR | D3D11_MESSAGE_SEVERITY_CORRUPTION
                ),
                "D3D11 debug layer: {text}"
            );
            out.push((msg.ID, text));
        }
    }
    Ok(out)
}

fn check_release(device: ID3D11Device, cycle: usize) -> Result<()> {
    let debug: ID3D11Debug = device.cast()?;
    let queue: ID3D11InfoQueue = device.cast()?;
    let before = messages(&queue)?;
    if cycle == 1 {
        eprintln!("D3D11 debug messages before shutdown report: {before:?}");
    }
    // SAFETY: 所有帧、解码器、渲染器均已销毁，只保留设备和此次查询所需的调试接口。
    unsafe {
        queue.ClearStoredMessages();
        debug.ReportLiveDeviceObjects(D3D11_RLDO_DETAIL | D3D11_RLDO_IGNORE_INTERNAL)?;
    }
    let report = messages(&queue)?;
    if cycle == 1 {
        eprintln!("D3D11 live report: {report:?}");
    }
    ensure!(!report.is_empty(), "未读取到 D3D11 调试层存活报告");
    let children: Vec<_> = report
        .iter()
        .filter(|(id, _)| {
            !matches!(
                *id,
                D3D11_MESSAGE_ID_LIVE_DEVICE | D3D11_MESSAGE_ID_LIVE_DEVICE_WIN7
            )
        })
        .collect();
    ensure!(children.is_empty(), "仍有应用持有的设备子对象 {children:?}");
    drop(queue);
    drop(debug);
    // SAFETY: 消耗本次独立设备的最后一个 Rust COM 引用，仅调用一次 Release。
    // 不再访问设备。返回值只用于测试诊断，绝不用于生产路径的资源管理。
    let release = device.vtable().base__.Release;
    let remaining = unsafe {
        // SAFETY: into_raw 转移上述唯一一次 Release 的所有权。
        release(device.into_raw())
    };
    println!(
        "cycle={cycle} live_hardware_frames={} debug_records={} live_children={} device_release={remaining}",
        player_ffmpeg::live_hardware_frames(),
        report.len(),
        children.len()
    );
    ensure!(remaining == 0, "设备仍有 {remaining} 个引用");
    Ok(())
}

#[test]
#[ignore = "需要默认样本、D3D11VA 和 D3D11 SDK Layers，串行运行"]
fn hardware_open_close_30() -> Result<()> {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/fixtures/av.flv");
    // SAFETY: 在当前线程创建隐藏 STATIC 窗口，系统类无需自定义窗口过程。
    let window = TestWindow(unsafe {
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
    });
    let raw = Win32WindowHandle::new(NonZeroIsize::new(window.0.0 as isize).context("null HWND")?);
    // SAFETY: window 在整个循环中存活，句柄不离开所属线程。
    let handle = unsafe { WindowHandle::borrow_raw(raw.into()) };
    for cycle in 1..=30 {
        let mut renderer = Renderer::new_debug(&handle)?;
        let device = renderer.decoder_device()?;
        let workers = Workers::default();
        let mut playback = Playback::start(
            fixture.clone(),
            DecoderMode::Hardware,
            None,
            Backend::Hardware(Ok(device.clone())),
            workers.clone(),
        )?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut accepted = 0;
        while accepted < 5 {
            ensure!(Instant::now() < deadline, "呈现超时");
            let position = Duration::from_micros(accepted * 16_667);
            match playback.present(&mut renderer, [0, 0, 320, 180], false, false, position)? {
                Presented::Video => accepted += 1,
                Presented::Wait => thread::sleep(Duration::from_millis(1)),
                _ => anyhow::bail!("缺少测试帧"),
            }
        }
        let counts = playback.snapshot();
        ensure!(counts.presented == accepted && counts.uploads == 0 && counts.hardware >= accepted);
        drop(playback);
        workers.join()?;
        renderer.wait_idle()?;
        let stats = renderer.gpu_stats();
        ensure!(stats.video_processes + stats.gpu_copies >= accepted && stats.readbacks == 0);
        ensure!(player_ffmpeg::live_hardware_frames() == 0);
        println!("cycle={cycle} peak_leases={} {stats:?}", counts.peak_leases);
        drop(renderer);
        check_release(device, cycle)?;
    }
    Ok(())
}
