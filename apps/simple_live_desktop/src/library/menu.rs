//! HistoryPage / FavoritePage 共用的移除菜单。列表只保留一个菜单，不为每行创建视图。
use super::{Action, Context, Div, Home, Page, Role, Target, Window};
use gpui::{
    ClickEvent, KeyDownEvent, Modifiers, Pixels, Point, anchored, deferred, div, point, prelude::*,
    px,
};

pub(super) struct Flyout {
    target: Target,
    epoch: u64,
    position: Point<Pixels>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key {
    Show,
    Dismiss,
    Remove,
    Consume,
}

fn command(open: bool, key: &str, held: bool, mods: Modifiers) -> Option<Key> {
    if held {
        // 第一次 Enter 可能刚刚移除了当前项，长按不应打开补位的房间。
        return (open || matches!(key, "enter" | "delete" | "f10")).then_some(Key::Consume);
    }
    if open {
        return Some(match key {
            "enter" | "space" | "delete" if mods == Modifiers::default() => Key::Remove,
            "up" | "down" | "left" | "right" => Key::Consume,
            _ => Key::Dismiss,
        });
    }
    (key == "f10"
        && mods
            == Modifiers {
                shift: true,
                ..Default::default()
            })
    .then_some(Key::Show)
}

impl Home {
    pub(crate) fn library_menu_open(&self) -> bool {
        self.favorites.menu.is_some()
    }

    pub(super) fn open_library_menu(
        &mut self,
        target: Target,
        position: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_list || self.loading.busy() || self.offair.is_some() {
            return;
        }
        let Some(index) = self
            .entries
            .library
            .as_ref()
            .and_then(|l| target.index(&self.page, l))
        else {
            return;
        };
        self.navigation.clear();
        self.focus.focus(w, cx);
        self.selected = Some(index);
        self.favorites.menu = Some(Flyout {
            target,
            position,
            epoch: self.catalog.epoch,
        });
        if self.offline {
            println!("library_menu page={} state=open", self.page.key());
        }
        cx.notify();
    }

    pub(crate) fn close_library_menu(&mut self, cx: &mut Context<Self>) {
        if self.favorites.menu.take().is_some() {
            if self.offline {
                println!("library_menu page={} state=closed", self.page.key());
            }
            cx.notify();
        }
    }

    fn remove_from_menu(&mut self, target: &Target, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .favorites
            .menu
            .as_ref()
            .is_some_and(|m| m.epoch == self.catalog.epoch && &m.target == target)
        {
            self.handle(Action::Remove(target.clone()), w, cx);
        }
    }

    pub(crate) fn library_menu_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.page.library() || self.offair.is_some() || !self.focus.is_focused(w) {
            self.close_library_menu(cx);
            return false;
        }
        // 离线回归在同一消息队列里确认按键投递前的焦点，不记录文本和房间信息。
        if self.offline && matches!(event.keystroke.key.as_str(), "delete" | "escape" | "home") {
            println!(
                "library_route page={} navigation={} menu={}",
                self.page.key(),
                self.navigation.focused(),
                self.library_menu_open()
            );
        }
        let Some(key) = command(
            self.library_menu_open(),
            &event.keystroke.key,
            event.is_held,
            event.keystroke.modifiers,
        ) else {
            return false;
        };
        match key {
            Key::Show if self.navigation.focused() => return true,
            Key::Show => {
                let Some(i) = self.selected else { return false };
                let Some((room, _)) = self
                    .entries
                    .library
                    .as_ref()
                    .and_then(|list| list.rows.get(i))
                else {
                    return false;
                };
                let target = Target::new(self.page == Page::History, room);
                if let Some(position) = self.library_anchor(i) {
                    self.open_library_menu(target, position, w, cx);
                }
            }
            Key::Remove => {
                if let Some(menu) = &self.favorites.menu {
                    let target = menu.target.clone();
                    self.remove_from_menu(&target, w, cx);
                }
            }
            Key::Dismiss => self.close_library_menu(cx),
            Key::Consume => {}
        }
        true
    }

    // Delete 和 Shift+F10 使用同一可见性判据。不能删除已经滚出屏幕的旧选择。
    pub(crate) fn library_anchor(&self, i: usize) -> Option<Point<Pixels>> {
        let handle = self.scroll.0.borrow().base_handle.clone();
        let bounds = handle.bounds();
        let columns = self.columns.max(1);
        let step = ((f32::from(bounds.size.width) + 8.) / columns as f32).floor();
        let position = point(
            bounds.left() + px(step * (i % columns) as f32 + 56.),
            bounds.top() + handle.offset().y + px(80. * (i / columns) as f32 + 36.),
        );
        bounds.contains(&position).then_some(position)
    }

    pub(super) fn library_menu(&mut self, cx: &Context<Self>) -> Option<Div> {
        let menu = self.favorites.menu.as_ref()?;
        if menu.epoch != self.catalog.epoch
            || self
                .entries
                .library
                .as_ref()
                .and_then(|l| menu.target.index(&self.page, l))
                .is_none()
        {
            self.favorites.menu = None;
            return None;
        }
        let p = self.palette;
        let target = menu.target.clone();
        let remove = simple_live_fluent::button("remove", "移除", p.hover, p.selected)
            .role(Role::MenuItem)
            .aria_label(if target.history {
                "移除历史记录"
            } else {
                "取消关注"
            })
            .aria_keyshortcuts("Delete")
            .aria_active_descendant()
            .w_full()
            .justify_start()
            .gap(px(10.))
            .child(simple_live_fluent::glyph("\u{e74d}", 16.))
            .child("移除")
            .child(div().flex_1())
            .child(div().text_size(px(12.)).text_color(p.dim).child("Del"))
            .on_click(cx.listener(move |h, e: &ClickEvent, w, cx| {
                cx.stop_propagation();
                if e.click_count() == 1 {
                    h.remove_from_menu(&target, w, cx);
                }
            }));
        let flyout = div()
            .id("library-menu")
            .role(Role::Menu)
            .occlude()
            .w(px(168.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.line)
            .p(px(4.))
            .bg(p.surface)
            .shadow_md()
            .on_mouse_down_out(cx.listener(|h, _, _, cx| {
                h.close_library_menu(cx);
                cx.stop_propagation();
            }))
            .child(remove);
        Some(
            div().absolute().left_0().top_0().child(deferred(
                anchored()
                    .position(menu.position)
                    .snap_to_window_with_margin(px(6.))
                    .child(flyout),
            )),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_keys_do_not_repeat_removal_or_consume_other_shortcuts_while_closed() {
        let none = Modifiers::default();
        let shift = Modifiers {
            shift: true,
            ..none
        };
        assert_eq!(command(false, "f10", false, shift), Some(Key::Show));
        assert_eq!(command(false, "f10", false, none), None);
        for key in ["delete", "enter", "space"] {
            assert_eq!(command(true, key, false, none), Some(Key::Remove));
            assert_eq!(command(true, key, true, none), Some(Key::Consume));
            assert_eq!(command(true, key, false, shift), Some(Key::Dismiss));
            assert_eq!(command(false, key, false, none), None);
        }
        assert_eq!(command(true, "escape", false, none), Some(Key::Dismiss));
        assert_eq!(command(false, "enter", true, none), Some(Key::Consume));
    }
}
