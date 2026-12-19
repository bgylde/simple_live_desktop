//! 直播间下拉列表的键盘规则。列表游标只表示焦点，确认后才改设置或切换线路。
use super::{Action, Room, Tracks};
use gpui::{Context, KeyDownEvent, Modifiers, Window};
use simple_live_danmaku::Effect;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::room) enum Key {
    Pass,
    Open,
    Focus(usize),
    Commit(usize),
    Cancel,
    Consume,
}

/// 关闭时，右栏下拉框可以用方向键展开。齿轮菜单的上下键保留给设置项之间的导航。
pub(in crate::room) fn navigate(
    cursor: Option<usize>,
    len: usize,
    key: &str,
    mods: Modifiers,
    held: bool,
    open_on_arrows: bool,
) -> Key {
    let Some(at) = cursor else {
        let open = if mods.alt {
            key == "down"
        } else {
            key == "f4" || open_on_arrows && matches!(key, "up" | "down")
        };
        return if open && !mods.control && !mods.platform && !held && len > 0 {
            Key::Open
        } else {
            Key::Pass
        };
    };
    if mods.control || mods.platform {
        return Key::Consume;
    }
    if mods.alt {
        return if key == "up" && !held {
            Key::Cancel
        } else {
            Key::Consume
        };
    }
    match key {
        "escape" | "tab" | "f4" if !held => Key::Cancel,
        _ if len == 0 => Key::Consume,
        "home" => Key::Focus(0),
        "end" => Key::Focus(len - 1),
        "left" | "up" => Key::Focus(at.saturating_sub(1).min(len - 1)),
        "right" | "down" => Key::Focus(at.saturating_add(1).min(len - 1)),
        // 线路清单可能已异步刷新。不要把越界的旧焦点解释成新的最后一条。
        "enter" | "space" if !held && at < len => Key::Commit(at),
        _ => Key::Consume,
    }
}

#[derive(Clone, Copy)]
enum List {
    Style,
    Track(Tracks),
}

impl List {
    fn anchor(self) -> Action {
        match self {
            Self::Style => Action::EffectMenu,
            Self::Track(kind) => Action::Tracks(kind),
        }
    }

    fn item(self, index: usize) -> Action {
        match self {
            Self::Style => Action::Effect(Effect::ALL[index]),
            Self::Track(kind) => Action::Pick(kind, index),
        }
    }

    fn cursor(self, focus: Option<Action>) -> Option<usize> {
        match (self, focus) {
            (Self::Style, Some(Action::Effect(effect))) => {
                Effect::ALL.iter().position(|&e| e == effect)
            }
            (Self::Track(t), Some(Action::Pick(kind, index))) if t == kind => Some(index),
            _ => None,
        }
    }
}

impl Room {
    /// 已展开时先处理下拉列表，避免快捷键透传到弹幕、音量、线路或窗口模式。
    pub(in crate::room) fn combo_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (list, open) = match (self.ui.tracks, self.keyboard_focus) {
            (Some(t), _) => (List::Track(t), true),
            _ if self.menu && self.ui.effect_open => (List::Style, true),
            (_, Some(Action::EffectMenu)) if self.menu => (List::Style, false),
            (_, Some(Action::Tracks(t))) if !self.menu => (List::Track(t), false),
            _ => return false,
        };
        let len = match list {
            List::Style => Effect::ALL.len(),
            List::Track(kind) => self.tracks(kind),
        };
        // 打开后若因外部焦点变化暂时没有游标，允许取消或重新定位，不确认任意一项。
        let cursor = open.then(|| list.cursor(self.keyboard_focus).unwrap_or(len));
        let anchor = if matches!(list, List::Track(_)) && self.layout(window).fold_tracks() {
            Action::More
        } else {
            list.anchor()
        };
        let key = event.keystroke.key.as_str();
        match navigate(
            cursor,
            len,
            key,
            event.keystroke.modifiers,
            event.is_held,
            false,
        ) {
            Key::Pass => return false,
            Key::Consume => {}
            Key::Open => self.activate(list.anchor(), window, cx),
            Key::Focus(i) => {
                self.keyboard_focus = Some(list.item(i));
                if matches!(list, List::Track(_)) {
                    self.ui.scroll.scroll_to_item(i);
                }
                self.pointer.reset();
                self.gamepad.info.dismiss("tab");
                self.last_input = Instant::now();
                cx.notify();
            }
            Key::Commit(i) => {
                self.activate(list.item(i), window, cx);
                self.keyboard_focus = Some(anchor);
            }
            Key::Cancel => {
                self.activate(list.anchor(), window, cx);
                self.keyboard_focus = Some(anchor);
                // Tab 以原控件为起点继续遍历外层设置，Shift+Tab 同理。
                return key != "tab";
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_settings_leave_arrow_navigation_to_the_flyout() {
        let plain = Modifiers::default();
        let alt = Modifiers { alt: true, ..plain };
        for key in ["up", "down"] {
            assert_eq!(navigate(None, 4, key, plain, false, false), Key::Pass);
            assert_eq!(navigate(None, 3, key, plain, false, true), Key::Open);
        }
        assert_eq!(navigate(None, 4, "f4", plain, false, false), Key::Open);
        assert_eq!(navigate(None, 4, "down", alt, false, false), Key::Open);
        assert_eq!(navigate(Some(3), 4, "up", alt, false, false), Key::Cancel);
        assert_eq!(
            navigate(Some(2), 4, "down", alt, false, false),
            Key::Consume
        );
        assert_eq!(navigate(None, 4, "f4", plain, true, true), Key::Pass);
    }

    #[test]
    fn focus_is_bounded_and_only_explicit_confirmation_selects() {
        let at = |i, key, held| navigate(Some(i), 4, key, Modifiers::default(), held, false);
        assert_eq!(at(2, "home", false), Key::Focus(0));
        assert_eq!(at(0, "up", false), Key::Focus(0));
        assert_eq!(at(1, "end", false), Key::Focus(3));
        assert_eq!(at(3, "down", true), Key::Focus(3));
        assert_eq!(at(1, "right", true), Key::Focus(2));
        assert_eq!(at(2, "left", false), Key::Focus(1));
        for key in ["enter", "space"] {
            assert_eq!(at(2, key, false), Key::Commit(2));
            assert_eq!(at(2, key, true), Key::Consume);
        }
        for key in ["escape", "f4", "tab"] {
            assert_eq!(at(2, key, false), Key::Cancel);
        }
        for key in ["p", "m", "d", "n", "f11", "q", "f10"] {
            assert_eq!(at(2, key, false), Key::Consume);
        }
    }

    #[test]
    fn style_and_track_anchors_never_become_a_selected_item() {
        let style = List::Style;
        assert_eq!(style.anchor(), Action::EffectMenu);
        assert_eq!(style.cursor(Some(style.anchor())), None);
        for (i, effect) in Effect::ALL.into_iter().enumerate() {
            assert_eq!(style.item(i), Action::Effect(effect));
            assert_eq!(style.cursor(Some(style.item(i))), Some(i));
        }
        let route = List::Track(Tracks::Route);
        let quality = List::Track(Tracks::Quality);
        assert_eq!(route.cursor(Some(route.item(4))), Some(4));
        assert_eq!(quality.cursor(Some(route.item(4))), None);
        assert_eq!(style.cursor(Some(quality.item(0))), None);
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            navigate(Some(2), 4, "tab", shift, false, false),
            Key::Cancel
        );
    }

    #[test]
    fn stale_and_empty_station_choices_cannot_switch() {
        let key = |len, key| navigate(Some(7), len, key, Modifiers::default(), false, false);
        assert_eq!(key(3, "enter"), Key::Consume);
        assert_eq!(key(3, "up"), Key::Focus(2));
        assert_eq!(key(0, "end"), Key::Consume);
        assert_eq!(key(0, "space"), Key::Consume);
        assert_eq!(key(0, "escape"), Key::Cancel);
    }
}
