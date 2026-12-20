//! 仅供可选的 Android 仪器基准使用。由 run.py 单独编译，不被应用或工作区链接。
use std::{hint::black_box, time::Instant};

uniffi::setup_scaffolding!("overlay_fixture");

#[derive(uniffi::Record)]
pub struct ChatItem {
    text: String,
    color: i32,
    placement: String,
}

// 直接调用相同的布局代码，避免用近似算法推算跨界成本。
#[path = "../../crates/simple_live_ffi/src/overlay.rs"]
mod overlay;

#[unsafe(no_mangle)]
pub extern "C" fn baseline(count: i32, step: i32) -> i64 {
    std::panic::catch_unwind(|| {
        if ![1, 20, 64].contains(&count) || !(step == 1 || step == count) {
            return -1;
        }
        let Some(layout) = overlay::create_overlay_layout(overlay::OverlayConfig {
            width_dp: 960.,
            height_dp: 4096.,
            font_dp: 20,
            area_percent: 100,
            blocked: vec![],
            patterns: vec![],
        }) else {
            return -1;
        };
        let start = Instant::now();
        let mut sum = 0_i32;
        for first in (0..count).step_by(step as usize) {
            let items = (first..first + step)
                .map(|index| ChatItem {
                    text: format!("测试消息 🌅 {index}"),
                    color: -1,
                    placement: "top".into(),
                })
                .collect();
            let seq = i64::from(first) + 1;
            let Some(accepted) = layout.prepare(seq, 0, items) else {
                return -1;
            };
            let widths = accepted.iter().map(|i| 100. + (first + i) as f32).collect();
            let Some(frame) = layout.place(seq, 0, widths) else {
                return -1;
            };
            for item in frame.added {
                sum += first
                    + item.index
                    + item.from_x as i32
                    + item.center_y as i32
                    + item.duration_ms as i32;
            }
        }
        black_box(sum);
        let nanos = start.elapsed().as_nanos();
        if nanos > i32::MAX as u128 {
            return -1;
        }
        ((nanos as i64) << 32) | i64::from(sum)
    })
    .unwrap_or(-1)
}

/// 格式 1，固定步长 24 字节。返回写入字节数，错误返回 -1。
///
/// # Safety
/// 调用者保证 dst 是独占的有效直接缓冲区，容量至少为 capacity 字节。
/// 指针在调用返回后立即失效。每项以本机字节序写入，不要求调用者结构体对齐。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn positions(
    version: i32,
    count: i32,
    frame: i32,
    dst: *mut u8,
    capacity: i32,
) -> i32 {
    if version != 1
        || ![40, 100, 200].contains(&count)
        || !(-1..30).contains(&frame)
        || dst.is_null()
        || capacity < count * 24
    {
        return -1;
    }
    // SAFETY: 基准的 Kotlin 端分配固定容量直接缓冲区并持有强引用，当前线程同步消费。
    let bytes = unsafe { std::slice::from_raw_parts_mut(dst, count as usize * 24) };
    for (i, record) in bytes.chunks_exact_mut(24).enumerate() {
        // 20 列，最多 10 行，整个周期都在 960 × 540 的测试视口内。
        let x0 = 928. - (i % 20) as f32 * 36.;
        let x1 = 706. - (i % 20) as f32 * 36.;
        let x = if frame < 0 {
            x0
        } else {
            x0 + (x1 - x0) * (frame as f32 / 30.)
        };
        let values = [
            i as u32,
            x.to_bits(),
            x1.to_bits(),
            ((i / 20) as f32 * 36.).to_bits(),
            32f32.to_bits(),
            0xffccffdd,
        ];
        for (slot, value) in record.chunks_exact_mut(4).zip(values) {
            slot.copy_from_slice(&value.to_ne_bytes());
        }
    }
    count * 24
}
