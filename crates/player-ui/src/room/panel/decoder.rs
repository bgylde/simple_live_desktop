//! 直播解码器下拉框。方向键只移动焦点，确认前不修改选择或重开播放。
use super::super::controls::combo::{Key, navigate};
use super::{Action, Choice, DecoderMode, Panel, Room};
use gpui::{
    Context, Div, KeyDownEvent, MouseButton, Role, Window, anchored, deferred, div, prelude::*, px,
};
use simple_live_fluent::{combo_face, glyph};

pub(in crate::room) const DECODERS: [(DecoderMode, &str); 3] = [
    (DecoderMode::Auto, "自动"),
    (DecoderMode::Hardware, "强制硬解"),
    (DecoderMode::Software, "强制软解"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::room) struct Selection {
    selected: DecoderMode,
    actual: Option<DecoderMode>,
    pub(in crate::room) pending: bool,
}

fn index(mode: DecoderMode) -> usize {
    DECODERS.iter().position(|(v, _)| *v == mode).unwrap_or(0)
}

impl Selection {
    pub(in crate::room) fn label(self) -> &'static str {
        DECODERS[index(self.selected)].1
    }

    pub(in crate::room) fn status(self) -> &'static str {
        match self.actual {
            Some(DecoderMode::Hardware) => "当前硬件解码",
            Some(DecoderMode::Software) => "当前软件解码",
            _ => "等待解码画面",
        }
    }
}

pub(in crate::room) const PENDING: &str = "更改清晰度、切换线路或刷新后生效";

fn cursor_after(key: Key, selected: DecoderMode) -> Option<DecoderMode> {
    match key {
        Key::Open => Some(selected),
        Key::Focus(i) => Some(DECODERS[i].0),
        _ => None,
    }
}

impl Room {
    pub(in crate::room) fn decoder_selection(&self) -> Option<Selection> {
        let live = self.live.as_ref()?;
        Some(Selection {
            selected: live.requested(),
            actual: self.local.as_ref().and_then(|p| p.actual_decoder()),
            pending: live.decoder_pending(),
        })
    }

    pub(in crate::room) fn decoder_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let panel = self.panel.read(cx);
        let Some(info) = panel.decoder else {
            return false;
        };
        let key = event.keystroke.key.as_str();
        let action = navigate(
            panel.decoder_cursor.map(index),
            DECODERS.len(),
            key,
            event.keystroke.modifiers,
            event.is_held,
            true,
        );
        match action {
            Key::Pass => return false,
            Key::Consume => return true,
            _ => {}
        }
        self.panel.update(cx, |p, cx| {
            p.decoder_cursor = cursor_after(action, info.selected);
            cx.notify();
        });
        if let Key::Commit(i) = action {
            self.activate(Action::Decoder(DECODERS[i].0), window, cx);
        }
        key != "tab"
    }
}

impl Panel {
    pub(in crate::room) fn toggle_decoder(&mut self, cx: &mut Context<Self>) {
        self.draft = None;
        self.focus = Some(Action::Panel(Choice::Decoder));
        self.decoder_cursor = match self.decoder_cursor {
            Some(_) => None,
            None => self.decoder.map(|info| info.selected),
        };
        cx.notify();
    }

    pub(super) fn decoder_box(&self, info: Selection, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let face = self
            .button(Action::Panel(Choice::Decoder), "解码器", cx)
            .role(Role::ComboBox)
            .aria_expanded(self.decoder_cursor.is_some())
            .aria_value(info.label())
            .px_0()
            .w_full()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                combo_face(info.label(), p.text, p.surface, p.line)
                    .w_full()
                    .px(px(if self.width < 140 { 3. } else { 10. })),
            );
        let field = div()
            .relative()
            .w_full()
            .max_w(px(140.))
            .child(face)
            .when_some(self.decoder_cursor, |field, focus| {
                let menu = div()
                    .id("decoder-list")
                    .role(Role::ListBox)
                    .aria_label("解码器")
                    .occlude()
                    .w(px(140.))
                    .p(px(4.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(p.line)
                    .bg(p.surface)
                    .shadow_md()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down_out(cx.listener(|panel, _, _, cx| {
                        panel.decoder_cursor = None;
                        cx.notify();
                    }))
                    .children(DECODERS.map(|(mode, label)| {
                        self.button(Action::Decoder(mode), label, cx)
                            .w_full()
                            .justify_between()
                            .role(Role::ListBoxOption)
                            .aria_selected(mode == info.selected)
                            .when(mode == focus, |el| {
                                el.aria_active_descendant()
                                    .border_color(p.accent)
                                    .bg(p.selected)
                            })
                            .child(label)
                            .when(mode == info.selected, |el| {
                                el.child(glyph("\u{e73e}", 14.).text_color(p.accent))
                            })
                    }));
                field.child(div().absolute().top_0().left_0().child(deferred(
                    anchored().snap_to_window_with_margin(px(6.)).child(menu),
                )))
            });
        div()
            .w_full()
            .px(px(2.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child("解码器")
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(p.dim)
                    .child(info.status()),
            )
            .child(field)
            .when(info.pending, |s| {
                s.child(div().text_size(px(12.)).text_color(p.accent).child(PENDING))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use DecoderMode::*;

    #[test]
    fn cursor_is_separate_from_selection_and_keeps_player_shortcuts_out() {
        let action = |at: Option<DecoderMode>, key, held| {
            navigate(
                at.map(index),
                DECODERS.len(),
                key,
                gpui::Modifiers::default(),
                held,
                true,
            )
        };
        assert_eq!(cursor_after(action(None, "down", false), Auto), Some(Auto));
        assert_eq!(
            cursor_after(action(Some(Auto), "down", false), Auto),
            Some(Hardware)
        );
        assert_eq!(
            cursor_after(action(Some(Hardware), "end", false), Auto),
            Some(Software)
        );
        assert_eq!(
            action(Some(Software), "enter", false),
            Key::Commit(index(Software))
        );
        assert_eq!(action(Some(Software), "space", true), Key::Consume);
        assert_eq!(action(Some(Software), "p", false), Key::Consume);
        for key in ["escape", "tab"] {
            let cancel = action(Some(Software), key, false);
            assert_eq!(cancel, Key::Cancel);
            assert_eq!(cursor_after(cancel, Auto), None);
        }
    }

    #[test]
    fn pending_choice_is_never_used_as_the_playing_decoder_label() {
        let info = Selection {
            selected: Hardware,
            actual: Some(Software),
            pending: true,
        };
        assert_eq!(info.label(), "强制硬解");
        assert_eq!(info.status(), "当前软件解码");
        assert_eq!(
            Selection {
                actual: None,
                ..info
            }
            .status(),
            "等待解码画面"
        );
    }
}
