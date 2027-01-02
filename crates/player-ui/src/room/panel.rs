pub(super) mod decoder;
mod face;
mod host;
mod keyword;
mod number;
mod paid;
mod selection;
mod surface;
pub(super) use face::AvatarFrame;
#[cfg(feature = "client")]
pub use surface::opening_surface;
use surface::{panel_stack, tab_pane, tab_strip, tab_text};

use std::{rc::Rc, sync::Arc, time::Instant};

use gpui::{
    ClipboardItem, Context, Div, Entity, EventEmitter, FollowMode, Image, ListAlignment, ListState,
    Render, Role, ScrollHandle, Stateful, StyledText, Window, div, img, list, prelude::*, px, rgba,
};
use player_core::DecoderMode;
use simple_live_danmaku::Message;
use simple_live_fluent::toggle;

use super::{Action, Layout, Room, controls::Palette};
use keyword::Keyword;

const TABS: [&str; 4] = ["互动", "醒目留言", "设置与屏蔽", "关注"];
const SHORT: [&str; 4] = ["互动", "醒目", "设置", "关注"];
const TINY: [&str; 4] = ["聊", "醒", "设", "关"];

#[cfg(feature = "client")]
pub(super) struct RoomSwitcher {
    pub(super) provider: crate::station::FavoritesProvider,
    pub(super) on_switch: crate::station::SwitchRoomCallback,
    pub(super) current_site: String,
    pub(super) current_id: String,
    pub(super) live_only: bool,
    pub(super) items: Vec<crate::station::SwitchRoomItem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Choice {
    Messages,
    Notice(u64),
    Copy,
    Bottom,
    Number(Number, i16),
    Decoder,
    KeepPaid,
    Keyword,
    Apply,
    Clear,
    Remove(usize, u64),
    #[cfg(feature = "client")]
    FavFilter(bool),
    #[cfg(feature = "client")]
    FavRefresh,
    #[cfg(feature = "client")]
    FavSwitch(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Number {
    Size,
    Limit,
}

impl Number {
    fn clamp(self, n: u16) -> u16 {
        match self {
            Self::Size => n.clamp(10, 64),
            Self::Limit => n.clamp(40, simple_live_danmaku::MAX_CHAT as u16),
        }
    }
}

#[test]
fn interaction_number_ranges_keep_a_bounded_chat_list() {
    assert_eq!(Number::Size.clamp(0), 10);
    assert_eq!(Number::Size.clamp(14), 14);
    assert_eq!(Number::Size.clamp(u16::MAX), 64);
    assert_eq!(Number::Limit.clamp(24), 40);
    assert_eq!(Number::Limit.clamp(200), 200);
    assert_eq!(
        usize::from(Number::Limit.clamp(u16::MAX)),
        simple_live_danmaku::MAX_CHAT
    );
}

pub(super) struct Panel {
    pub(super) palette: Palette,
    tab: usize,
    pub(super) focus: Option<Action>,
    logo: Arc<Image>,
    avatar: Option<face::Avatar>,
    pub(super) host_name: gpui::SharedString,
    station: Option<(gpui::SharedString, Arc<Image>)>,
    popularity: Option<host::Heat>,
    pub(super) status: String,
    pub(super) notice: String,
    pub(super) paid: paid::Notices,
    width: u16,
    hls: bool,
    decoder: Option<decoder::Selection>,
    pub(super) decoder_cursor: Option<DecoderMode>,
    messages: Rc<Vec<Message>>,
    #[cfg(feature = "client")]
    intro: Option<Message>,
    list: ListState,
    scroll: ScrollHandle,
    unread: usize,
    selected: Option<u64>,
    range: Option<selection::Drag>,
    drag: Option<selection::Drag>,
    tracking: selection::Tracking,
    font_size: u16,
    pub(super) limit: usize,
    pub(super) draft: Option<Entity<number::Editor>>,
    input: Keyword,
    #[cfg(feature = "client")]
    switcher: Option<RoomSwitcher>,
    #[cfg(feature = "client")]
    fav_scroll: ScrollHandle,
}

impl EventEmitter<Action> for Panel {}

impl Room {
    pub(super) fn build_panel(
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Entity<Panel> {
        let panel = cx.new(|cx| Panel::new(palette, cx));
        cx.subscribe_in(&panel, window, |room, _, action, window, cx| {
            if *action != Action::Panel(Choice::Decoder) {
                room.clear_focus(cx);
            }
            room.menu = false;
            if *action == Action::Panel(Choice::Messages) {
                room.keyboard_focus = Some(*action);
                room.panel.update(cx, |panel, cx| {
                    panel.focus = Some(*action);
                    panel.draft = None;
                    cx.notify();
                });
                room.focus.focus(window, cx);
                if room.is_pattern {
                    room.panel.read(cx).trace_chat_selection("pointer");
                }
                cx.notify();
            } else {
                room.activate(*action, window, cx);
            }
        })
        .detach();
        panel
    }

    pub(super) fn sync_panel(&mut self, layout: Layout, cx: &mut Context<Self>) {
        if layout.side == 0. {
            self.cancel_chat_drag(cx);
            if matches!(self.keyboard_focus, Some(Action::Panel(_))) {
                self.clear_focus(cx);
            }
            return;
        }
        let width = layout.card_width().round() as u16;
        let decoder = self.decoder_selection();
        let panel = self.panel.read(cx);
        let hls = self.live.as_ref().is_some_and(|live| live.is_hls());
        if (panel.width, panel.decoder, panel.hls) != (width, decoder, hls) {
            self.panel.update(cx, |p, cx| {
                p.width = width;
                p.decoder = decoder;
                p.hls = hls;
                cx.notify();
            });
        }
        #[cfg(feature = "client")]
        if self.station.is_some()
            && (!self.visible || self.occluded() || !self.panel.read(cx).chat_tab())
        {
            return;
        }
        let generation = self.session.generation();
        if !self.ui.chat_due(generation) {
            return;
        }
        if !self.enabled {
            self.comments
                .advance_chat(self.session.position(), generation);
        }
        self.sync_chat(true, cx);
    }

    pub(super) fn sync_chat_limit(&mut self, cx: &Context<Self>) {
        let limit = self.panel.read(cx).limit;
        self.comments.set_chat_limit(limit);
        #[cfg(feature = "client")]
        if let Some(h) = self.station.as_mut().and_then(|p| p.history.as_mut()) {
            h.trim(limit, self.comments.chat_len());
        }
        self.ui.chat_revision = None;
    }

    /// 暂停后恢复前也要接住最后一批消息，只更新列表数据，不额外请求重绘。
    pub(super) fn sync_chat(&mut self, notify: bool, cx: &mut Context<Self>) {
        let generation = self.session.generation();
        self.ui.chat_at = Some(Instant::now());
        let stamp = (generation, self.comments.chat_revision());
        if self.ui.chat_revision != Some(stamp) {
            self.ui.chat_revision = Some(stamp);
            let mut messages = self.comments.chat();
            messages.retain(|m| m.generation == generation);
            #[cfg(feature = "client")]
            self.merge_station_chat(&mut messages, cx);
            self.panel.update(cx, |p, cx| {
                p.update_chat(messages);
                if notify && p.tab == 0 {
                    cx.notify();
                }
            });
        }
    }
}

fn retained_rows(previous: &[Message], next: &[Message]) -> (usize, usize) {
    let Some(first) = next.first() else {
        return (previous.len(), 0);
    };
    let head = previous
        .iter()
        .position(|m| m.id == first.id)
        .unwrap_or(previous.len());
    let retained = previous[head..]
        .iter()
        .zip(next)
        .take_while(|(a, b)| a == b)
        .count();
    (head, retained)
}

fn line(message: &Message) -> (String, usize) {
    let names = [
        "小满",
        "云朵",
        "松间月",
        "阿北",
        "橘子汽水",
        "青禾",
        "一颗柠檬",
        "夏至",
    ];
    let mut text = format!(
        "{}：",
        message
            .user
            .as_deref()
            .unwrap_or(names[message.id as usize % names.len()])
    );
    let end = text.len();
    text.push_str(&message.text);
    (text, end)
}

impl Panel {
    #[cfg(feature = "client")]
    pub(super) fn chat_tab(&self) -> bool {
        self.tab == 0
    }

    fn new(palette: Palette, cx: &Context<Self>) -> Self {
        // KeepLastItemInView 只控制追随新消息。未满一屏时仍从页签下方开始排版。
        let list = ListState::new(0, ListAlignment::Top, px(60.));
        list.set_follow_mode(FollowMode::Tail);
        cx.on_release(|p, cx| {
            if let Some(image) = p.avatar.take() {
                cx.drop_image(image.image, None);
            }
        })
        .detach();
        let owner = cx.weak_entity();
        list.set_scroll_handler(move |event, _, cx| {
            let _ = owner.update(cx, |panel, cx| {
                // 端点只记录消息位置，虚拟行卸载时无需丢弃拖动锚点。
                if event.is_following_tail && panel.unread > 0 {
                    panel.unread = 0;
                    cx.notify();
                }
            });
        });
        Self {
            palette,
            tab: 0,
            focus: None,
            avatar: None,
            logo: simple_live_fluent::caption::app_icon(),
            width: (super::DEFAULT_SIDEBAR - 2. * super::SIDE_INSET) as u16,
            host_name: "Simple Live · 测试直播间".into(),
            station: None,
            popularity: None,
            status: "模拟互动".into(),
            notice: String::new(),
            paid: Default::default(),
            decoder: None,
            decoder_cursor: None,
            hls: false,
            messages: Rc::default(),
            #[cfg(feature = "client")]
            intro: None,
            list,
            scroll: ScrollHandle::new(),
            unread: 0,
            selected: None,
            range: None,
            drag: None,
            tracking: Default::default(),
            font_size: 14,
            limit: 200,
            draft: None,
            input: Keyword::new(cx.focus_handle()),
            #[cfg(feature = "client")]
            switcher: None,
            #[cfg(feature = "client")]
            fav_scroll: ScrollHandle::new(),
        }
    }

    fn update_chat(&mut self, mut messages: Vec<Message>) {
        #[cfg(feature = "client")]
        history::prepend_intro(&mut self.intro, &mut messages, self.limit);
        let remove = messages.len().saturating_sub(self.limit);
        messages.drain(..remove);
        let same_room = self
            .messages
            .last()
            .zip(messages.last())
            .is_some_and(|(old, new)| old.generation == new.generation);
        if !same_room {
            self.selected = None;
            self.range = None;
            self.stop_drag();
            self.unread = 0;
            self.list.reset(messages.len());
            self.list.set_follow_mode(FollowMode::Tail);
        } else {
            // 删除最早消息后保留相同条目的测量结果与滚动锚点，仅追加新尾部。
            if self.drag.is_some() {
                self.freeze_drag_view();
            }
            let (head, retained) = retained_rows(&self.messages, &messages);
            self.list.splice(0..head, 0);
            self.list.splice(
                retained..self.messages.len() - head,
                messages.len() - retained,
            );
            if !self.list.is_following_tail() {
                self.unread = (self.unread + messages.len() - retained).min(self.limit);
            }
            self.retain_selection(head, &messages[..retained]);
        }
        self.messages = Rc::new(messages);
    }

    pub(super) fn trace_chat_selection(&self, source: &str) {
        if let Some((index, message)) = self
            .messages
            .iter()
            .enumerate()
            .find(|(_, m)| Some(m.id) == self.selected)
        {
            let text = self
                .range
                .and_then(|_| self.selected_text())
                .unwrap_or_default();
            println!(
                "chat_selection={source} index={index} bytes={} total={} following={}",
                text.len(),
                line(message).0.len(),
                self.list.is_following_tail()
            );
            if let Some(span) = self.range {
                span.trace(&self.messages, &text);
            }
        }
    }

    pub(super) fn has_selection(&self) -> bool {
        self.tab == 0 && self.selected.is_some()
    }

    pub(super) fn navigate(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(last) = self.messages.len().checked_sub(1) else {
            return;
        };
        let current = self
            .messages
            .iter()
            .position(|m| Some(m.id) == self.selected)
            .unwrap_or(last);
        let next = match key {
            "up" => current.saturating_sub(1),
            "down" => (current + 1).min(last),
            "home" => 0,
            _ => last,
        };
        self.stop_drag();
        self.range = None;
        self.selected = Some(self.messages[next].id);
        if next == last {
            self.unread = 0;
            self.list.set_follow_mode(FollowMode::Tail);
        } else {
            self.list.pause_following_tail();
            self.list.scroll_to_reveal_item(next);
        }
        cx.notify();
    }

    #[cfg(feature = "client")]
    pub(super) fn tick_paid(&mut self, sidebar: bool, drawer: bool, cx: &mut Context<Self>) {
        let shown = drawer || (sidebar && self.tab == 1);
        let changed = self.paid.advance(shown);
        self.paid.tick_avatars(shown, cx);
        if changed && (sidebar || drawer) {
            cx.notify();
        }
    }

    #[cfg(feature = "client")]
    pub(super) fn attach_switcher(
        &mut self,
        provider: crate::station::FavoritesProvider,
        on_switch: crate::station::SwitchRoomCallback,
        current_site: String,
        current_id: String,
    ) {
        self.switcher = Some(RoomSwitcher {
            provider,
            on_switch,
            current_site,
            current_id,
            live_only: true,
            items: Vec::new(),
        });
    }

    #[cfg(feature = "client")]
    fn refresh_switcher(&mut self) {
        if let Some(sw) = &mut self.switcher {
            sw.items = (sw.provider)();
        }
    }

    #[cfg(feature = "client")]
    fn tab_count(&self) -> usize {
        if self.switcher.is_some() { 4 } else { 3 }
    }

    #[cfg(not(feature = "client"))]
    fn tab_count(&self) -> usize {
        3
    }

    pub(super) fn switch_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tab_count() {
            return;
        }
        self.decoder_cursor = None;
        self.stop_drag();
        self.tab = index;
        #[cfg(feature = "client")]
        if index == 3 {
            self.refresh_switcher();
        }
        cx.notify();
    }

    pub(super) fn actions(&self, out: &mut Vec<Action>) {
        out.extend((0..self.tab_count()).map(Action::Tab));
        if self.tab == 0 {
            if !self.messages.is_empty() {
                out.push(Action::Panel(Choice::Messages));
            }
            if self.unread > 0 {
                out.push(Action::Panel(Choice::Bottom));
            }
            if self.has_selection() {
                out.push(Action::Panel(Choice::Copy));
            }
        }
        if self.tab == 1
            && let Some(key) = self.notice_focus().or_else(|| self.paid.key(0))
        {
            // 整个留言列表占用一个 Tab 位置，列表内用方向键逐条移动。
            out.push(Action::Panel(Choice::Notice(key)));
        }
        if self.tab == 2 {
            if self.decoder.is_some() {
                out.push(Action::Panel(Choice::Decoder));
            }
            if self.paid.enabled {
                out.push(Action::Panel(Choice::KeepPaid));
            }
            out.extend(
                [
                    Choice::Number(Number::Size, 0),
                    Choice::Number(Number::Limit, 0),
                    Choice::Keyword,
                    Choice::Apply,
                    Choice::Clear,
                ]
                .map(Action::Panel),
            );
            out.extend(
                (0..self.input.active.len())
                    .map(|i| Action::Panel(Choice::Remove(i, self.input.revision))),
            );
        }
    }

    fn notice_focus(&self) -> Option<u64> {
        if let Some(Action::Panel(Choice::Notice(key))) = self.focus
            && self.paid.index(key).is_some()
        {
            Some(key)
        } else {
            None
        }
    }

    pub(super) fn move_focus(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.decoder_cursor = None;
        self.stop_drag();
        if let Action::Panel(Choice::Notice(key)) = action
            && let Some(i) = self.paid.index(key)
        {
            self.paid.scroll.scroll_to_item(self.paid.child_index(i));
        }
        if action == Action::Panel(Choice::Messages) && !self.messages.is_empty() {
            let i = self
                .messages
                .iter()
                .position(|m| Some(m.id) == self.selected)
                .unwrap_or_else(|| {
                    if self.list.is_following_tail() {
                        self.messages.len() - 1
                    } else {
                        self.list
                            .logical_scroll_top()
                            .item_ix
                            .min(self.messages.len() - 1)
                    }
                });
            self.selected = Some(self.messages[i].id);
            if !self.list.is_following_tail() || i + 1 < self.messages.len() {
                self.list.pause_following_tail();
                self.list.scroll_to_reveal_item(i);
            }
        }
        if let Action::Panel(choice) = action
            && self.tab == 2
        {
            let first = usize::from(self.decoder.is_some()) + usize::from(self.paid.enabled);
            let index = match choice {
                Choice::Decoder => 0,
                Choice::KeepPaid => usize::from(self.decoder.is_some()),
                Choice::Number(field, _) => {
                    self.edit_number(field, 0, window, cx);
                    first + usize::from(field == Number::Limit)
                }
                Choice::Keyword => first + 3,
                Choice::Remove(i, _) => first + 5 + usize::from(self.input.hint.is_some()) + i,
                _ => first + 4,
            };
            self.scroll.scroll_to_item(index);
        }
        self.focus = matches!(action, Action::Tab(_) | Action::Panel(_)).then_some(action);
        cx.notify();
    }

    fn number(&self, field: Number) -> u16 {
        match field {
            Number::Size => self.font_size,
            Number::Limit => self.limit as u16,
        }
    }

    fn apply_number(&mut self, field: Number, draft: &str, step: i16, cx: &mut Context<Self>) {
        let old = self.number(field);
        let value = field.next(old, draft, step);
        if old != value {
            match field {
                Number::Size => {
                    self.font_size = value;
                    self.list.remeasure_items(0..self.messages.len());
                }
                Number::Limit => {
                    self.limit = usize::from(value);
                    self.update_chat(self.messages.as_ref().clone());
                }
            }
        }
        cx.notify();
    }

    pub(super) fn choose(
        &mut self,
        action: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Vec<String>> {
        let mut filter = None;
        match action {
            Choice::Messages | Choice::Notice(_) => {}
            Choice::Copy => {
                if let Some(text) = self.selected_text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            Choice::Bottom => {
                self.stop_drag();
                self.unread = 0;
                self.list.set_follow_mode(FollowMode::Tail);
            }
            #[cfg(feature = "client")]
            Choice::FavFilter(live_only) => {
                if let Some(sw) = &mut self.switcher {
                    sw.live_only = live_only;
                }
            }
            #[cfg(feature = "client")]
            Choice::FavRefresh => {
                self.refresh_switcher();
            }
            #[cfg(feature = "client")]
            Choice::FavSwitch(index) => {
                if let Some(sw) = &self.switcher
                    && let Some(item) = sw
                        .items
                        .iter()
                        .filter(|it| !sw.live_only || it.live == Some(true))
                        .nth(index)
                    && (item.site != sw.current_site || item.id != sw.current_id)
                {
                    (sw.on_switch)(item.site.clone(), item.id.clone());
                }
            }
            Choice::Number(field, step) => {
                self.edit_number(field, step, window, cx);
                if step == 0 {
                    window.request_virtual_keyboard();
                }
                self.focus = Some(Action::Panel(Choice::Number(field, 0)));
            }
            Choice::Keyword => {
                self.input.field.focus.focus(window, cx);
                self.focus = Some(Action::Panel(Choice::Keyword));
            }
            Choice::Apply | Choice::Clear | Choice::Remove(..) => {
                filter = self.input.change(action);
                window.notify_text_input_changed(&self.input.field.focus);
            }
            Choice::KeepPaid => self.paid.toggle(),
            Choice::Decoder => {}
        }
        cx.notify();
        filter
    }

    fn button(&self, action: Action, name: &'static str, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        div()
            .id(name)
            .role(Role::Button)
            .aria_label(name)
            .border_2()
            .border_color(rgba(0))
            .rounded(px(4.))
            .cursor_pointer()
            .min_h(px(32.))
            .px(px(4.))
            .flex()
            .items_center()
            .justify_center()
            .hover(|s| s.bg(p.hover))
            .active(|s| s.bg(p.selected))
            .when(
                self.focus == Some(action)
                    && !(action == Action::Panel(Choice::Decoder) && self.decoder_cursor.is_some()),
                |el| el.aria_active_descendant().border_color(p.accent),
            )
            .on_click(cx.listener(move |_: &mut Panel, _, _, cx| {
                cx.stop_propagation();
                cx.emit(action);
            }))
    }

    fn tabs(&self, cx: &Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let padding = match self.width {
            ..=139 => 4.,
            140..=239 => 5.,
            240..=281 if self.paid.len() > 0 => 4.,
            _ => 10.,
        };
        tab_strip()
            .id("room-tabs")
            .role(Role::TabList)
            .aria_label("直播间")
            .children(
                TABS.iter()
                    .take(self.tab_count())
                    .enumerate()
                    .map(|(i, &name)| {
                        let selected = self.tab == i;
                        // 控件 ID 不随计数变化，窄栏仍向辅助功能提供全称及实时条数。
                        let label = if i == 1 {
                            self.paid.heading()
                        } else {
                            name.into()
                        };
                        self.button(Action::Tab(i), name, cx)
                            .role(Role::Tab)
                            .aria_label(label.clone())
                            .aria_selected(selected)
                            .px(px(padding))
                            .h(px(42.))
                            .child(tab_text(
                                p,
                                if self.width < 140 {
                                    TINY[i].into()
                                } else if self.width < 240 {
                                    SHORT[i].into()
                                } else {
                                    label
                                },
                                selected,
                            ))
                    }),
            )
    }

    fn chat(&self, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let selected = self.selected;
        let owner = cx.weak_entity();
        let chat = list(self.list.clone(), move |i, _, cx| {
            let Some(panel) = owner.upgrade() else {
                return div().into_any_element();
            };
            let view = panel.read(cx);
            let Some(message) = view.messages.get(i) else {
                return div().into_any_element();
            };
            view.chat_row(i, message, owner.clone())
        })
        .flex_1()
        .min_h_0()
        .w_full();
        div()
            .size_full()
            .flex()
            .flex_col()
            // 左键按下时 Room 会清除键盘焦点。焦点框不能改变布局，否则同一坐标
            // 在按下和释放时会命中不同的 Unicode 字符，甚至令窄栏消息重新换行。
            .border_2()
            .border_color(rgba(0))
            .when(self.focus == Some(Action::Panel(Choice::Messages)), |s| {
                s.border_color(p.accent)
            })
            .when(
                !matches!(self.status.as_str(), "模拟互动" | "实时互动" | ""),
                |el| {
                    el.child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.dim)
                            .px(px(8.))
                            .py(px(4.))
                            .child(self.status.clone()),
                    )
                },
            )
            .child(chat)
            .child(self.track_drag(cx))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|panel, _, _, cx| {
                    panel.finish_selection(None, cx);
                }),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|panel, _, _, cx| {
                    panel.finish_selection(None, cx);
                }),
            )
            .when(self.unread > 0, |el| {
                el.child(
                    self.button(Action::Panel(Choice::Bottom), "回到底部", cx)
                        .bg(p.selected)
                        .text_color(p.accent)
                        .child(format!("↓ {} 条新消息", self.unread)),
                )
            })
            .when(selected.is_some(), |el| {
                el.child(
                    self.button(Action::Panel(Choice::Copy), "复制消息", cx)
                        .text_color(p.accent)
                        .child("复制消息"),
                )
            })
    }

    fn settings(&self, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let note = |text| {
            div()
                .px(px(6.))
                .py(px(5.))
                .text_size(px(12.))
                .text_color(p.dim)
                .child(text)
        };
        div()
            .id("preferences")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p(px(5.))
            .when_some(self.decoder, |pane, info| {
                pane.child(self.decoder_box(info, cx))
            })
            .map(|pane| {
                if self.paid.enabled {
                    let keep = !self.paid.expire;
                    pane.child(
                        self.button(Action::Panel(Choice::KeepPaid), "保留醒目留言", cx)
                            .w_full()
                            .flex_wrap()
                            .justify_between()
                            .gap(px(4.))
                            .aria_label(if keep {
                                "保留醒目留言 开"
                            } else {
                                "保留醒目留言 关"
                            })
                            .child("保留醒目留言")
                            .child(toggle(keep, p.accent, p.text)),
                    )
                } else {
                    pane
                }
            })
            .child(self.number_box(Number::Size, cx))
            .child(self.number_box(Number::Limit, cx))
            .child(
                div()
                    .mt(px(10.))
                    .border_t_1()
                    .border_color(p.line)
                    .pt(px(10.))
                    .px(px(6.))
                    .child(format!(
                        "屏蔽关键字  {}/{}",
                        self.input.active.len(),
                        simple_live_danmaku::MAX_KEYWORDS
                    )),
            )
            .child(self.keyword_field(window, cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .mt(px(4.))
                    .child(
                        self.button(Action::Panel(Choice::Apply), "添加屏蔽词", cx)
                            .flex_grow_1()
                            .text_color(p.accent)
                            .bg(p.selected)
                            .child("添加"),
                    )
                    .child(
                        self.button(Action::Panel(Choice::Clear), "清空全部屏蔽词", cx)
                            .flex_grow_1()
                            .child("全部清除"),
                    ),
            )
            .when_some(self.input.hint, |el, hint| el.child(note(hint)))
            .children(self.input.active.iter().enumerate().map(|(i, word)| {
                self.button(
                    Action::Panel(Choice::Remove(i, self.input.revision)),
                    "移除屏蔽词",
                    cx,
                )
                .id(("remove-keyword", i))
                .aria_label(format!("移除屏蔽词 {word}"))
                .w_full()
                .justify_between()
                .child(div().min_w_0().truncate().child(word.clone()))
                .child(div().flex_shrink_0().text_color(p.dim).child("移除"))
            }))
    }

    #[cfg(feature = "client")]
    fn favorites_tab(&self, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let Some(sw) = &self.switcher else {
            return div();
        };
        let live_only = sw.live_only;
        let chip = |label: &'static str, active: bool, choice: Choice| {
            self.button(Action::Panel(choice), label, cx)
                .px(px(10.))
                .h(px(28.))
                .rounded(px(14.))
                .border_1()
                .border_color(if active { p.accent } else { p.line })
                .bg(if active { p.selected } else { p.surface })
                .text_size(px(12.))
                .text_color(if active { p.accent } else { p.text })
                .child(label)
        };
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .py(px(8.))
            .border_b_1()
            .border_color(p.line)
            .child(chip("直播中", live_only, Choice::FavFilter(true)))
            .child(chip("全部", !live_only, Choice::FavFilter(false)))
            .child(div().flex_1())
            .child(
                self.button(Action::Panel(Choice::FavRefresh), "刷新", cx)
                    .px(px(8.))
                    .h(px(28.))
                    .text_size(px(12.))
                    .text_color(p.dim)
                    .child("刷新"),
            );
        let filtered: Vec<_> = sw
            .items
            .iter()
            .filter(|it| !live_only || it.live == Some(true))
            .collect();
        let mut body = div()
            .id("room-favorites-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.fav_scroll)
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(6.));
        if filtered.is_empty() {
            body = body.child(div().p(px(16.)).text_size(px(12.)).text_color(p.dim).child(
                if sw.items.is_empty() {
                    "还没有关注的主播"
                } else {
                    "暂无开播的关注，可切换到「全部」"
                },
            ));
        } else {
            for (idx, item) in filtered.iter().enumerate() {
                let current = item.site == sw.current_site && item.id == sw.current_id;
                let name = if item.anchor.trim().is_empty() {
                    item.id.clone()
                } else {
                    item.anchor.clone()
                };
                let subtitle = if current {
                    format!("{} · 正在观看", item.site_label)
                } else if item.live == Some(true) {
                    format!("{} · 直播中", item.site_label)
                } else if item.live == Some(false) {
                    format!("{} · 未开播", item.site_label)
                } else {
                    item.site_label.clone()
                };
                body = body.child(
                    div()
                        .id(("room-fav", idx))
                        .w_full()
                        .p(px(8.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(if current { p.accent } else { p.line })
                        .bg(if current { p.selected } else { p.surface })
                        .cursor_pointer()
                        .hover(move |s| s.border_color(p.accent).bg(p.hover))
                        .on_click(cx.listener(move |_, _: &gpui::ClickEvent, _, cx| {
                            cx.stop_propagation();
                            cx.emit(Action::Panel(Choice::FavSwitch(idx)));
                        }))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().truncate().text_size(px(13.)).child(name))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(if item.live == Some(true) {
                                    p.accent
                                } else {
                                    p.dim
                                })
                                .child(subtitle),
                        ),
                );
            }
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .child(body)
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let mut frame = AvatarFrame::new(window, cx.reduce_motion());
        panel_stack(p)
            .child(self.host(&mut frame))
            .when(!self.notice.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(px(12.))
                        .px(px(8.))
                        .text_color(p.accent)
                        .child(self.notice.clone()),
                )
            })
            .child(
                tab_pane(p).child(self.tabs(cx)).child(
                    div()
                        .id("room-pane")
                        .role(Role::TabPanel)
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .child(match self.tab {
                            0 => self.chat(cx).into_any_element(),
                            1 => self
                                .paid
                                .list(p, cx.weak_entity(), self.notice_focus(), &mut frame)
                                .track_scroll(&self.paid.scroll)
                                .into_any_element(),
                            #[cfg(feature = "client")]
                            3 => self.favorites_tab(cx).into_any_element(),
                            _ => self.settings(window, cx).into_any_element(),
                        }),
                ),
            )
    }
}

#[cfg(feature = "client")]
pub(super) mod history;
