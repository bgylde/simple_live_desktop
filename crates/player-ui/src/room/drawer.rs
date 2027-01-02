//! 对应 LiveRoomPage 的 XBoxSplitView。仅打开期间保留滚动状态，不修改视频矩形或互动页签。
use super::{
    Action, Context, Entity, Layout, Mode, Panel, Render, Room, StyleRefinement, Window,
    controls::{Setting, Tracks},
    panel::decoder::{DECODERS, PENDING},
    perf,
};
use gpui::{ClickEvent, Div, ScrollHandle, div, point, prelude::*, px, rgba};
use simple_live_danmaku::Effect;
use simple_live_fluent::{button, glyph, toggle};
use std::time::Instant;
mod notice;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Key {
    Chat,
    Menu,
    Back,
    Up,
    Down,
    Left,
    Right,
    Select,
    Click(usize),
}

impl Key {
    pub(super) fn shortcut(key: &str, shift: bool, held: bool) -> Option<Self> {
        if held && !matches!(key, "down" | "up" | "left" | "right") {
            return None;
        }
        Some(match key {
            "g" => Self::Menu,
            "y" => Self::Chat,
            "escape" => Self::Back,
            "tab" if shift => Self::Up,
            "down" | "tab" => Self::Down,
            "up" => Self::Up,
            "left" => Self::Left,
            "right" => Self::Right,
            "enter" | "space" => Self::Select,
            _ => return None,
        })
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Page {
    Chat,
    Notice,
    Settings,
    Picker(Item),
}

pub(super) struct Drawer {
    page: Page,
    focus: usize,
    scroll: ScrollHandle,
    paid: Option<Entity<PaidList>>,
    reading: Option<notice::Reading>,
}

impl Drawer {
    pub(super) fn focus_setting(&mut self, s: Setting, live: bool, station: bool, mode: Mode) {
        if let Some(index) = settings(station, live, mode).position(|item| item == Item::Setting(s))
        {
            self.focus = index;
        }
    }

    pub(super) fn chat(&self) -> bool {
        self.page == Page::Chat && self.reading.is_none()
    }
}

// 列表按互动内容失效，复用有界留言和字体布局，不随每次视频帧提交重建所有卡片。
struct PaidList {
    panel: Entity<Panel>,
    _changes: gpui::Subscription,
    scroll: ScrollHandle,
    cursor: Option<u64>,
}

impl Render for PaidList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.panel.read(cx);
        if self.cursor.and_then(|key| p.paid.index(key)).is_none() {
            self.cursor = p.paid.key(0);
        }
        p.paid
            .list(
                p.palette,
                self.panel.downgrade(),
                self.cursor,
                &mut super::panel::AvatarFrame::new(window, cx.reduce_motion()),
            )
            .track_scroll(&self.scroll)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Tracks(Tracks),
    Decoder,
    Enabled,
    Setting(Setting),
}

fn settings(station: bool, live: bool, mode: Mode) -> impl Iterator<Item = Item> {
    [Tracks::Quality, Tracks::Route]
        .into_iter()
        .filter(move |_| station)
        .map(Item::Tracks)
        .chain(live.then_some(Item::Decoder))
        .chain([Item::Enabled])
        .chain(
            Setting::ALL
                .into_iter()
                .filter(move |s| {
                    s.action().available_in(mode) && (station || *s != Setting::BlockEmotes)
                })
                .map(Item::Setting),
        )
}

impl Item {
    fn action(self, direction: i8) -> Option<Action> {
        Some(match self {
            Self::Tracks(_) | Self::Decoder => return None,
            Self::Enabled => Action::MenuToggle,
            Self::Setting(s) => Action::Adjust(s, direction),
        })
    }
}

fn step(index: usize, len: usize, up: bool) -> usize {
    if len == 0 {
        0
    } else if up {
        index.checked_sub(1).unwrap_or(len - 1).min(len - 1)
    } else {
        (index + 1) % len
    }
}

impl Room {
    // 仅用于离线本地内嵌样本。永远不输出输入文本、系统快捷键或站点信息。
    pub(super) fn trace_drawer_key(
        &self,
        event: &gpui::KeyDownEvent,
        window: &Window,
        cx: &Context<Self>,
    ) {
        if !self.trace_embedded_input() {
            return;
        }
        let Some(d) = self.ui.drawer.as_ref() else {
            return;
        };
        let key = event.keystroke.key.as_str();
        if !matches!(key, "up" | "down" | "left" | "right" | "enter" | "escape") {
            return;
        }
        let m = event.keystroke.modifiers;
        println!(
            "drawer_key={key} page={:?} index={} active={} focused={} held={} modified={} editing={} tick_ms={}",
            d.page,
            d.focus,
            window.is_window_active() as u8,
            self.focus.is_focused(window) as u8,
            event.is_held as u8,
            (m.control || m.alt || m.platform) as u8,
            self.panel.read(cx).editing(window) as u8,
            super::native::tick_ms()
        );
    }

    fn picker_len(&self, item: Item) -> usize {
        match item {
            Item::Tracks(t) => self.tracks(t),
            Item::Decoder => DECODERS.len(),
            Item::Setting(Setting::Style) => Effect::ALL.len(),
            Item::Setting(s) => s.preset_count(&self.settings),
            _ => 0,
        }
    }

    fn picker_entry(&self, item: Item, i: usize) -> Option<(String, bool, Action)> {
        Some(match item {
            Item::Tracks(t) => {
                let (label, on) = self.track_label(t, i)?;
                (label, on, Action::Pick(t, i))
            }
            Item::Decoder => {
                let &(mode, label) = DECODERS.get(i)?;
                (
                    label.into(),
                    self.live.as_ref()?.requested() == mode,
                    Action::Decoder(mode),
                )
            }
            Item::Setting(Setting::Style) => {
                let &effect = Effect::ALL.get(i)?;
                let settings = simple_live_danmaku::Settings {
                    effect,
                    ..self.settings
                };
                (
                    Setting::Style.display(&settings),
                    effect == self.settings.effect,
                    Action::Effect(effect),
                )
            }
            Item::Setting(s) => return s.preset_entry(&self.settings, i),
            _ => return None,
        })
    }

    fn drawer_settings(&self) -> impl Iterator<Item = Item> + use<> {
        settings(
            self.station_labels().is_some(),
            self.live.is_some(),
            self.mode,
        )
    }

    fn open_drawer(&mut self, page: Page, focus: usize, cx: &mut Context<Self>) {
        self.gamepad.info.drawer(true, cx);
        self.clear_focus(cx);
        let scroll = ScrollHandle::new();
        let paid = (page == Page::Chat).then(|| {
            cx.new(|cx| PaidList {
                _changes: cx.observe(&self.panel, |_, _, cx| cx.notify()),
                panel: self.panel.clone(),
                scroll: scroll.clone(),
                cursor: self.panel.read(cx).paid.key(0),
            })
        });
        if focus > 0 {
            scroll.scroll_to_item(focus);
        }
        self.ui.drawer = Some(Drawer {
            page,
            focus,
            scroll,
            paid,
            reading: None,
        });
        println!("drawer={page:?}");
    }

    pub(super) fn drawer_input(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        self.interrupt_slide(cx);
        self.ui.slider = None;
        self.last_input = Instant::now();
        self.activity.request(perf::Cause::Action);
        self.focus.focus(window, cx);
        cx.notify();
        if self.reading_input(key, window, cx) {
            return;
        }
        let current = self.ui.drawer.as_ref().map(|d| d.page);
        match (key, current) {
            (Key::Back, Some(Page::Picker(item))) => {
                let i = self.drawer_settings().position(|s| s == item).unwrap_or(0);
                return self.open_drawer(Page::Settings, i, cx);
            }
            (Key::Back, _)
            | (Key::Menu, Some(Page::Settings | Page::Picker(_)))
            | (Key::Chat, Some(Page::Chat)) => {
                self.ui.drawer = None;
                println!("drawer=Closed");
                self.gamepad.info.drawer(false, cx);
                return;
            }
            (Key::Menu, _) => return self.open_drawer(Page::Settings, 0, cx),
            (Key::Chat, _) => return self.open_drawer(Page::Chat, 0, cx),
            (_, None) => return,
            _ => {}
        }
        let Some(page) = current else { return };
        let len = match page {
            Page::Picker(item) => self.picker_len(item),
            Page::Settings => self.drawer_settings().count(),
            Page::Chat | Page::Notice => 0,
        };
        let Some(d) = self.ui.drawer.as_mut() else {
            return;
        };
        if d.chat() {
            if let Some(list) = &d.paid
                && let Some(id) = list.update(cx, |list, cx| list.input(key, cx))
            {
                self.open_notice(id, cx);
            }
            return;
        }
        match key {
            Key::Click(i) if i < len => d.focus = i,
            Key::Up | Key::Down => {
                d.focus = step(d.focus, len, key == Key::Up);
                d.scroll.scroll_to_item(d.focus);
                return;
            }
            Key::Select | Key::Left | Key::Right => {}
            _ => return,
        }
        let index = d.focus;
        if index >= len {
            return;
        }
        if let Page::Picker(item) = page {
            if !matches!(key, Key::Select | Key::Click(_)) {
                return;
            }
            if let Some((_, _, action)) = self.picker_entry(item, index) {
                self.drawer_input(Key::Back, window, cx);
                self.activate(action, window, cx);
            }
        } else if let Some(item) = self.drawer_settings().nth(index) {
            let count = self.picker_len(item);
            // A、回车或点击打开预设；左右仍支持与齿轮内滑块相同的逐步调节。
            if count > 0
                && (matches!(key, Key::Select | Key::Click(_)) || !matches!(item, Item::Setting(_)))
            {
                let i = (0..count)
                    .find(|&i| self.picker_entry(item, i).is_some_and(|(_, on, _)| on))
                    .unwrap_or(0);
                self.open_drawer(Page::Picker(item), i, cx);
            } else if let Some(action) = item.action(if key == Key::Left { -1 } else { 1 }) {
                self.activate(action, window, cx);
            }
        }
    }

    fn setting_face(&self, s: Item) -> (&'static str, String, Option<bool>) {
        match s {
            Item::Enabled => ("弹幕", String::new(), Some(self.enabled)),
            Item::Decoder => (
                "解码器",
                self.decoder_selection()
                    .map_or("自动", |s| s.label())
                    .into(),
                None,
            ),
            Item::Tracks(Tracks::Quality) => (
                "清晰度",
                self.station_labels().map_or("", |v| v.0).to_owned(),
                None,
            ),
            Item::Tracks(Tracks::Route) => (
                "线路",
                self.station_labels()
                    .map_or_else(String::new, |v| v.1.to_string()),
                None,
            ),
            Item::Setting(s) => (
                s.label(),
                s.display(&self.settings),
                match s {
                    Setting::Bold => Some(self.settings.bold),
                    Setting::Color => Some(self.settings.colored),
                    Setting::BlockEmotes => Some(self.settings.block_emotes),
                    _ => None,
                },
            ),
        }
    }

    fn drawer_items(&self, d: &Drawer, layout: Layout, cx: &Context<Self>) -> gpui::Stateful<Div> {
        let p = self.palette;
        let row = |i: usize| {
            button(("drawer-entry", i), "选择", p.hover, p.selected)
                .h(px(46.))
                .w_full()
                .justify_between()
                .border_2()
                .border_color(if d.focus == i { p.accent } else { rgba(0) })
                .when(d.focus == i, |el| {
                    el.bg(p.selected).aria_active_descendant()
                })
                .on_click(cx.listener(move |r, _: &ClickEvent, w, cx| {
                    cx.stop_propagation();
                    r.drawer_input(Key::Click(i), w, cx);
                }))
        };
        let list = div()
            .id("drawer-items")
            .size_full()
            .px(px(12.))
            .overflow_y_scroll()
            .track_scroll(&d.scroll);
        if let Page::Picker(item) = d.page {
            return list.children((0..self.picker_len(item)).filter_map(|i| {
                let (title, active, _) = self.picker_entry(item, i)?;
                Some(
                    row(i)
                        .aria_label(title.clone())
                        .child(div().truncate().child(title))
                        .when(active, |el| {
                            el.child(glyph("\u{e73e}", 15.).text_color(p.accent))
                        }),
                )
            }));
        }
        list.children(self.drawer_settings().enumerate().map(|(i, item)| {
            if let Item::Setting(s @ Setting::Top) = item {
                // 边框 1，列表内边距 12，焦点边框 2，行内边距 10，轨道边框 1，滑块半径 8。
                let width = layout.width.min(360.);
                let left = layout.width - width + 34.;
                return div()
                    .px(px(10.))
                    .py(px(4.))
                    .w_full()
                    .rounded(px(4.))
                    .border_2()
                    .border_color(if d.focus == i { p.accent } else { rgba(0) })
                    .when(d.focus == i, |el| el.bg(p.selected))
                    .child(self.setting_row(s, left, (width - 67.).max(1.), cx))
                    .into_any_element();
            }
            let (label, value, checked) = self.setting_face(item);
            let spoken = checked.map_or(value.as_str(), |on| if on { "开" } else { "关" });
            let face = if let Some(on) = checked {
                toggle(on, p.accent, p.text)
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_w_0()
                    .text_color(p.dim)
                    .child(div().truncate().child(value.clone()))
                    .when(self.picker_len(item) > 0, |el| {
                        el.child(glyph("\u{e76c}", 12.))
                    })
            };
            row(i)
                .aria_label(format!("{label} {spoken}"))
                .child(div().flex_none().child(label))
                .child(face)
                .into_any_element()
        }))
    }

    pub(super) fn draw_drawer(&self, d: &Drawer, layout: Layout, cx: &Context<Self>) -> Div {
        if let Some(reading) = &d.reading {
            return self.draw_notice(reading, layout, cx);
        }
        let p = self.palette;
        let heading = match d.page {
            Page::Settings => "设置".into(),
            Page::Chat => self.panel.read(cx).paid.heading(),
            Page::Notice => return div(),
            Page::Picker(item) => self.setting_face(item).0.into(),
        };
        let body = if let Some(list) = &d.paid {
            list.clone()
                .cached(StyleRefinement::default().size_full())
                .into_any_element()
        } else {
            self.drawer_items(d, layout, cx).into_any_element()
        };
        let nested = matches!(d.page, Page::Picker(_));
        let close = button(
            "drawer-dismiss",
            if nested { "返回" } else { "关闭" },
            p.hover,
            p.selected,
        )
        .child(glyph(if nested { "\u{e72b}" } else { "\u{e8bb}" }, 14.))
        .on_click(cx.listener(|r, _: &ClickEvent, w, cx| {
            cx.stop_propagation();
            r.drawer_input(Key::Back, w, cx)
        }));
        div()
            .absolute()
            .left_0()
            .top_0()
            .size_full()
            .child(
                div()
                    .id("drawer-shield")
                    .absolute()
                    .left_0()
                    .top_0()
                    .size_full()
                    .occlude()
                    .on_click(cx.listener(|r, _: &ClickEvent, w, cx| {
                        cx.stop_propagation();
                        r.drawer_input(Key::Back, w, cx)
                    })),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .w(px(layout.width.min(360.)))
                    .h_full()
                    .occlude()
                    .bg(p.background)
                    .border_l_1()
                    .border_color(p.line)
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_between()
                            .w_full()
                            .h(px(52.))
                            .px(px(14.))
                            .child(div().text_size(px(18.)).child(heading))
                            .child(close),
                    )
                    .when(
                        matches!(d.page, Page::Settings | Page::Picker(Item::Decoder)),
                        |v| {
                            v.when_some(self.decoder_selection(), |v, info| {
                                v.child(
                                    div()
                                        .px(px(16.))
                                        .pb(px(6.))
                                        .text_size(px(12.))
                                        .text_color(p.dim)
                                        .child(info.status())
                                        .when(info.pending, |el| {
                                            el.child(div().text_color(p.accent).child(PENDING))
                                        }),
                                )
                            })
                        },
                    )
                    .child(div().flex_1().min_h_0().w_full().child(body)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_keep_playback_commands_out_of_local_files() {
        let local: Vec<_> = settings(false, false, Mode::Normal).collect();
        assert_eq!(local.len(), 9);
        assert!(
            settings(true, true, Mode::Normal)
                .any(|item| item == Item::Setting(Setting::BlockEmotes))
        );
        assert_eq!(local[0], Item::Enabled);
        assert_eq!(
            local[6].action(-1),
            Some(Action::Adjust(Setting::Style, -1))
        );
        assert_eq!(
            settings(true, true, Mode::Normal)
                .take(3)
                .collect::<Vec<_>>(),
            [
                Item::Tracks(Tracks::Quality),
                Item::Tracks(Tracks::Route),
                Item::Decoder
            ]
        );
    }

    #[test]
    fn mini_keeps_chat_switch_and_live_controls_without_editing_normal_style() {
        assert_eq!(
            settings(false, false, Mode::Mini).collect::<Vec<_>>(),
            [Item::Enabled]
        );
        assert_eq!(
            settings(true, true, Mode::Mini).collect::<Vec<_>>(),
            [
                Item::Tracks(Tracks::Quality),
                Item::Tracks(Tracks::Route),
                Item::Decoder,
                Item::Enabled
            ]
        );
        for action in [
            Action::Danmaku,
            Action::MenuToggle,
            Action::VolumeMenu,
            Action::Pause,
        ] {
            assert!(action.available_in(Mode::Mini));
        }
        for action in [
            Action::Menu,
            Action::Reset,
            Action::Effect(Effect::Outline),
            Action::Preset(Setting::Area, 75),
        ]
        .into_iter()
        .chain(Setting::ALL.map(Setting::action))
        {
            assert!(!action.available_in(Mode::Mini));
            for mode in [Mode::Normal, Mode::Fill, Mode::Fullscreen] {
                assert!(action.available_in(mode));
            }
        }
    }

    #[test]
    fn navigation_handles_disappearing_routes_and_held_keys() {
        assert_eq!(step(3, 0, false), 0);
        assert_eq!(step(3, 1, true), 0);
        assert_eq!(step(0, 5, true), 4);
        assert_eq!(step(4, 5, false), 0);
        assert_eq!(Key::shortcut("tab", true, false), Some(Key::Up));
        assert_eq!(Key::shortcut("escape", false, true), None);
        assert_eq!(Key::shortcut("enter", false, true), None);
        assert_eq!(Key::shortcut("down", false, true), Some(Key::Down));
    }
}
