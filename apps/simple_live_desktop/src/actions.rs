use super::*;
use gpui::KeyDownEvent;

#[derive(Clone)]
pub(super) enum Action {
    OffAir(offair::Command),
    Menu,
    Search,
    SubmitQuery,
    Page(Page),
    Back,
    Site(usize),
    Open(usize),
    Groups(Option<usize>),
    ChooseGroup(usize),
    Refresh,
    Append(u64),
    RetryList(u64),
    Dismiss,
    RetryRoom,
    Web(String),
    Options(settings::Field),
    Choose(settings::Field, usize),
    Setting(settings::Command),
    Import,
    ImportReport,
    FavoriteHelp,
    FavoriteRefresh,
    Transfer(crate::exchange::Operation),
    Account(crate::login::Command),
    Remote(crate::remote::Command),
    Clear,
    Favorites(library::Command),
    Remove(library::Target),
}

impl Home {
    pub(super) fn handle(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        self.catalog.stop_motion();
        if self.opening.is_some()
            && !matches!(action, Action::Back | Action::Web(_) | Action::RetryRoom)
        {
            return;
        }
        if (self.opening.is_some() || self.offair.is_some())
            && matches!(action, Action::Back | Action::OffAir(offair::Command::Back))
        {
            if self.room_only {
                self.resolving.cancel();
                w.remove_window();
                return;
            }
            w.set_window_title(APP_NAME);
        }
        if matches!(action, Action::SubmitQuery)
            && (self.input.composing()
                || self.form.editing()
                || self.remote.field.is_some()
                || self.account.cookie_editing())
        {
            return;
        }
        if self.importing && matches!(action, Action::Setting(_) | Action::Choose(..)) {
            return;
        }
        if (self.prefs.top_nav || self.page.detail())
            && self.expanded
            && !matches!(
                action,
                Action::Menu | Action::Back | Action::Search | Action::SubmitQuery
            )
        {
            self.close_pane();
        }
        self.navigation.clear();
        self.focus.focus(w, cx);
        let previous = self.options.take();
        cx.notify();
        if self.offair.is_some() && !matches!(action, Action::OffAir(_) | Action::Back) {
            return;
        }
        if self.resolving.busy()
            && matches!(
                action,
                Action::Menu | Action::Search | Action::Refresh | Action::FavoriteRefresh
            )
        {
            self.resolving.cancel();
            self.notice = None;
        }
        if self.account.cookie_editing() && matches!(action, Action::Back) {
            self.close_cookie_dialog();
            return;
        }
        if !matches!(action, Action::Account(_)) {
            self.close_cookie_dialog();
        }
        if !matches!(action, Action::Remote(_)) {
            self.close_remote_editor();
        }
        if !matches!(action, Action::Setting(_)) {
            self.close_settings_editor();
        }
        match action {
            Action::OffAir(command) => self.offair_command(command, cx),
            Action::Remote(op) => self.remote_action(op, w, cx),
            Action::FavoriteHelp => {
                self.notice =
                    Some("支持 Simple Live 关注 JSON 文件和剪贴板文本。导入后保留标签，空标签可通过 ZIP 备份迁移。".into());
            }
            Action::Transfer(op) => self.transfer(op, cx),
            Action::Menu => {
                if self.expanded {
                    self.close_pane();
                } else {
                    self.expanded = true;
                }
            }
            Action::SubmitQuery => self.submit_query(w, cx),
            Action::Search => {
                if !self.toolbar_search() {
                    self.expanded = true;
                }
                self.input.focus.focus(w, cx);
            }
            Action::Account(op) => self.login(op, w, cx),
            Action::Back => self.go_back(cx),
            Action::Page(p) => {
                if self.pane(w).overlay {
                    self.close_pane();
                    if self.page == p {
                        return;
                    }
                }
                self.navigate(p, self.prefs.site, true, cx)
            }
            Action::Groups(group) => self.show_groups(group),
            Action::ChooseGroup(group) => self.choose_group(group),
            Action::Site(index) => {
                if index == self.prefs.site || !self.page.has_platforms() {
                    return;
                }
                self.navigate(
                    match &self.page {
                        Page::Search(s) => Page::Search(s.clone()),
                        Page::Categories => Page::Categories,
                        _ => Page::Home,
                    },
                    index,
                    true,
                    cx,
                )
            }
            Action::Open(i) => {
                if let Some(cat) = self.entries.categories.get(i) {
                    self.selected = Some(i);
                    self.handle(Action::Page(Page::Area(cat.clone())), w, cx);
                } else if let Some((site, id)) = self.entries.room_key(i)
                    && let Some(index) = platform(site)
                {
                    self.selected = Some(i);
                    if self.catalog.fixture
                        && let Some(path) = std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_VIDEO")
                    {
                        self.open_fixture(index, path.into(), cx);
                    } else {
                        self.play(index, id.to_owned(), cx);
                    }
                }
            }
            Action::Favorites(command) => self.favorite_command(command, cx),
            Action::Refresh | Action::FavoriteRefresh => self.refresh_library(cx),
            Action::Append(epoch) => self.extend_list(epoch, Load::Later, cx),
            Action::RetryList(epoch) => self.retry_list(epoch, cx),
            Action::Dismiss => {
                self.resolving.cancel();
                self.notice = None;
            }
            Action::RetryRoom => self.retry_opening(cx),
            Action::Web(url) if !self.offline => cx.open_url(&url),
            Action::Web(_) => {}
            Action::Options(field) => {
                if previous.is_none_or(|(f, _)| f != field) {
                    self.options = Some((field, field.current(self)));
                }
            }
            Action::Choose(field, index) => self.choose_setting(field, index, cx),
            Action::Setting(command) => self.setting_action(command, w, cx),
            Action::Import if !self.importing && !self.resolving.busy() => self.import_snapshot(cx),
            Action::Import => {}
            Action::ImportReport => self.open_import_report(cx),
            Action::Clear | Action::Remove(_) => self.edit_library(action, w, cx),
        }
    }

    pub(super) fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.catalog.stop_motion();
        if self.catalog.fixture {
            self.catalog_key(event, w);
        }
        if self.account.cookie_editing() {
            if self.cookie_dialog_key(event, w, cx) {
                cx.stop_propagation();
            }
            return;
        }
        let key = event.keystroke.key.as_str();
        if self.pane_key(event, w, cx) {
            cx.stop_propagation();
            return;
        }
        if self.handle_options(key, w, cx) {
            return;
        }
        if self.library_menu_key(event, w, cx) {
            cx.stop_propagation();
            return;
        }
        let ctrl = event.keystroke.modifiers.secondary(cx);
        let inline = !self.expanded && matches!(self.page, Page::Search(_));
        let editing =
            (self.expanded || inline || self.toolbar_search()) && self.input.focus.is_focused(w);
        if editing
            && self.toolbar_search()
            && !self.input.composing()
            && matches!(key, "escape" | "tab")
        {
            if key == "escape" {
                self.input.replace_value("");
                if self.notice.as_deref() == Some(entry::EMPTY_QUERY) {
                    self.notice = None;
                }
            }
            self.focus.focus(w, cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if !editing && self.page == Page::Settings && !self.navigation.focused() {
            if self.settings_key(event, w, cx) {
                cx.stop_propagation();
                return;
            }
            // 普通字符与 IME 交给系统 TranslateMessage，不能继续匹配全局快捷键。
            if self.form.editing() {
                return;
            }
        }
        if editing && self.input.composing() {
            return;
        }
        if self.remote_key(event, w, cx) {
            return;
        }
        if self.navigation_key(event, w, cx) {
            cx.stop_propagation();
            return;
        }
        let action = if cfg!(target_os = "macos") && ctrl && key == "," {
            Action::Page(Page::Settings)
        } else if cfg!(target_os = "macos") && ctrl && key == "[" {
            Action::Back
        } else if let Some(p) = Page::shortcut(key, ctrl, self.offline) {
            Action::Page(p)
        } else if (ctrl && key == "f") || (self.offline && key == "f6") {
            Action::Search
        } else if key == "escape" || (!editing && key == "left" && event.keystroke.modifiers.alt) {
            if event.is_held {
                return;
            }
            Action::Back
        } else if editing {
            if key != "enter" {
                if self.edit_key(event, w, cx) {
                    cx.stop_propagation();
                }
                return;
            }
            if event.is_held {
                return;
            }
            Action::SubmitQuery
        } else {
            match key {
                "f5" if !event.is_held => Action::Refresh,
                "r" if ctrl && !event.is_held && (!self.page.local() || self.page.library()) => {
                    Action::Refresh
                }
                "f8" if !event.is_held && (!self.page.local() || self.page.library()) => {
                    Action::Append(self.catalog.epoch)
                }
                "f9" if cfg!(windows)
                    && !event.is_held
                    && event.keystroke.modifiers == gpui::Modifiers::default()
                    && self.page == Page::Settings
                    && !self.editing_list
                    && self.focus.is_focused(w) =>
                {
                    Action::ImportReport
                }
                "i" | "e" if ctrl && !event.is_held && self.page == Page::Favorites => {
                    let list = simple_live_store::List::Favorites;
                    Action::Transfer(if key == "i" {
                        exchange::Operation::Inspect(list)
                    } else {
                        exchange::Operation::Export(list)
                    })
                }
                "enter" if self.page == Page::Favorites && self.exchange.previewing() => {
                    if ctrl && !event.is_held {
                        Action::Transfer(exchange::Operation::Merge(false))
                    } else {
                        return;
                    }
                }
                "l" if ctrl && !event.is_held && self.page == Page::Favorites => {
                    Action::Favorites(self.favorites.shortcut())
                }
                "s" if ctrl && !event.is_held && self.page == Page::Favorites => {
                    Action::Favorites(library::Command::Stop)
                }
                "delete" if !event.is_held && self.page.library() && !self.navigation.focused() => {
                    let m = event.keystroke.modifiers;
                    if ctrl
                        && m.shift
                        && !m.alt
                        && (cfg!(target_os = "macos") || !m.platform)
                        && self.page == Page::History
                    {
                        Action::Clear
                    } else if !ctrl
                        && !m.shift
                        && !m.alt
                        && !m.platform
                        && let Some(i) = self.selected
                        && self.library_anchor(i).is_some()
                        && let Some(list) = &self.entries.library
                        && let Some((room, _)) = list.rows.get(i)
                    {
                        Action::Remove(library::Target::new(self.page == Page::History, room))
                    } else {
                        return;
                    }
                }
                // 展开索引时原卡片仍保留选择，修饰键或长按回车不能穿透到卡片。
                "enter"
                    if self.group_cursor().is_some()
                        || event.is_held && self.page == Page::Categories =>
                {
                    return;
                }
                "enter" if self.selected.is_some() => Action::Open(self.selected.unwrap()),
                "left" | "right" | "up" | "down" | "pageup" | "pagedown" | "home" | "end"
                    if !self.page.local() || self.page.library() =>
                {
                    self.cursor(key, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => return,
            }
        };
        self.handle(action, w, cx);
        cx.stop_propagation();
    }
}
