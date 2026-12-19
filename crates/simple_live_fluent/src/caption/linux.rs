//! 仅当合成器要求客户端装饰时提供标题栏按钮和边框缩放。
use gpui::{
    CursorStyle, Decorations, Div, MouseButton, ResizeEdge, Rgba, Window, div, prelude::*, px,
};

/// 部分 Wayland 合成器只支持客户端装饰，需要由应用提供窗口操作。
pub(super) fn window_buttons(window: &Window, color: Rgba) -> Option<Div> {
    if window.is_fullscreen() || matches!(window.window_decorations(), Decorations::Server) {
        return None;
    }
    let controls = window.window_controls();
    let button = |name: &'static str, code| {
        crate::button_base(name, name)
            .size(px(30.))
            .px_0()
            .rounded_full()
            .hover(move |s| s.bg(Rgba { a: 0.12, ..color }))
            .child(crate::glyph(code, 15.))
    };
    Some(
        div()
            .flex()
            .flex_none()
            .ml(px(6.))
            .gap(px(2.))
            .when(controls.minimize && window.is_minimizable(), |row| {
                row.child(button("最小化", "\u{e921}").on_click(|_, w, _| w.minimize_window()))
            })
            .when(controls.maximize && window.is_resizable(), |row| {
                let zoom = if window.is_maximized() {
                    button("还原", "\u{e923}")
                } else {
                    button("最大化", "\u{e922}")
                };
                row.child(zoom.on_click(|_, w, _| w.zoom_window()))
            })
            .child(button("关闭", "\u{e711}").on_click(|_, w, _| w.remove_window())),
    )
}

/// 放在窗口根容器的内容之后，避免普通控件抢到边框的拖曳事件。
pub fn resize_handles(window: &Window) -> impl Iterator<Item = Div> {
    let enabled = window.is_resizable() && !window.is_fullscreen() && !window.is_maximized();
    resize_edges(window.window_decorations(), enabled).map(|edge| {
        use ResizeEdge::*;
        let cursor = match edge {
            Left | Right => CursorStyle::ResizeLeftRight,
            Top | Bottom => CursorStyle::ResizeUpDown,
            TopLeft | BottomRight => CursorStyle::ResizeUpLeftDownRight,
            TopRight | BottomLeft => CursorStyle::ResizeUpRightDownLeft,
        };
        let handle = div().absolute().occlude().cursor(cursor).on_mouse_down(
            MouseButton::Left,
            move |_, w, cx| {
                cx.stop_propagation();
                w.start_window_resize(edge);
            },
        );
        match edge {
            Top => handle.top_0().left_0().w_full().h(px(4.)),
            Bottom => handle.bottom_0().left_0().w_full().h(px(4.)),
            Left => handle.left_0().top_0().h_full().w(px(4.)),
            Right => handle.right_0().top_0().h_full().w(px(4.)),
            TopLeft => handle.top_0().left_0().size(px(8.)),
            TopRight => handle.top_0().right_0().size(px(8.)),
            BottomLeft => handle.bottom_0().left_0().size(px(8.)),
            BottomRight => handle.bottom_0().right_0().size(px(8.)),
        }
    })
}

fn resize_edges(decorations: Decorations, enabled: bool) -> impl Iterator<Item = ResizeEdge> {
    use ResizeEdge::*;
    let tiled = match decorations {
        Decorations::Client { tiling } if enabled => tiling,
        _ => gpui::Tiling::tiled(),
    };
    // 角落覆盖相邻两条边，贴靠的边交给合成器。
    [
        (Top, tiled.top),
        (Bottom, tiled.bottom),
        (Left, tiled.left),
        (Right, tiled.right),
        (TopLeft, tiled.top || tiled.left),
        (TopRight, tiled.top || tiled.right),
        (BottomLeft, tiled.bottom || tiled.left),
        (BottomRight, tiled.bottom || tiled.right),
    ]
    .into_iter()
    .filter_map(|(edge, blocked)| (!blocked).then_some(edge))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unconstrained_client_edges_receive_resize_events() {
        let mut tiling = gpui::Tiling::default();
        let client = Decorations::Client { tiling };
        assert_eq!(resize_edges(Decorations::Server, true).count(), 0);
        assert_eq!(resize_edges(client, false).count(), 0);
        assert_eq!(resize_edges(client, true).count(), 8);

        tiling.left = true;
        tiling.top = true;
        let edges = resize_edges(Decorations::Client { tiling }, true);
        use ResizeEdge::*;
        assert!(edges.eq([Bottom, Right, BottomRight]));
    }
}
