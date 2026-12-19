//! 对应 LiveRoomPage.XboxSuperChat_ItemClick。复用抽屉的输入隔离，不改变播放状态。
use super::*;
use crate::room::panel::Choice;
use gpui::{Role, SharedString};

pub(super) struct Reading {
    key: u64,
    user: SharedString,
    text: SharedString,
    scroll: ScrollHandle,
}

fn destination(index: usize, count: usize, key: &str) -> Option<usize> {
    let end = count.checked_sub(1)?;
    Some(match key {
        "home" => 0,
        "end" => end,
        "up" => index.saturating_sub(1).min(end),
        "down" => index.saturating_add(1).min(end),
        _ => index.min(end),
    })
}

fn scroll_line(scroll: &ScrollHandle, up: bool) {
    let offset = scroll.offset().y + px(if up { 80. } else { -80. });
    scroll.set_offset(point(px(0.), offset.clamp(-scroll.max_offset().y, px(0.))));
}

impl PaidList {
    pub(super) fn input(&mut self, key: Key, cx: &mut Context<Self>) -> Option<u64> {
        let paid = &self.panel.read(cx).paid;
        let top = self.scroll.top_item();
        let index = self.cursor.and_then(|id| paid.index(id))?;
        let current = if (top..=self.scroll.bottom_item()).contains(&paid.child_index(index)) {
            index
        } else {
            // 滚轮已把焦点卡片移出视口时，以当前视口起点为准。
            top.saturating_sub(paid.child_index(0))
        };
        let direction = match key {
            Key::Select => return paid.key(current),
            Key::Up => "up",
            Key::Down => "down",
            _ => return None,
        };
        let next = destination(current, paid.len(), direction)?;
        self.cursor = paid.key(next);
        // 保留原有方向键滚动距离，较长或折行的卡片另由 GPUI 最小滚动到可见。
        scroll_line(&self.scroll, key == Key::Up);
        self.scroll.scroll_to_item(paid.child_index(next));
        cx.notify();
        None
    }
}

impl Room {
    pub(in crate::room) fn focus_notice(
        &mut self,
        id: u64,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paid = &self.panel.read(cx).paid;
        let Some(next) = paid
            .index(id)
            .and_then(|index| destination(index, paid.len(), key))
            .and_then(|index| paid.key(index))
        else {
            self.clear_focus(cx);
            return;
        };
        let action = Action::Panel(Choice::Notice(next));
        self.keyboard_focus = Some(action);
        self.panel
            .update(cx, |panel, cx| panel.move_focus(action, window, cx));
        cx.notify();
    }

    pub(in crate::room) fn open_notice(&mut self, key: u64, cx: &mut Context<Self>) {
        // 只在打开时克隆两个 SharedString。阅读期间即使原条目到期，也不替换为别人的内容。
        let Some((user, text)) = self.panel.read(cx).paid.content(key) else {
            return;
        };
        if self.ui.drawer.is_none() {
            self.open_drawer(Page::Notice, 0, cx);
        } else if self.ui.drawer.as_ref().is_some_and(Drawer::chat) {
            println!("drawer=Notice");
        } else {
            return;
        }
        if let Some(drawer) = self.ui.drawer.as_mut() {
            drawer.reading = Some(Reading {
                key,
                user,
                text,
                scroll: ScrollHandle::new(),
            });
            if let Some(list) = &drawer.paid {
                list.update(cx, |v, cx| {
                    v.cursor = Some(key);
                    cx.notify();
                });
            }
        }
        cx.notify();
    }

    pub(super) fn reading_input(
        &mut self,
        key: Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drawer) = self.ui.drawer.as_mut() else {
            return false;
        };
        let Some(reading) = drawer.reading.as_ref() else {
            return false;
        };
        match key {
            Key::Up | Key::Down => scroll_line(&reading.scroll, key == Key::Up),
            Key::Back | Key::Select | Key::Menu | Key::Chat => {
                let id = reading.key;
                drawer.reading = None;
                if drawer.page == Page::Chat {
                    println!("drawer=Chat");
                } else {
                    self.ui.drawer = None;
                    self.gamepad.info.drawer(false, cx);
                    if self.layout(window).side > 0. {
                        self.focus_notice(id, "restore", window, cx);
                    }
                    println!("drawer=Closed");
                }
            }
            _ => {}
        }
        true
    }

    pub(super) fn draw_notice(&self, reading: &Reading, layout: Layout, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let surface = div()
            .id("notice-reader")
            .role(Role::Dialog)
            .aria_label(reading.user.clone())
            .aria_description(reading.text.clone())
            .w(px((layout.width - 24.).clamp(1., 520.)))
            .rounded(px(8.))
            .overflow_hidden()
            .bg(p.surface)
            .border_1()
            .border_color(p.line)
            .child(
                div()
                    .id("notice-content")
                    .max_h(px((layout.height - 92.).clamp(44., 520.)))
                    .overflow_y_scroll()
                    .track_scroll(&reading.scroll)
                    .whitespace_normal()
                    .p(px(20.))
                    .text_size(px(20.))
                    .line_height(px(29.))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .mb(px(10.))
                            .child(reading.user.clone()),
                    )
                    .child(reading.text.clone()),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_end()
                    .border_t_1()
                    .border_color(p.line)
                    .bg(p.background)
                    .px(px(20.))
                    .py(px(12.))
                    .child(
                        button("notice-confirm", "确定", p.selected, p.hover)
                            .w(px(112.))
                            .aria_active_descendant()
                            .border_2()
                            .border_color(p.accent)
                            .child("确定")
                            .on_click(cx.listener(|room, _: &ClickEvent, w, cx| {
                                cx.stop_propagation();
                                room.drawer_input(Key::Back, w, cx);
                            })),
                    ),
            );
        div()
            .absolute()
            .inset_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000066))
            .text_color(p.text)
            .child(surface)
    }
}

#[test]
fn navigation_clamps_and_handles_expiry_without_wrapping() {
    assert_eq!(destination(0, 0, "down"), None);
    assert_eq!(destination(0, 10, "up"), Some(0));
    assert_eq!(destination(8, 10, "down"), Some(9));
    assert_eq!(destination(9, 10, "down"), Some(9));
    assert_eq!(destination(2, 10, "end"), Some(9));
    assert_eq!(destination(9, 10, "home"), Some(0));
    assert_eq!(destination(4, 10, "restore"), Some(4));
}
