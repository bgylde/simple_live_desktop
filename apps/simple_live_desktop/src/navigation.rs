//! 导航栏、平台页签、列表之间共享键盘与手柄焦点。列表内仍由虚拟列表管理选中位置。
mod pane;
use super::*;
use actions::Action;
use gpui::{KeyDownEvent, Pixels, ScrollHandle};
#[cfg(windows)]
use gpui::{Keystroke, Task};
pub(crate) use pane::{Pane, TopBar};
#[cfg(windows)]
use player_ui::GamepadButton;

pub(super) const PAGES: [Page; 6] = [
    Page::Home,
    Page::Categories,
    Page::Favorites,
    Page::History,
    Page::Sync,
    Page::Settings,
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Remote(remote::Command),
    Transfer(exchange::Operation),
    Favorites(library::Command),
    FavoriteHelp,
    FavoriteRefresh,
}
impl Item {
    fn from_action(action: &Action) -> Option<Self> {
        match action {
            Action::Remote(c) => Some(Self::Remote(*c)),
            Action::Transfer(c) => Some(Self::Transfer(*c)),
            Action::Favorites(c) => Some(Self::Favorites(*c)),
            Action::FavoriteHelp => Some(Self::FavoriteHelp),
            Action::FavoriteRefresh => Some(Self::FavoriteRefresh),
            _ => None,
        }
    }
    fn action(self) -> Action {
        match self {
            Self::Remote(c) => Action::Remote(c),
            Self::Transfer(c) => Action::Transfer(c),
            Self::Favorites(c) => Action::Favorites(c),
            Self::FavoriteHelp => Action::FavoriteHelp,
            Self::FavoriteRefresh => Action::FavoriteRefresh,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Tool(Item),
    Page(usize),
    Platform(usize),
    Refresh,
}

#[derive(Default)]
pub(super) struct Navigation {
    focus: Option<Target>,
    // 鼠标展开浮层后接管键盘输入，只有用方向键、Tab 或手柄选中时才画焦点环。
    pub(super) implicit: bool,
    // 以可见按钮的语义命令为键，异步刷新时不能将旧索引指向新的确认/上传按钮。
    commands: std::cell::RefCell<Vec<Item>>,
    pub(super) sync_scroll: ScrollHandle,
    sync_buttons: std::cell::RefCell<Vec<ScrollHandle>>,
    drawn_y: Option<Pixels>,
    #[cfg(windows)]
    pad: Option<Task<()>>,
}

fn cycle(index: usize, back: bool, count: usize) -> usize {
    if back {
        (index + count - 1) % count
    } else {
        (index + 1) % count
    }
}

impl Navigation {
    pub(super) fn begin_commands(&mut self) {
        self.commands.get_mut().clear();
        self.drawn_y = None;
    }
    pub(super) fn record_command(&self, action: &Action) {
        if let Some(item) = Item::from_action(action) {
            self.commands.borrow_mut().push(item);
        }
    }
    // GPUI 在 prepaint 为 track_scroll 更新实际 bounds，即使按钮自身不允许滚动。
    // 句柄仅按本帧登记的命令序号复用，异步增删命令时仍按语义找焦点。
    pub(super) fn sync_button_handle(&self, action: &Action) -> Option<ScrollHandle> {
        let item = Item::from_action(action)?;
        let index = self.commands.borrow().iter().position(|v| *v == item)?;
        let mut handles = self.sync_buttons.borrow_mut();
        if index >= handles.len() {
            handles.resize_with(index + 1, ScrollHandle::new);
        }
        Some(handles[index].clone())
    }

    pub(crate) fn sync_offset(&self) -> i32 {
        (-f32::from(self.sync_scroll.offset().y)).max(0.).round() as i32
    }

    fn reveal_sync(&mut self, item: Item) {
        let Some(index) = self.commands.borrow().iter().position(|v| *v == item) else {
            return;
        };
        let handles = self.sync_buttons.borrow();
        let Some(handle) = handles.get(index) else {
            return;
        };
        let view = self.sync_scroll.bounds();
        let button = handle.bounds();
        if button.size.height <= px(0.) || view.size.height <= px(0.) {
            return;
        }
        let mut offset = self.sync_scroll.offset();
        // 一帧内连按多次时，按钮位置仍是上一次布局的坐标。
        let top = button.top() - view.top() - *self.drawn_y.get_or_insert(offset.y);
        offset.y = reveal_axis(offset.y, top, button.size.height, view.size.height)
            .clamp(-self.sync_scroll.max_offset().y, px(0.));
        self.sync_scroll.set_offset(offset);
    }
    pub(super) fn finish_commands(&mut self) {
        if let Some(Target::Tool(item)) = self.focus
            && !self.commands.get_mut().contains(&item)
        {
            self.clear();
        }
    }
    /// 关注页从列表到导航、工具栏再回到列表。按当前显示的命令移动，
    /// 状态查询完成或打开导入预览时不能把焦点交给同一位置的另一条命令。
    fn favorite_tab(&self, back: bool, page: usize) -> Option<Target> {
        let items = self.commands.borrow();
        let index = match self.focus {
            Some(Target::Page(_)) => 1,
            Some(Target::Tool(item)) => items.iter().position(|v| *v == item).map_or(0, |i| i + 2),
            _ => 0,
        };
        match cycle(index, back, items.len() + 2) {
            0 => None,
            1 => Some(Target::Page(page)),
            i => Some(Target::Tool(items[i - 2])),
        }
    }

    fn next_sync(&self, back: bool, page: usize) -> Target {
        let rail = Target::Page(page);
        let items = self.commands.borrow();
        let start = match self.focus {
            Some(Target::Tool(item)) => items.iter().position(|v| *v == item),
            Some(Target::Page(_)) => None,
            _ if !back => return rail,
            _ => None,
        };
        let i = cycle(start.unwrap_or(items.len()), back, items.len() + 1);
        items.get(i).copied().map_or(rail, Target::Tool)
    }
    pub(super) fn matches(&self, action: &Action) -> bool {
        match (self.focus, action) {
            (Some(Target::Page(i)), Action::Page(p)) => PAGES[i] == *p,
            (Some(Target::Platform(i)), Action::Site(j)) => i == *j,
            (Some(Target::Refresh), Action::Refresh) => true,
            (Some(Target::Tool(item)), a) => Item::from_action(a) == Some(item),
            _ => false,
        }
    }

    pub(crate) fn tool_focus(&self) -> usize {
        let Some(Target::Tool(item)) = self.focus else {
            return 0;
        };
        self.commands
            .borrow()
            .iter()
            .position(|x| *x == item)
            .map_or(0, |i| i + 1)
    }

    pub(crate) fn page_focus(&self) -> usize {
        if let Some(Target::Page(i)) = self.focus {
            i + 1
        } else {
            0
        }
    }

    pub(super) fn focused(&self) -> bool {
        self.focus.is_some()
    }
    pub(super) fn clear(&mut self) {
        self.focus = None;
        self.implicit = false;
    }
}

fn reveal_axis(offset: Pixels, top: Pixels, height: Pixels, viewport: Pixels) -> Pixels {
    if height >= viewport || top + offset < px(0.) {
        -top
    } else if top + height + offset > viewport {
        viewport - top - height
    } else {
        offset
    }
}

impl Home {
    #[cfg(target_os = "macos")]
    pub(super) fn sync_pad(&mut self, _: &Window, _: &Context<Self>) {}

    #[cfg(windows)]
    pub(super) fn sync_pad(&mut self, w: &Window, cx: &Context<Self>) {
        // 嵌入播放与主窗共用 HWND，始终只有当前页面负责手柄。
        if !self.prefs.gamepad || self.player.is_some() || !w.is_window_active() || !w.is_visible()
        {
            self.navigation.pad = None;
        } else if self.navigation.pad.is_none() {
            self.navigation.pad = player_ui::watch_gamepad(w, cx, Self::pad_input);
        }
    }

    #[cfg(windows)]
    fn pad_input(&mut self, button: GamepadButton, w: &mut Window, cx: &mut Context<Self>) {
        use GamepadButton::*;
        if !self.prefs.gamepad
            || self.player.is_some()
            || self.editing_list
            || self.input.composing()
        {
            return;
        }
        if self.opening.is_some() {
            match button {
                B => self.handle(Action::Back, w, cx),
                A => self.retry_opening(cx),
                _ => {}
            }
            return;
        }
        let editing = self.input.focus.is_focused(w);
        if editing && !matches!(button, A | B) {
            return;
        }
        if self.offair.is_none()
            && !editing
            && self.options.is_none()
            && !self.library_menu_open()
            && !self.pane(w).overlay
        {
            match button {
                Menu => return self.handle(Action::Page(Page::Settings), w, cx),
                Y => {
                    self.handle(Action::Search, w, cx);
                    w.request_virtual_keyboard();
                    return;
                }
                LeftShoulder | RightShoulder if self.page.has_platforms() => {
                    return self.switch_platform(button == LeftShoulder, w, cx);
                }
                X if !self.page.local() || self.page.library() => {
                    return self.handle(Action::Refresh, w, cx);
                }
                LeftTrigger | RightTrigger => {
                    let page = cycle(self.nav_index(), button == LeftTrigger, PAGES.len());
                    return self.handle(Action::Page(PAGES[page].clone()), w, cx);
                }
                Up if !self.navigation.focused() && self.first_category_row() => {
                    return self.handle(Action::Groups(None), w, cx);
                }
                Left if !self.prefs.top_nav
                    && !self.page.detail()
                    && self.navigation.focus.is_none()
                    && self.group_cursor().is_none()
                    && (!self.page.local() || self.page.library())
                    && self.at_left_edge() =>
                {
                    return self.select_navigation(Some(Target::Page(self.nav_index())), cx);
                }
                Up if self.navigation.focus.is_none()
                    && self.page.has_platforms()
                    && self.group_cursor().is_none()
                    && self
                        .selected
                        .is_none_or(|i| self.page != Page::Categories && i < self.columns) =>
                {
                    return self.select_navigation(Some(Target::Platform(self.prefs.site)), cx);
                }
                _ => {}
            }
        }
        let key = match button {
            A => "enter",
            B => "escape",
            Left => "left",
            Right => "right",
            Up => "up",
            Down => "down",
            _ => return,
        };
        let Ok(keystroke) = Keystroke::parse(key) else {
            return;
        };
        let event = KeyDownEvent {
            keystroke,
            is_held: false,
            prefer_character_input: false,
        };
        if self.offair.is_some() {
            self.offair_key(&event, w, cx);
        } else {
            self.key(&event, w, cx);
        }
    }

    pub(super) fn switch_platform(&mut self, back: bool, w: &mut Window, cx: &mut Context<Self>) {
        let index = cycle(self.prefs.site, back, SITES.len());
        self.handle(Action::Site(index), w, cx);
    }

    fn nav_index(&self) -> usize {
        PAGES
            .iter()
            .position(|page| page.key() == self.page.key())
            .unwrap_or_default()
    }

    fn select_navigation(&mut self, focus: Option<Target>, cx: &mut Context<Self>) {
        if self.page == Page::Sync
            && let Some(Target::Tool(item)) = focus
        {
            self.navigation.reveal_sync(item);
        }
        self.navigation.implicit = false;
        self.navigation.focus = focus;
        if focus.is_none()
            && self
                .selected
                .is_none_or(|i| self.page.library() && !self.catalog.visible(&self.scroll, i))
            && self.group_cursor().is_none()
            && self.entries.len() > 0
        {
            self.cursor("right", cx);
        }
        cx.notify();
    }

    // 独立页没有主导航。分区只有网格和刷新，搜索额外保留输入框和平台页签。
    fn detail_tab(&mut self, editing: bool, reverse: bool, w: &mut Window, cx: &mut Context<Self>) {
        let search = matches!(self.page, Page::Search(_));
        let platform = Some(Target::Platform(self.prefs.site));
        let refresh = (!self.loading.busy()).then_some(Target::Refresh);
        if editing {
            if self.expanded {
                self.close_pane();
            }
            self.focus.focus(w, cx);
            self.select_navigation(if search && !reverse { platform } else { None }, cx);
            return;
        }
        match (self.navigation.focus, reverse) {
            (None, false) | (Some(Target::Platform(_)), true) if search => {
                self.navigation.clear();
                self.input.focus.focus(w, cx);
                cx.notify();
            }
            (None | Some(Target::Refresh), true)
                if search && (refresh.is_none() || self.navigation.focus.is_some()) =>
            {
                self.select_navigation(platform, cx);
            }
            (None, _) | (Some(Target::Platform(_)), false) => self.select_navigation(refresh, cx),
            _ => self.select_navigation(None, cx),
        }
    }

    pub(super) fn navigation_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let k = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if self.editing_list
            || self.offair.is_some()
            || self.input.focus.is_focused(w)
            || self.form.editing()
            || mods.alt
            || mods.platform
            || self.options.is_some()
        {
            return false;
        }
        if self.navigation.focused() && matches!(k, "delete" | "f10") {
            return true;
        }
        if !self.navigation.focused()
            && self.page == Page::Categories
            && !self.loading.busy()
            && !self.entries.categories.is_empty()
        {
            let group = self.group_cursor();
            if (!mods.shift && !mods.control && (k == "space" || k == "enter" && group.is_some()))
                || (mods.control && matches!((k, group), ("-", None) | ("=" | "+", Some(_))))
            {
                if !event.is_held {
                    self.handle(
                        group.map_or(Action::Groups(None), Action::ChooseGroup),
                        w,
                        cx,
                    );
                }
                return true;
            }
        }
        if mods.control {
            if k == "tab" && self.page.has_platforms() {
                if !event.is_held {
                    self.switch_platform(mods.shift, w, cx)
                }
                return true;
            }
            return false;
        }
        if self.page == Page::Favorites
            && (k == "tab"
                || matches!(self.navigation.focus, Some(Target::Tool(_)))
                    && matches!(k, "left" | "right"))
        {
            let back = k == "left" || (k == "tab" && mods.shift);
            self.select_navigation(self.navigation.favorite_tab(back, self.nav_index()), cx);
            return true;
        }
        if self.page == Page::Sync
            && (k == "tab"
                || (!matches!(self.navigation.focus, Some(Target::Page(_)))
                    && matches!(k, "left" | "right" | "up" | "down")))
        {
            let back = matches!(k, "left" | "up") || k == "tab" && mods.shift;
            let focus = self.navigation.next_sync(back, self.nav_index());
            self.select_navigation(Some(focus), cx);
            return true;
        }
        if k == "tab" {
            if self.page == Page::Settings && self.navigation.focused() {
                self.navigation.clear();
                self.focus_setting_edge(mods.shift, cx);
                return true;
            }
            let rail = Some(Target::Page(self.nav_index()));
            let platform = Some(Target::Platform(self.prefs.site));
            let refresh = Some(Target::Refresh);
            let target = match (self.navigation.focus, mods.shift) {
                (None, true)
                    if !self.loading.busy()
                        && !matches!(self.page, Page::Sync | Page::Settings) =>
                {
                    refresh
                }
                (None, _) => rail,
                (Some(Target::Page(_)), false) if !self.page.local() => platform,
                (Some(Target::Platform(_)), true) => rail,
                (Some(Target::Refresh), true) if !self.page.local() => platform,
                (Some(Target::Refresh), true) => rail,
                (Some(Target::Platform(_)), false) | (Some(Target::Page(_)), false)
                    if !self.loading.busy()
                        && !matches!(self.page, Page::Sync | Page::Settings) =>
                {
                    refresh
                }
                _ => None,
            };
            self.select_navigation(target, cx);
            return true;
        }
        let Some(current) = self.navigation.focus else {
            return false;
        };
        let focus = match (current, k) {
            (_, "escape") => None,
            (_, "home" | "end" | "pageup" | "pagedown") => {
                self.navigation.clear();
                cx.notify();
                return false;
            }
            (_, "enter" | "space") => {
                if !event.is_held {
                    let action = match current {
                        Target::Page(i) => Action::Page(PAGES[i].clone()),
                        Target::Platform(i) => Action::Site(i),
                        Target::Refresh => Action::Refresh,
                        Target::Tool(item) => item.action(),
                    };
                    self.handle(action, w, cx);
                }
                return true;
            }
            (Target::Page(i), "up" | "down") if !self.prefs.top_nav => {
                Some(Target::Page(cycle(i, k == "up", PAGES.len())))
            }
            (Target::Page(i), "left" | "right") if self.prefs.top_nav => {
                Some(Target::Page(cycle(i, k == "left", PAGES.len())))
            }
            (Target::Platform(i), "left" | "right") => {
                Some(Target::Platform(cycle(i, k == "left", SITES.len())))
            }
            (Target::Platform(_), "up") if self.page.detail() => {
                self.navigation.clear();
                self.input.focus.focus(w, cx);
                cx.notify();
                return true;
            }
            (Target::Platform(_), "up") => Some(Target::Page(self.nav_index())),
            (_, "up" | "down" | "left" | "right") => None,
            _ => return false,
        };
        self.select_navigation(focus, cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sync_reveal_only_scrolls_to_the_nearest_hidden_edge() {
        let reveal = |y, top, height| reveal_axis(px(y), px(top), px(height), px(200.));
        assert_eq!(reveal(0., 240., 32.), px(-72.));
        assert_eq!(reveal(-72., 240., 32.), px(-72.));
        assert_eq!(reveal(-72., 60., 32.), px(-60.));
        assert_eq!(reveal(-60., 80., 220.), px(-80.));
    }

    #[test]
    fn sync_focus_tracks_the_command_and_forgets_removed_buttons() {
        let mut n = Navigation::default();
        let file = Action::Remote(remote::Command::Mode(remote::Mode::File));
        let room = Action::Remote(remote::Command::Mode(remote::Mode::Room));
        let cancel = Action::Transfer(exchange::Operation::Cancel);
        let upload = Action::Remote(remote::Command::Upload);
        n.begin_commands();
        for a in [&file, &room, &cancel] {
            n.record_command(a);
        }
        n.finish_commands();
        for a in [&Action::Page(Page::Sync), &file, &room, &cancel] {
            n.focus = Some(n.next_sync(false, 4));
            assert!(n.matches(a));
        }
        assert!(matches!(n.next_sync(false, 4), Target::Page(4)));
        n.begin_commands();
        for a in [&file, &room, &upload] {
            n.record_command(a);
        }
        n.finish_commands();
        assert!(!n.focused());
        assert!(!n.matches(&upload));
    }
    #[test]
    fn favorite_tab_includes_list_and_never_turns_stop_into_refresh() {
        let mut nav = Navigation::default();
        let stop = Action::Favorites(library::Command::Stop);
        let help = Action::FavoriteHelp;
        let page = Action::Page(Page::Favorites);
        let start = Action::FavoriteRefresh;
        nav.record_command(&stop);
        nav.record_command(&help);
        for action in [&page, &stop, &help] {
            nav.focus = nav.favorite_tab(false, 2);
            assert!(nav.matches(action));
        }
        assert!(nav.favorite_tab(false, 2).is_none());
        nav.focus = nav.favorite_tab(true, 2);
        assert!(nav.matches(&stop));
        nav.begin_commands();
        nav.record_command(&start);
        nav.record_command(&help);
        nav.finish_commands();
        assert!(!nav.focused());
        for action in [&help, &start, &page] {
            nav.focus = nav.favorite_tab(true, 2);
            assert!(nav.matches(action));
        }
        assert!(nav.favorite_tab(true, 2).is_none());
    }

    #[test]
    fn platform_and_page_focus_wrap_independently() {
        for n in [SITES.len(), PAGES.len()] {
            for i in 0..n {
                assert_eq!(cycle(cycle(i, true, n), false, n), i);
            }
            assert_eq!(cycle(0, true, n), n - 1);
            assert_eq!(cycle(n - 1, false, n), 0);
        }
        assert!(PAGES[4] == Page::Sync);
        assert!(PAGES[5] == Page::Settings);
    }
}
