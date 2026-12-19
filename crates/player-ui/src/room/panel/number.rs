//! 设置页只在编辑期间保留一个数字输入实体，与屏蔽词拥有各自的选区及 IME 上下文。
use super::{Action, Choice, Number, Panel};
use gpui::{Context, Div, Entity, KeyDownEvent, Render, Role, Window, div, prelude::*, px};
use simple_live_fluent::{
    number_box,
    text_field::{FieldOwner, FieldStyle, TextField},
};

impl Number {
    fn label(self) -> &'static str {
        match self {
            Self::Size => "互动文字大小",
            Self::Limit => "互动自动清理",
        }
    }

    pub(super) fn next(self, old: u16, draft: &str, step: i16) -> u16 {
        self.clamp(draft.parse().unwrap_or(old).saturating_add_signed(step))
    }
}

pub(in crate::room) struct Editor {
    which: Number,
    input: TextField,
    style: FieldStyle,
}

impl FieldOwner for Editor {
    fn field(&mut self) -> &mut TextField {
        &mut self.input
    }

    fn field_pressed(&mut self, _: &Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
    }
}

impl Render for Editor {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.input
            .element("chat-number", "", self.style, w, cx)
            .role(Role::SpinButton)
            .aria_label(self.which.label())
            .aria_value(self.input.value())
            .border_0()
            .px(px(6.))
            .size_full()
    }
}

impl Panel {
    pub(in crate::room) fn finish_number(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(editor) = self.draft.take() else {
            return false;
        };
        let editor = editor.read(cx);
        if editor.input.composing() {
            return false;
        }
        let field = editor.which;
        let value = editor.input.value();
        self.apply_number(field, &value, 0, cx);
        field == Number::Limit
    }

    pub(super) fn edit_number(
        &mut self,
        field: Number,
        step: i16,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = self
            .draft
            .take()
            .filter(|editor| editor.read(cx).which == field)
            .map(|editor| editor.read(cx).input.value())
            .unwrap_or_default();
        self.apply_number(field, &value, step, cx);
        let old = self.number(field);
        let editor = cx.new(|cx| Editor {
            which: field,
            input: TextField::integer(cx.focus_handle(), old),
            style: self.palette.into(),
        });
        editor.read(cx).input.focus.clone().focus(w, cx);
        self.draft = Some(editor);
    }

    pub(in crate::room) fn number_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.draft.clone() else {
            return;
        };
        let field = editor.read(cx).which;
        let step = match event.keystroke.key.as_str() {
            "up" => 1,
            "down" => -1,
            "pageup" => 10,
            "pagedown" => -10,
            "enter" => 0,
            _ => {
                editor.update(cx, |e, cx| {
                    e.edit_field_key(event, w, cx);
                });
                return;
            }
        };
        let value = editor.read(cx).input.value();
        self.apply_number(field, &value, step, cx);
        editor.update(cx, |e, cx| {
            e.input.replace_value(&self.number(field).to_string());
            e.input.select_all();
            w.notify_text_input_changed(&e.input.focus);
            cx.notify();
        });
    }

    pub(in crate::room) fn number_state(
        &self,
        window: &Window,
        cx: &gpui::App,
    ) -> (u16, usize, &'static str) {
        let active = self
            .draft
            .as_ref()
            .map(|e| e.read(cx))
            .filter(|e| e.input.focus.is_focused(window));
        (
            self.font_size,
            self.limit,
            match active.map(|e| e.which) {
                None => "none",
                Some(Number::Size) => "size",
                Some(Number::Limit) => "limit",
            },
        )
    }

    pub(in crate::room) fn number_composing(&self, cx: &gpui::App) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|e| e.read(cx).input.composing())
    }

    pub(super) fn number_box(&self, field: Number, cx: &Context<Self>) -> Div {
        let label = field.label();
        let p = self.palette.into();
        let editor: Option<&Entity<Editor>> =
            self.draft.as_ref().filter(|e| e.read(cx).which == field);
        let face = if let Some(editor) = editor {
            editor.clone().into_any_element()
        } else {
            number_box::face(label, self.number(field), p)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(Action::Panel(Choice::Number(field, 0)));
                }))
                .into_any_element()
        };
        div().w_full().mt(px(10.)).px(px(2.)).child(label).child(
            number_box::compact(label, p, editor.is_some(), face, |button, step| {
                button.on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(Action::Panel(Choice::Number(field, step)));
                }))
            })
            .w_full()
            .mt(px(4.)),
        )
    }
}

#[test]
fn spin_uses_the_draft_empty_restores_and_limits_are_enforced() {
    assert_eq!(Number::Size.next(14, "25", 1), 26);
    assert_eq!(Number::Size.next(14, "", 0), 14);
    assert_eq!(Number::Limit.next(200, "50", -10), 40);
    assert_eq!(
        Number::Limit.next(200, "9999", 1),
        simple_live_danmaku::MAX_CHAT as u16
    );
}
