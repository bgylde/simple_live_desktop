use super::*;
use gpui::KeyDownEvent;

impl Row {
    pub(super) fn number(self, player: &PlayerDefaults) -> Option<u16> {
        match self {
            Self::FontSize => Some(player.font_size),
            Self::Limit => Some(player.limit),
            _ => None,
        }
    }

    fn set_number(self, player: &mut PlayerDefaults, value: i32) {
        match self {
            Self::FontSize => player.font_size = value.clamp(10, 64) as u16,
            Self::Limit => player.limit = value.clamp(40, 1000) as u16,
            _ => {}
        }
    }
}

fn next_row(hide_account: bool, active: Option<Row>, delta: i32) -> Row {
    let mut visible = rows(hide_account);
    let pos = visible
        .clone()
        .position(|r| Some(r) == active)
        .map_or(if delta < 0 { 0 } else { -1 }, |n| n as i32);
    let index = (pos + delta).clamp(0, visible.clone().count() as i32 - 1);
    visible
        .nth(index as usize)
        .expect("settings has visible rows")
}

impl Home {
    pub(crate) fn select_setting(&mut self, row: Option<Row>) {
        if self.form.active == Some(Row::Account) && row != self.form.active {
            self.account.leave_row();
        }
        if row != Some(Row::Keywords) {
            self.form.keyword_focus.clear();
        }
        self.form.active = row;
    }

    pub(crate) fn reveal_account(&self) {
        if self.form.active == Some(Row::Account) && !self.hide_account() {
            self.form
                .scroll
                .scroll_to_item(self.row_index(Row::Account));
        }
    }

    pub(crate) fn enter_settings(&mut self, cx: &mut Context<Self>) {
        self.account.demo = self.offline
            && self.catalog.fixture
            && std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_ACCOUNT").is_some_and(|v| v == "1");
        self.form.scroll = Default::default();
        self.form.keyword_scroll = Default::default();
        self.select_setting(None);
        self.form.show_log = false;
        self.read_settings(cx);
    }

    pub(crate) fn close_settings_editor(&mut self) {
        if let Some((_, saved)) = self.form.editor.take() {
            self.input = saved;
        }
    }

    fn begin_setting(&mut self, row: Row, w: &mut Window, cx: &mut Context<Self>) {
        self.expanded = false;
        self.form.keyword_focus.clear();
        let input = if let Some(number) = row.number(&self.form.player) {
            search::Search::integer(cx.focus_handle(), number)
        } else {
            search::Search::new(cx.focus_handle())
        };
        let saved = std::mem::replace(&mut self.input, input);
        self.form.editor = Some((row, saved));
        self.input.focus.focus(w, cx);
        w.request_virtual_keyboard();
    }

    fn commit_setting(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(&(row, _)) = self.form.editor.as_ref() else {
            return;
        };
        let value = self.input.value();
        if row == Row::DouyuCookie {
            match simple_live_sites::douyu_cookie::validate(&value) {
                Ok(()) => {
                    self.close_settings_editor();
                    self.save_douyu_cookie(value, cx);
                }
                Err(error) => {
                    self.notice = Some(error.to_string());
                    self.input.select_all();
                    self.input.focus.focus(w, cx);
                }
            }
            return;
        }
        let mut player = self.form.player.clone();
        let result = match row {
            Row::Keywords if !simple_live_store::valid_keyword(&value) => {
                Err("请输入 1 至 64 个字符")
            }
            Row::Keywords if player.keywords.contains(&value) => Err("关键字已存在"),
            Row::Keywords if player.keywords.len() >= simple_live_store::MAX_KEYWORDS => {
                Err("屏蔽关键字已满")
            }
            Row::Keywords => {
                player.keywords.push(value);
                self.form
                    .scroll
                    .scroll_to_item(self.row_index(Row::Keywords));
                self.form.keyword_scroll.scroll_to_bottom();
                Ok(())
            }
            _ => value
                .parse::<i32>()
                .map(|n| row.set_number(&mut player, n))
                .map_err(|_| "请输入整数"),
        };
        if let Err(note) = result {
            self.notice = Some(note.into());
            self.input.select_all();
            self.input.focus.focus(w, cx);
            return;
        }
        self.close_settings_editor();
        self.edit_defaults(player, cx);
    }

    pub(crate) fn setting_action(
        &mut self,
        command: Command,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.notice = None;
        if matches!(command, Command::Commit) {
            self.commit_setting(w, cx);
            return;
        }
        let entered = if let Command::Step(row, _) = &command
            && self.form.editor.as_ref().is_some_and(|(r, _)| r == row)
        {
            self.input.value().parse::<u16>().ok()
        } else {
            None
        };
        self.close_settings_editor();
        match command {
            Command::Activate(row) => {
                self.select_setting(Some(row));
                let (key, flag) = match row {
                    Row::MouseBack => ("mouse_back", &mut self.prefs.mouse_back),
                    #[cfg(windows)]
                    Row::Gamepad => ("gamepad", &mut self.prefs.gamepad),
                    Row::NewWindow => ("new_window", &mut self.prefs.new_window),
                    Row::Muted => ("muted", &mut self.prefs.muted),
                    Row::AutoUpdateCheck => {
                        ("auto_update_check", &mut self.prefs.auto_update_check)
                    }
                    Row::CheckUpdates => return self.check_for_updates(true, cx),
                    Row::SuperChat | Row::Danmaku => {
                        let mut player = self.form.player.clone();
                        if row == Row::SuperChat {
                            player.keep_super_chat = !player.keep_super_chat
                        } else {
                            player.danmaku = !player.danmaku
                        }
                        return self.edit_defaults(player, cx);
                    }
                    Row::Keywords | Row::Limit | Row::FontSize => {
                        return self.begin_setting(row, w, cx);
                    }
                    Row::DouyuCookie => {
                        if !self.form.douyu_cookie_saving {
                            self.begin_setting(row, w, cx);
                        }
                        return;
                    }
                    Row::About => {
                        self.form.show_log = !self.form.show_log;
                        self.form.scroll.scroll_to_item(self.row_index(row));
                        return;
                    }
                    _ => return,
                };
                *flag = !*flag;
                let value = if *flag { "1" } else { "0" };
                self.save_setting(key, value, cx);
            }
            Command::Step(row, step) => {
                self.select_setting(Some(row));
                let mut player = self.form.player.clone();
                if let Some(n) = row.number(&player) {
                    row.set_number(&mut player, i32::from(entered.unwrap_or(n)) + step);
                    self.edit_defaults(player, cx);
                }
            }
            Command::Remove(word) => {
                let Some(player) = keywords::without_word(&self.form.player, &word) else {
                    return;
                };
                self.form.keyword_focus.clear();
                self.select_setting(Some(Row::Keywords));
                self.edit_defaults(player, cx);
            }
            Command::ForgetDouyuCookie => {
                self.select_setting(Some(Row::DouyuCookie));
                self.forget_douyu_cookie(cx);
            }
            Command::Project if !self.offline => cx.open_url(env!("CARGO_PKG_REPOSITORY")),
            _ => {}
        }
    }

    fn row_index(&self, row: Row) -> usize {
        rows(self.hide_account())
            .position(|r| r == row)
            .unwrap_or_default()
    }

    pub(crate) fn settings_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if self.form.editor.is_some() {
            if self.input.composing() {
                return false;
            }
            match key {
                "escape" => {
                    self.close_settings_editor();
                    self.notice = None;
                    self.focus.focus(w, cx);
                    cx.notify();
                }
                "up" | "down" | "pageup" | "pagedown"
                    if let Some((row, _)) = self.form.editor.as_ref()
                        && row.number(&self.form.player).is_some() =>
                {
                    let row = *row;
                    let delta = match key {
                        "up" => 1,
                        "down" => -1,
                        "pageup" => 10,
                        _ => -10,
                    };
                    self.handle(Action::Setting(Command::Step(row, delta)), w, cx);
                    self.begin_setting(row, w, cx);
                    cx.notify();
                }
                "enter" if !event.is_held => self.handle(Action::Setting(Command::Commit), w, cx),
                "tab" => {
                    self.handle(Action::Setting(Command::Commit), w, cx);
                    if self.form.editor.is_none() {
                        self.move_setting(if mods.shift { -1 } else { 1 }, cx);
                    }
                }
                _ => return self.edit_key(event, w, cx),
            }
            return true;
        }
        if mods.alt || mods.control || mods.platform {
            return false;
        }
        let row = self.form.active;
        if row == Some(Row::Keywords) && self.keyword_key(key, event.is_held, w, cx) {
            return true;
        }
        if key == "tab" {
            let mut visible = rows(self.hide_account());
            let edge = if mods.shift {
                visible.next()
            } else {
                visible.next_back()
            };
            if row == edge {
                self.select_setting(None);
                return false;
            }
        }
        let action = match key {
            "escape" if !self.hide_account() && !event.is_held && self.account.can_cancel() => {
                Some(Action::Account(crate::login::Command::Cancel))
            }
            "left" | "right" if row == Some(Row::Account) => {
                self.account.move_button(key == "right");
                cx.notify();
                return true;
            }
            "enter" | "space" if row == Some(Row::Account) => {
                if !event.is_held
                    && let Some(op) = self.account.selected()
                {
                    self.handle(Action::Account(op), w, cx);
                }
                return true;
            }
            "home" | "end" | "tab" | "up" | "down" | "pageup" | "pagedown" => {
                let count = ROWS.len() as i32;
                let delta = match key {
                    "home" => -count,
                    "end" => count,
                    "up" => -1,
                    "tab" if mods.shift => -1,
                    "pageup" => -5,
                    "pagedown" => 5,
                    _ => 1,
                };
                self.move_setting(delta, cx);
                return true;
            }
            "enter" | "space" if !event.is_held => row.map(Row::action),
            "left" | "right" => row
                .filter(|r| r.number(&self.form.player).is_some())
                .map(|r| Action::Setting(Command::Step(r, if key == "left" { -1 } else { 1 }))),
            _ => None,
        };
        if let Some(action) = action {
            self.handle(action, w, cx);
            true
        } else {
            false
        }
    }

    pub(crate) fn focus_setting_edge(&mut self, last: bool, cx: &mut Context<Self>) {
        self.move_setting(
            if last {
                ROWS.len() as i32
            } else {
                -(ROWS.len() as i32)
            },
            cx,
        );
    }

    fn move_setting(&mut self, delta: i32, cx: &mut Context<Self>) {
        let row = next_row(self.hide_account(), self.form.active, delta);
        self.select_setting(Some(row));
        self.form.scroll.scroll_to_item(self.row_index(row));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(windows))]
    #[test]
    fn keyboard_skips_unsupported_settings_in_both_directions() {
        assert!(!rows(false).any(|r| matches!(r, Row::Import | Row::Report)));
        for (from, to) in [
            (Row::Combo(Field::Theme), Row::Combo(Field::Navigation)),
            (Row::MouseBack, Row::NewWindow),
            (Row::NewWindow, Row::Combo(Field::Decoder)),
            (Row::Combo(Field::Decoder), Row::Muted),
        ] {
            assert!(next_row(false, Some(from), 1) == to);
            assert!(next_row(false, Some(to), -1) == from);
        }
    }

    #[test]
    fn online_account_is_between_playback_and_chat_and_offline_skips_it_both_ways() {
        for offline in [false, true] {
            let after = next_row(offline, Some(Row::Muted), 1);
            let before = next_row(offline, Some(Row::Danmaku), -1);
            assert!(before == Row::DouyuCookie);
            if offline {
                assert!(after == Row::DouyuCookie);
                assert!(next_row(true, Some(Row::DouyuCookie), 1) == Row::Danmaku);
                assert!(next_row(true, Some(Row::DouyuCookie), -1) == Row::Muted);
                assert!(!rows(true).any(|r| r == Row::Account));
            } else {
                assert!(after == Row::Account);
                assert!(next_row(false, Some(after), 1) == Row::DouyuCookie);
                assert!(next_row(false, Some(Row::DouyuCookie), 1) == Row::Danmaku);
                assert!(next_row(false, Some(Row::Danmaku), -1) == Row::DouyuCookie);
                assert!(next_row(false, Some(Row::DouyuCookie), -1) == Row::Account);
                assert!(next_row(false, Some(Row::Account), -1) == Row::Muted);
                assert!(next_row(false, Some(after), -1) == Row::Muted);
            }
            let last = if cfg!(windows) {
                Row::Report
            } else {
                Row::AutoUpdateCheck
            };
            assert!(next_row(offline, None, ROWS.len() as i32) == last);
            assert!(
                next_row(offline, Some(last), -(ROWS.len() as i32)) == Row::Combo(Field::Theme)
            );
        }
    }

    #[test]
    fn update_controls_follow_about_and_preserve_windows_import_navigation() {
        for hidden in [false, true] {
            for (from, to) in [
                (Row::About, Row::CheckUpdates),
                (Row::CheckUpdates, Row::AutoUpdateCheck),
                #[cfg(windows)]
                (Row::AutoUpdateCheck, Row::Import),
            ] {
                assert!(next_row(hidden, Some(from), 1) == to);
                assert!(next_row(hidden, Some(to), -1) == from);
            }
        }
    }

    #[test]
    fn number_box_bounds_match_the_store() {
        let mut player = PlayerDefaults::default();
        for (row, min, max) in [(Row::FontSize, 10, 64), (Row::Limit, 40, 1000)] {
            row.set_number(&mut player, -1);
            assert_eq!(row.number(&player), Some(min));
            row.set_number(&mut player, i32::MAX);
            assert_eq!(row.number(&player), Some(max));
        }
    }
}
