//! 直播间侧栏和手柄信息条共用 UWP 热度图标及数字格式。
use gpui::{PathBuilder, Rgba, canvas, point, prelude::*, px};

pub(super) fn heat(value: u64) -> String {
    if value < 10_000 {
        value.to_string()
    } else {
        let tenths = value / 1000 + u64::from(value % 1000 >= 500);
        format!("{}.{}万", tenths / 10, tenths % 10)
    }
}

// App.xaml 中 IconHot 的 15×20 轮廓，交由 GPUI 按 DPI 光栅化。
pub(super) fn flame(color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let p =
                |x: f32, y: f32| bounds.origin + point(px((x - 2.5) * 0.93), px((y - 1.8) * 0.93));
            let mut path = PathBuilder::fill();
            path.move_to(p(10.94, 2.73));
            path.cubic_bezier_to(p(9.21, 2.22), p(10.94, 1.8), p(9.74, 1.45));
            path.cubic_bezier_to(p(11.25, 13.05), p(4.38, 9.29), p(11.25, 9.61));
            path.cubic_bezier_to(p(8.72, 15.55), p(11.25, 14.44), p(10.11, 15.56));
            path.cubic_bezier_to(p(6.25, 13.01), p(7.34, 15.53), p(6.25, 14.38));
            path.line_to(p(6.25, 9.67));
            path.cubic_bezier_to(p(4.63, 9.03), p(6.25, 8.82), p(5.22, 8.41));
            path.cubic_bezier_to(p(2.5, 14.3), p(3.59, 10.12), p(2.5, 12.));
            path.cubic_bezier_to(p(10., 21.8), p(2.5, 18.43), p(5.86, 21.8));
            path.cubic_bezier_to(p(17.5, 14.3), p(14.14, 21.8), p(17.5, 18.43));
            path.cubic_bezier_to(p(10.94, 2.73), p(17.5, 7.64), p(10.94, 6.76));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(14.))
    .h(px(19.))
}
