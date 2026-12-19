//! 主窗和直播间共享的紧凑数字框。编辑状态沿用单行框的键盘、字形命中与选区。
use crate::{button, glyph, text_field::FieldStyle};
use gpui::{Div, IntoElement, Role, Stateful, div, prelude::*, px};

pub fn face(label: &'static str, value: u16, p: FieldStyle) -> Stateful<Div> {
    let value = value.to_string();
    div()
        .id(label)
        .role(Role::SpinButton)
        .aria_label(label)
        .aria_value(value.clone())
        .size_full()
        .flex()
        .items_center()
        .pl(px(6.))
        .cursor_text()
        .hover(|style| style.bg(p.selected))
        .child(value)
}

/// 两个方向键紧贴输入区，给 100 DIP 的窄侧栏保留四位数字所需的宽度。
pub fn compact(
    label: &'static str,
    p: FieldStyle,
    focused: bool,
    editor: impl IntoElement,
    bind: impl Fn(Stateful<Div>, i16) -> Stateful<Div>,
) -> Div {
    let step = |direction: i16, name, code| {
        let button = button(
            (label, usize::from(direction > 0)),
            name,
            p.selected,
            p.line,
        )
        .aria_label(format!("{label} {name}"))
        .h(px(15.))
        .w(px(26.))
        .px_0()
        .child(glyph(code, 10.));
        bind(button, direction)
    };
    div()
        .flex()
        .items_center()
        .h(px(32.))
        .max_w(px(140.))
        .min_w_0()
        .rounded(px(4.))
        .border_1()
        .border_color(if focused { p.accent } else { p.line })
        .bg(p.surface)
        .text_color(p.text)
        .child(div().min_w_0().flex_1().h_full().child(editor))
        .child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .border_l_1()
                .border_color(p.line)
                .child(step(1, "增加", "\u{e70e}"))
                .child(step(-1, "减少", "\u{e70d}")),
        )
}
