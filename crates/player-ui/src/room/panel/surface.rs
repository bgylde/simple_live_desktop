//! 进房外观与播放后的面板共用尺寸、标题和选中状态。解析期间无需创建播放器。
use super::*;

// Fluent LayerFillColorDefaultBrush 在当前不透明播放器底色上的合成色。
pub(super) fn layer(p: Palette) -> gpui::Rgba {
    if p.high_contrast {
        p.surface
    } else if p.dark {
        gpui::rgb(0x272727)
    } else {
        gpui::rgb(0xf9f9f9)
    }
}

pub(super) fn panel_stack(p: Palette) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .gap(px(4.))
        .pr(px(crate::room::SIDE_INSET))
        .bg(p.background)
        .text_color(p.text)
}

pub(super) fn tab_pane(p: Palette) -> Div {
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .rounded_tl(px(8.))
        .rounded_tr(px(8.))
        .border_1()
        .border_color(p.line)
        .bg(layer(p))
}

pub(super) fn tab_strip() -> Div {
    div()
        .w_full()
        .flex()
        .flex_wrap()
        .flex_shrink_0()
        .pt(px(4.))
        .text_size(px(15.))
        .line_height(px(22.))
}

pub(super) fn tab_text(p: Palette, title: gpui::SharedString, selected: bool) -> Div {
    div()
        .relative()
        .flex()
        .h(px(38.))
        .items_center()
        .text_color(if selected { p.text } else { p.dim })
        .child(title)
        .when(selected, |el| el.child(tab_indicator(p)))
}

fn tab_indicator(p: Palette) -> Div {
    div()
        .absolute()
        .bottom(px(-2.))
        .w_full()
        .h(px(3.))
        .rounded(px(2.))
        .bg(p.accent)
}

/// 用于窗口标题栏下方，status 可为加载环或失败后可操作的控件。
#[cfg(feature = "client")]
pub fn opening_surface(
    window: &Window,
    palette: Palette,
    anchor: &str,
    status: gpui::AnyElement,
) -> Div {
    use crate::room::{DEFAULT_SIDEBAR, Mode, OPENING_BG};
    let size = window.viewport_size();
    let layout = Layout::for_window(
        size.width.into(),
        size.height.into(),
        window.scale_factor(),
        DEFAULT_SIDEBAR,
        Mode::Normal,
        true,
    );
    let p = palette;
    div()
        .relative()
        .w_full()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .bg(p.background)
        .font_family("Microsoft YaHei UI")
        .text_size(px(14.))
        .child(
            div().w(px(layout.video_w)).h_full().bg(p.surface).child(
                div()
                    .w_full()
                    .h(px(layout.video_h))
                    .bg(gpui::rgb(OPENING_BG))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(status),
            ),
        )
        .when(layout.side > 0., |el| {
            // 只展示已知的主播和当前页签。播放数据就绪后才挂载其他交互控件。
            let tabs = tab_strip().child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(42.))
                    .px(px(12.))
                    .child(tab_text(p, TABS[0].into(), true)),
            );
            el.child(
                panel_stack(p)
                    .absolute()
                    .top_0()
                    .right_0()
                    .w(px(layout.side))
                    .pl(px(crate::room::SIDE_INSET))
                    .child(host::opening_host(p, anchor))
                    .child(tab_pane(p).child(tabs)),
            )
        })
}
