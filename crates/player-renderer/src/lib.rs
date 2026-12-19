//! D3D11 测试图源、YUV420P 和同设备 NV12 呈现。窗口线程拥有交换链，
//! D3D11VA 解码器只共享启用多线程保护的设备及即时上下文。

#[cfg(windows)]
mod d3d;
#[cfg(windows)]
pub use d3d::{GpuStats, HardwareView, Renderer, VisibilityStats, create_decoder_device};

/// 先裁到物理客户区，再按显示比例居中。避免 DPI 切换期间使用上一帧的尺寸越界。
#[cfg(any(windows, test))]
fn viewport([x, y, w, h]: [u32; 4], [cw, ch]: [u32; 2], [dw, dh]: [f32; 2]) -> Option<[f32; 4]> {
    let w = w.min(cw.saturating_sub(x)) as f32;
    let h = h.min(ch.saturating_sub(y)) as f32;
    let unit = (w / dw).min(h / dh);
    let width = dw * unit;
    let height = dh * unit;
    (unit > 0.).then_some([
        x as f32 + (w - width) * 0.5,
        y as f32 + (h - height) * 0.5,
        width,
        height,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    const WIDE: [f32; 2] = [16., 9.];

    #[test]
    fn aspect_fits_with_letterbox_or_pillarbox() {
        let client = [1920, 1080];
        assert_eq!(
            viewport([0, 0, 1920, 1080], client, WIDE),
            Some([0., 0., 1920., 1080.])
        );
        assert_eq!(
            viewport([8, 16, 800, 600], client, WIDE),
            Some([8., 91., 800., 450.])
        );
        assert_eq!(
            viewport([8, 16, 1800, 900], client, WIDE),
            Some([108., 16., 1600., 900.])
        );
    }

    #[test]
    fn clipped_or_minimized_window() {
        assert_eq!(
            viewport([0, 0, 1920, 1080], [1280, 720], WIDE),
            Some([0., 0., 1280., 720.])
        );
        assert_eq!(viewport([0, 0, 1920, 1080], [0, 0], WIDE), None);
        assert_eq!(viewport([600, 0, 60, 30], [400, 300], WIDE), None);
    }
}
