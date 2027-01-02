//! 窗口变窄时，收起的操作仍可在“更多”中使用。菜单焦点与当前播放选项分离。
use super::*;
use gpui::{Role, ScrollHandle};
use simple_live_danmaku::Effect;
use simple_live_fluent::{Icon, button, toggle};

const SIDE: f32 = 268.;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pane {
    More,
    Quality,
    Route,
    Settings,
    Chat,
    Favorites,
}

pub(super) struct Menu {
    pane: Pane,
    focus: usize,
    scroll: ScrollHandle,
}

const COMMANDS: [(&str, Icon, &str); 10] = [
    ("quality-list", Icon::Adjust, "清晰度"),
    ("route-list", Icon::Link, "播放线路"),
    ("comment-settings", Icon::Settings, "画面与弹幕"),
    ("overlay", Icon::Danmaku, "显示弹幕"),
    ("chat", Icon::Chat, "打开互动"),
    ("favorites", Icon::Star, "关注列表"),
    ("favorite", Icon::Star, "关注主播"),
    ("page-link", Icon::Copy, "复制直播间链接"),
    ("browser", Icon::External, "在浏览器打开"),
    ("refresh-room", Icon::Retry, "刷新播放地址"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Brightness,
    Area,
    Top,
    Scale,
    Duration,
    Opacity,
    Effect,
    Bold,
    Color,
    BlockEmotes,
    Font,
    Reset,
}

const FIELDS: [(Field, &str); 12] = [
    (Field::Brightness, "画面亮度"),
    (Field::Area, "弹幕区域"),
    (Field::Top, "顶部距离"),
    (Field::Scale, "弹幕缩放"),
    (Field::Duration, "滚动时长"),
    (Field::Opacity, "不透明度"),
    (Field::Effect, "文字效果"),
    (Field::Bold, "字体加粗"),
    (Field::Color, "彩色弹幕"),
    (Field::BlockEmotes, "屏蔽图片表情"),
    (Field::Font, "互动字号"),
    (Field::Reset, "恢复显示默认值"),
];

impl Field {
    fn adjust(self, room: &mut Room, brightness: &mut u8, delta: i16) {
        let s = &mut room.style;
        let step = |value: u16, amount: i16, min, max| {
            value.saturating_add_signed(delta * amount).clamp(min, max)
        };
        match self {
            Self::Brightness => *brightness = step((*brightness).into(), 5, 0, 100) as u8,
            Self::Area => s.area = step(s.area, 10, 10, 100),
            Self::Top => s.top = step(s.top, 4, 0, 100),
            Self::Scale => s.scale = step(s.scale, 5, 10, 200),
            Self::Duration => s.duration = step(s.duration, 1, 1, 25),
            Self::Opacity => s.opacity = step(s.opacity, 10, 10, 100),
            Self::Effect => {
                let current = Effect::ALL
                    .iter()
                    .position(|&e| e == s.effect)
                    .unwrap_or_default();
                let i = (current as i16 + delta).rem_euclid(Effect::ALL.len() as i16);
                s.effect = Effect::ALL[i as usize];
            }
            Self::Bold => s.bold = !s.bold,
            Self::Color => s.colored = !s.colored,
            Self::BlockEmotes => s.block_emotes = !s.block_emotes,
            Self::Font => room
                .chat
                .set_font_size(step(room.chat.font_size(), 1, 10, 64)),
            Self::Reset => {
                *brightness = 100;
                *s = Settings::default();
                room.chat.set_font_size(14);
            }
        }
    }

    fn label(self, room: &Room, brightness: u8) -> String {
        let s = room.style;
        match self {
            Self::Brightness => format!("{brightness}%"),
            Self::Area => format!("{}%", s.area),
            Self::Top => format!("{} pt", s.top),
            Self::Scale => format!("{}%", s.scale),
            Self::Duration => format!("{} 秒", s.duration),
            Self::Opacity => format!("{}%", s.opacity),
            Self::Effect => match s.effect {
                Effect::Outline => "描边",
                Effect::Projection => "投影",
                Effect::Shadow => "阴影",
                Effect::None => "无",
            }
            .into(),
            Self::Font => format!("{} pt", room.chat.font_size()),
            _ => String::new(),
        }
    }
}

impl Room {
    pub(super) fn showing(&self, pane: Pane) -> bool {
        self.menu.as_ref().is_some_and(|m| m.pane == pane)
    }

    pub(in crate::playback) fn inline_chat(&self) -> bool {
        self.visible && !self.compact
    }

    pub(super) fn toggle_menu(&mut self, pane: Pane) {
        if self.showing(pane) {
            self.menu = None;
            return;
        }
        if pane == Pane::Favorites
            && let Some((provider, _)) = &self.switcher
        {
            self.fav_items = provider();
        }
        let focus = match pane {
            Pane::Quality => self.quality,
            Pane::Route => self.route,
            _ => 0,
        };
        let scroll = ScrollHandle::new();
        scroll.scroll_to_item(focus);
        self.menu = Some(Menu {
            pane,
            focus,
            scroll,
        });
    }

    fn menu_len(&self, pane: Pane) -> usize {
        match pane {
            Pane::Quality => self.station.qualities.len(),
            Pane::Route => self.station.sources.len(),
            Pane::More => COMMANDS.len(),
            Pane::Settings => FIELDS.len(),
            Pane::Favorites => self.fav_items.len(),
            Pane::Chat => 0,
        }
    }

    fn command(&self, index: usize) -> (Icon, &'static str, String) {
        let (id, icon, label) = COMMANDS[index];
        match id {
            "quality-list" => (
                icon,
                label,
                self.station.qualities[self.quality].label.clone(),
            ),
            "route-list" => (
                icon,
                label,
                format!("{}/{}", self.route + 1, self.station.sources.len()),
            ),
            "favorite" if self.station.favorite => (Icon::StarFilled, "取消关注", String::new()),
            "overlay" if self.overlay => (Icon::DanmakuOff, "关闭弹幕", "D".into()),
            "overlay" => (icon, label, "D".into()),
            "comment-settings" => (icon, label, "P".into()),
            "chat" if self.inline_chat() => (icon, "隐藏互动", String::new()),
            _ => (icon, label, String::new()),
        }
    }
}

impl Player {
    fn choose_room_item(&mut self, pane: Pane, i: usize, delta: i16, cx: &mut Context<Self>) {
        let Some(room) = self.room.as_mut() else {
            return;
        };
        if !room.showing(pane) || i >= room.menu_len(pane) {
            return;
        }
        match pane {
            Pane::Quality => {
                room.menu = None;
                if room.quality != i || self.ended {
                    self.fetch_tracks(i, false, cx);
                } else {
                    room.cancel_request();
                }
            }
            Pane::Route => {
                room.menu = None;
                if room.route != i || self.ended {
                    self.switch_route(i);
                }
            }
            Pane::More => self.room_action(COMMANDS[i].0, cx),
            Pane::Settings => {
                if let Some(menu) = &mut room.menu {
                    menu.focus = i;
                }
                FIELDS[i].0.adjust(room, &mut self.brightness, delta);
                if matches!(FIELDS[i].0, Field::Font | Field::Reset) {
                    room.invalidate_chat(cx);
                }
            }
            Pane::Favorites => {
                if let Some((_, on_switch)) = &room.switcher
                    && let Some(it) = room.fav_items.get(i)
                    && (it.site != room.station.room.site || it.id != room.station.room.id)
                {
                    room.menu = None;
                    on_switch(it.site.clone(), it.id.clone());
                }
            }
            Pane::Chat => {}
        }
        cx.notify();
    }

    pub(in crate::playback) fn room_key(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(room) = &mut self.room else {
            return false;
        };
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let chat = room.showing(Pane::Chat) || (room.menu.is_none() && room.inline_chat());
        if chat && room.chat.key(key, mods.secondary(cx), cx) {
            room.invalidate_chat(cx);
            return true;
        }
        if mods.platform || mods.alt || mods.control {
            return false;
        }
        if key == "p" && !event.is_held {
            room.toggle_menu(Pane::Settings);
            cx.notify();
            return true;
        }
        let Some(pane) = room.menu.as_ref().map(|menu| menu.pane) else {
            return false;
        };
        if matches!(key, "escape" | "tab") {
            room.menu = None;
            cx.notify();
            return true;
        }
        if pane == Pane::Chat {
            return false;
        }
        let count = room.menu_len(pane);
        let Some(menu) = &mut room.menu else {
            return false;
        };
        let current = menu.focus;
        match key {
            "home" => menu.focus = 0,
            "end" => menu.focus = count.saturating_sub(1),
            "up" => menu.focus = current.saturating_sub(1),
            "down" => menu.focus = (current + 1).min(count.saturating_sub(1)),
            "left" | "right" if pane == Pane::Settings => {
                if FIELDS[current].0 != Field::Reset {
                    self.choose_room_item(pane, current, if key == "left" { -1 } else { 1 }, cx);
                }
                return true;
            }
            "enter" | "space" if !event.is_held => {
                self.choose_room_item(pane, current, 1, cx);
                return true;
            }
            _ => return true,
        }
        menu.scroll.scroll_to_item(menu.focus);
        cx.notify();
        true
    }

    pub(in crate::playback) fn room_body(
        &self,
        mut body: Div,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let Some(room) = &self.room else {
            return body;
        };
        if room.inline_chat() {
            body = body.child(self.sidebar(room, p, cx));
        }
        if let Some(menu) = &room.menu {
            body = body.child(self.flyout(room, menu, p, cx));
        }
        body
    }

    pub(in crate::playback) fn room_controls(
        &self,
        mut bar: Div,
        width: f32,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let Some(room) = &self.room else {
            return bar;
        };
        let station = &room.station;
        // 图标和短标签不会被长清晰度名挤出底栏。折叠时仍可通过“更多”访问全部操作。
        let picker = |id, label: String, title, pane, width| {
            button(id, title, p.hover, p.selected)
                .aria_expanded(room.showing(pane))
                .w(px(width))
                .px(px(8.))
                .gap(px(4.))
                .child(div().min_w_0().truncate().child(label))
                .child(Icon::ChevronDown.glyph(12.))
                .tooltip(move |_, cx| cx.new(|_| simple_live_fluent::Tip(title)).into())
                .on_click(cx.listener(move |player, _, _, cx| {
                    player.room_action(id, cx);
                    cx.notify();
                }))
        };
        if width >= 565. {
            let quality = if room.request.is_some() {
                "切换中…".into()
            } else {
                station.qualities[room.quality].label.clone()
            };
            bar = bar.child(picker(
                "quality-list",
                quality,
                "清晰度 (Q)",
                Pane::Quality,
                102.,
            ));
        }
        if width >= 755. && station.sources.len() > 1 {
            bar = bar.child(picker(
                "route-list",
                format!("线路 {}", room.route + 1),
                "线路 (N)",
                Pane::Route,
                94.,
            ));
        }
        if width >= 470. {
            let (icon, tip) = if station.favorite {
                (Icon::StarFilled, "取消关注")
            } else {
                (Icon::Star, "关注主播")
            };
            bar = bar.child(
                self.icon_button("favorite", icon, tip, p, cx)
                    .when(station.favorite, |el| el.text_color(p.accent))
                    .when(room.saving, |el| el.opacity(0.55)),
            );
        }
        if width >= 310. {
            let (icon, tip) = if room.overlay {
                (Icon::Danmaku, "关闭弹幕 (D)")
            } else {
                (Icon::DanmakuOff, "显示弹幕 (D)")
            };
            bar = bar.child(
                self.icon_button("overlay", icon, tip, p, cx)
                    .when(room.overlay, |el| el.text_color(p.accent)),
            );
        }
        if width >= 398. {
            bar = bar.child(
                self.icon_button("comment-settings", Icon::Settings, "画面与弹幕 (P)", p, cx)
                    .aria_expanded(room.showing(Pane::Settings)),
            );
        }
        if width >= 350. {
            let open = room.inline_chat() || room.showing(Pane::Chat);
            bar = bar.child(
                self.icon_button(
                    "chat",
                    Icon::Chat,
                    if open { "隐藏互动" } else { "打开互动" },
                    p,
                    cx,
                )
                .aria_expanded(open)
                .when(open, |el| el.text_color(p.accent)),
            );
        }
        bar = bar.child(
            self.icon_button("room-more", Icon::More, "更多播放选项", p, cx)
                .aria_expanded(room.showing(Pane::More)),
        );
        bar
    }

    fn sidebar(&self, room: &Room, p: Palette, cx: &Context<Self>) -> Div {
        let mut identity = div()
            .flex()
            .items_center()
            .gap(px(5.))
            .text_color(p.dim)
            .text_size(px(12.));
        if let Some((label, logo)) = &room.badge {
            identity = identity
                .child(img(logo.clone()).size(px(15.)))
                .child(*label);
        }
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .flex_none()
            .p(px(10.))
            .when_some(room.avatar.clone(), |el, avatar| {
                el.child(img(avatar).size(px(36.)).rounded_full().flex_none())
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(room.station.room.anchor.clone()))
                    .child(identity),
            )
            .child(self.icon_button("page-link", Icon::Link, "复制直播间链接", p, cx))
            .child(self.icon_button("chat-close", Icon::Close, "关闭互动", p, cx));
        div()
            .w(px(SIDE))
            .max_w_full()
            .h_full()
            .flex_none()
            .bg(p.surface)
            .flex()
            .flex_col()
            .child(header)
            .child(
                div().flex_1().min_h_0().child(
                    room.chat_view
                        .clone()
                        .cached(gpui::StyleRefinement::default().size_full()),
                ),
            )
    }

    fn flyout(&self, room: &Room, menu: &Menu, p: Palette, cx: &Context<Self>) -> Div {
        let title = match menu.pane {
            Pane::Quality => "选择清晰度",
            Pane::Route => "选择播放线路",
            Pane::More => "更多播放选项",
            Pane::Settings => "画面与弹幕",
            Pane::Favorites => "关注列表",
            Pane::Chat => "实时互动",
        };
        let close = || {
            cx.listener(|player, _: &gpui::ClickEvent, _, cx| {
                if let Some(room) = &mut player.room {
                    room.menu = None;
                }
                cx.stop_propagation();
                cx.notify();
            })
        };
        let mut popup = div()
            .flex()
            .flex_col()
            .max_w_full()
            .max_h_full()
            .rounded(px(10.))
            .border_1()
            .border_color(p.line)
            .bg(p.surface)
            .text_color(p.text)
            .shadow_md()
            .overflow_hidden()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if menu.pane == Pane::Chat {
            popup = popup.h_full().child(self.sidebar(room, p, cx));
        } else {
            let heading = div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .pl(px(12.))
                .pr(px(6.))
                .h(px(42.))
                .border_b_1()
                .border_color(p.line)
                .child(title)
                .child(
                    button("flyout-close", "关闭", p.hover, p.selected)
                        .w(px(30.))
                        .px_0()
                        .child(Icon::Close.glyph(14.))
                        .on_click(close()),
                );
            let mut rows = div()
                .id("room-choices")
                .role(Role::Menu)
                .track_scroll(&menu.scroll)
                .overflow_y_scroll()
                .min_h_0()
                .p(px(5.));
            for i in 0..room.menu_len(menu.pane) {
                rows = rows.child(self.choice(room, menu, i, p, cx));
            }
            popup = popup.w(px(278.)).child(heading).child(rows);
        }
        // 单独放置遮罩，不把列表内的点击事件误当成点在菜单外。
        div()
            .absolute()
            .inset_0()
            .when(self.mode != VideoMode::Normal, |el| {
                el.bottom(px(CONTROL_HEIGHT))
            })
            .flex()
            .items_end()
            .justify_end()
            .p(px(8.))
            .child(
                div()
                    .id("room-dismiss")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_click(close()),
            )
            .child(popup)
    }

    fn choice(&self, room: &Room, menu: &Menu, i: usize, p: Palette, cx: &Context<Self>) -> Div {
        let pane = menu.pane;
        let pick = move |delta| {
            cx.listener(move |player, _: &gpui::ClickEvent, _, cx| {
                player.choose_room_item(pane, i, delta, cx);
                cx.stop_propagation();
            })
        };
        let mut row = div()
            .w_full()
            .rounded(px(5.))
            .text_size(px(13.))
            .when(i == menu.focus, |el| el.bg(p.selected));
        let item = |label: &'static str| {
            button(("choice", i), label, p.hover, p.selected)
                .role(Role::MenuItem)
                .w_full()
                .h(px(35.))
                .justify_start()
                .gap(px(10.))
                .when(i == menu.focus, |el| el.aria_active_descendant())
                .on_click(pick(1))
        };
        match pane {
            Pane::Quality | Pane::Route => {
                let (name, label, selected) = if pane == Pane::Quality {
                    (
                        "清晰度",
                        room.station.qualities[i].label.clone(),
                        room.quality == i,
                    )
                } else {
                    let source = &room.station.sources[i];
                    let label = if source.label.is_empty() {
                        format!("线路 {}", i + 1)
                    } else {
                        source.label.clone()
                    };
                    ("线路", label, room.route == i)
                };
                row = row.child(
                    item(name)
                        .aria_label(label.clone())
                        .aria_selected(selected)
                        .child(div().min_w_0().flex_1().truncate().child(label))
                        .when(selected, |el| {
                            el.text_color(p.accent).child(Icon::Check.glyph(16.))
                        }),
                );
            }
            Pane::More => {
                let (icon, label, detail) = room.command(i);
                row = row.child(
                    item(label)
                        .child(icon.glyph(16.))
                        .child(label)
                        .child(div().flex_1())
                        .child(
                            div()
                                .min_w_0()
                                .max_w(px(92.))
                                .truncate()
                                .text_color(p.dim)
                                .child(detail),
                        ),
                );
            }
            Pane::Settings => {
                let (field, label) = FIELDS[i];
                row = match field {
                    Field::Bold | Field::Color | Field::BlockEmotes => {
                        let enabled = if field == Field::BlockEmotes {
                            room.style.block_emotes
                        } else if field == Field::Bold {
                            room.style.bold
                        } else {
                            room.style.colored
                        };
                        row.child(
                            item(label)
                                .justify_between()
                                .aria_selected(enabled)
                                .child(label)
                                .child(toggle(enabled, p.accent, p.text)),
                        )
                    }
                    Field::Reset => {
                        row.child(item(label).child(Icon::Retry.glyph(15.)).child(label))
                    }
                    _ => {
                        let step = |id: &'static str, delta: i16, symbol: &'static str| {
                            button((id, i), label, p.hover, p.selected)
                                .w(px(28.))
                                .h(px(28.))
                                .px_0()
                                .bg(p.background)
                                .aria_label(format!(
                                    "{}{}",
                                    if delta < 0 { "减少" } else { "增加" },
                                    label
                                ))
                                .child(symbol)
                                .on_click(pick(delta))
                        };
                        row.flex()
                            .h(px(36.))
                            .items_center()
                            .px(px(10.))
                            .child(div().flex_1().min_w_0().truncate().child(label))
                            .child(step("decrease", -1, "−"))
                            .child(
                                div()
                                    .w(px(58.))
                                    .flex()
                                    .justify_center()
                                    .child(field.label(room, self.brightness)),
                            )
                            .child(step("increase", 1, "+"))
                    }
                };
            }
            Pane::Favorites => {
                let it = &room.fav_items[i];
                let selected = it.site == room.station.room.site && it.id == room.station.room.id;
                let label = if it.anchor.trim().is_empty() {
                    it.id.clone()
                } else {
                    it.anchor.clone()
                };
                row = row.child(
                    item("关注")
                        .aria_label(label.clone())
                        .aria_selected(selected)
                        .child(div().min_w_0().flex_1().truncate().child(label))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(p.dim)
                                .child(it.site_label.clone()),
                        ),
                );
            }
            Pane::Chat => {}
        }
        row
    }
}
