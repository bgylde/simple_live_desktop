use super::{controls::Setting, panel::Choice, *};
use simple_live_danmaku::Effect;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum KeyTarget {
    Player,
    Empty,
    Other,
    Editor,
    Popup,
    Control,
    Busy,
}

impl KeyTarget {
    fn restore(self, requested: Option<Instant>, latest: Instant) -> bool {
        self == Self::Empty && requested == Some(latest)
    }
}

fn modifiers(m: gpui::Modifiers) -> u8 {
    m.shift as u8 | (m.control as u8) << 1 | (m.alt as u8) << 2 | (m.platform as u8) << 3
}

impl Room {
    fn key_target(&self, window: &Window, cx: &Context<Self>) -> KeyTarget {
        let panel = self.panel.read(cx);
        if panel.editing(window) || panel.composing() {
            KeyTarget::Editor
        } else if self.menu
            || panel.decoder_cursor.is_some()
            || self.ui.drawer.is_some()
            || self.ui.volume_open
            || self.ui.more
            || self.ui.sidebar
            || self.ui.tracks.is_some()
        {
            KeyTarget::Popup
        } else if self.keyboard_focus.is_some() {
            KeyTarget::Control
        } else if self.closing
            || self.capture_mode.is_some()
            || self.dragging
            || self.ui.slider.is_some()
            || self.ui.volume_drag.is_some()
            || !window.is_visible()
        {
            KeyTarget::Busy
        } else if self.focus.is_focused(window) {
            KeyTarget::Player
        } else if window.focused(cx).is_none() {
            KeyTarget::Empty
        } else {
            KeyTarget::Other
        }
    }

    pub(super) fn check_windowed_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = self.windowed_focus.take();
        let restore = self.mode == Mode::Normal
            && self
                .key_target(window, cx)
                .restore(request, self.last_input);
        if restore {
            self.focus.focus(window, cx);
        }
        self.trace_space("windowed", false, 0, restore, window, cx);
    }

    // 仅桌面离线合成目录的 embed_local 验收入口，不记录正常播放或文本内容。
    pub(super) fn trace_embedded_input(&self) -> bool {
        self.back.is_some() && self.local.is_some() && self.live.is_none()
    }

    fn trace_space(
        &self,
        phase: &str,
        repeated: bool,
        mods: u8,
        restored: bool,
        window: &Window,
        cx: &Context<Self>,
    ) {
        if self.trace_embedded_input() {
            println!(
                "room_space phase={phase} tick_ms={} target={:?} active={} fullscreen={} repeated={} modifiers={mods} paused={} restored={}",
                native::tick_ms(),
                self.key_target(window, cx),
                window.is_window_active() as u8,
                window.is_fullscreen() as u8,
                repeated as u8,
                self.paused() as u8,
                restored as u8,
            );
        }
    }

    pub(super) fn trace_key_up(
        &mut self,
        event: &gpui::KeyUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "space" {
            self.trace_space(
                "up",
                false,
                modifiers(event.keystroke.modifiers),
                false,
                window,
                cx,
            );
        }
    }

    pub(super) fn trace_input(&self, source: &str, window: &Window, repeated: bool, modifiers: u8) {
        if self.is_pattern {
            println!(
                "window_input source={source} active={} repeated={} modifiers={modifiers} tick_ms={}",
                window.is_window_active() as u8,
                repeated as u8,
                native::tick_ms()
            );
        }
    }

    pub(super) fn mouse_navigation(
        &mut self,
        event: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_slide(cx);
        self.pointer.cursor.restore(cx);
        self.pointer.press(self.painted_controls == Some(true));
        if self.gamepad.info.dismiss("click") {
            self.last_input = Instant::now();
            cx.notify();
        }
        if self.back.is_some()
            && (event.button == MouseButton::Middle
                || (self.mouse_back
                    && event.button == MouseButton::Navigate(gpui::NavigationDirection::Back)))
        {
            if self.ui.drawer.is_some() {
                self.drawer_input(drawer::Key::Back, window, cx);
            } else if self.ui.sidebar {
                self.activate(Action::Sidebar, window, cx);
            } else if self.ui.more {
                self.activate(Action::More, window, cx);
            } else {
                self.invoke(Action::Back, "mouse", window, cx);
            }
            cx.stop_propagation();
        }
    }

    pub(super) fn set_slider(&mut self, x: f32, cx: &mut Context<Self>) {
        if let Some((setting, origin, width)) = self.ui.slider {
            if !setting.action().available_in(self.mode) {
                self.ui.slider = None;
                return;
            }
            let before = self.settings;
            setting.drag(&mut self.settings, (x - origin) / width);
            if self.settings != before {
                self.activity.request(perf::Cause::Action);
                cx.notify();
            }
        }
    }

    pub(super) fn move_setting_slider(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.ui.slider.is_none() {
            return;
        }
        if (self.menu || self.ui.drawer.is_some()) && event.dragging() {
            self.set_slider(f32::from(event.position.x), cx);
        } else {
            self.ui.slider = None;
        }
    }

    pub(super) fn activate(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        self.invoke(action, "control", window, cx);
    }

    fn invoke(
        &mut self,
        action: Action,
        source: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !action.available_in(self.mode) {
            return;
        }
        let player = !self.menu
            && !self.ui.volume_open
            && !self.ui.sidebar
            && !self.ui.more
            && self.ui.tracks.is_none();
        self.gamepad
            .info
            .action(action, player && source == "gamepad", cx);
        self.pointer.reset();
        self.last_input = Instant::now();
        self.activity.request(perf::Cause::Action);
        let before = self.session.muted();
        self.focus.focus(window, cx);
        if let Err(e) = self.apply(action, window, cx) {
            eprintln!("操作失败 {e:#}");
        } else if source == "shortcut" && matches!(action, Action::Volume(_) | Action::Mute) {
            self.show_volume_hint(cx);
        }
        if self.session.muted() != before {
            self.activity.mute_changes += 1;
            self.activity.mute_source = Some(source);
            println!(
                "action=Mute source={source} muted={} active={} elapsed_ms={}",
                self.session.muted(),
                window.is_window_active(),
                self.first.elapsed().as_millis()
            );
        }
        self.events();
        cx.notify();
    }

    pub(super) fn clear_focus(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.keyboard_focus.take(),
            Some(Action::Tab(_) | Action::Panel(_))
        ) {
            let limit = self.panel.update(cx, |panel, cx| {
                panel.focus = None;
                panel.decoder_cursor = None;
                let limit = panel.finish_number(cx);
                cx.notify();
                limit
            });
            if limit {
                self.sync_chat_limit(cx);
            }
        }
    }

    fn cycle_focus(&mut self, backwards: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.pointer.reset();
        let mut actions = vec![];
        if self.ui.sidebar {
            actions.push(Action::Sidebar);
            self.panel.read(cx).actions(&mut actions);
        } else if self.ui.more {
            actions.extend(controls::TRACK_ACTIONS);
        } else if self.ui.volume_open {
            actions.extend([Action::Mute, Action::VolumeMenu]);
        } else if let Some(kind) = self.ui.tracks {
            actions.extend((0..self.tracks(kind)).map(|i| Action::Pick(kind, i)));
            if actions.is_empty() {
                return;
            }
        } else if self.menu && self.ui.effect_open {
            actions.extend(Effect::ALL.map(Action::Effect));
        } else if self.menu {
            actions.extend(Setting::ALL.map(Setting::action));
            actions.extend([Action::MenuToggle, Action::Reset, Action::Menu]);
        } else {
            // 遮挡及首帧提交前 D3D 可能没有布局，GPUI 的控件仍可操作。
            let layout = self.layout(window);
            let mini = self.mode == Mode::Mini;
            if mini {
                actions.extend([Action::Pause, Action::Danmaku]);
            } else {
                actions.extend([
                    Action::Pause,
                    Action::Menu,
                    Action::Danmaku,
                    Action::VolumeMenu,
                ]);
                actions.extend_from_slice(self.track_actions(layout));
            }
            if self.session.state() == State::Failed
                && self.live.as_ref().is_some_and(|l| l.error_code().is_some())
            {
                actions.push(Action::CopyError);
            }
            if self.can_route()
                && self.session.state() == State::Failed
                && !actions.contains(&Action::Route)
            {
                actions.push(Action::Route);
            }
            if self.live.is_some()
                && matches!(self.session.state(), State::Opening | State::Reconnecting)
            {
                actions.push(Action::Close);
            }
            actions.push(Action::Mode(Mode::Mini));
            if !mini {
                actions.push(Action::Mode(Mode::Fill));
                actions.push(Action::Mode(Mode::Fullscreen));
            }
            if self.mode == Mode::Normal {
                if self.can_capture() {
                    actions.push(Action::Capture(true));
                }
                if self.station_labels().is_some() {
                    actions.extend([
                        Action::Favorite,
                        Action::Refresh,
                        Action::Share,
                        Action::Browser,
                        Action::DirectLink,
                    ]);
                }
                actions.extend([Action::Diagnostics, Action::Pin]);
                if layout.compact_sidebar() {
                    actions.push(Action::Sidebar);
                }
            }
            if !mini && layout.top > 0. && self.back.is_some() {
                actions.push(Action::Back);
            }
            if layout.side > 0. {
                self.panel.read(cx).actions(&mut actions);
            }
        }
        if backwards {
            actions.reverse();
        }
        let next = actions
            .iter()
            .position(|a| Some(*a) == self.keyboard_focus)
            .map_or(0, |i| (i + 1) % actions.len());
        let focus = actions[next];
        if let Some(i) = Setting::ALL.iter().position(|s| s.action() == focus) {
            self.ui.scroll.scroll_to_item(i);
        }
        if let Action::Pick(_, i) = focus {
            self.ui.scroll.scroll_to_item(i);
        }
        self.keyboard_focus = Some(focus);
        self.panel
            .update(cx, |p, cx| p.move_focus(focus, window, cx));
    }

    fn apply(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        self.ui.slider = None;
        if !matches!(action, Action::EffectMenu) {
            self.ui.effect_open = false;
        }
        if !matches!(action, Action::SetVolume(_)) {
            self.end_slide(cx);
            self.ui.volume_drag = None;
        }
        if !matches!(
            action,
            Action::VolumeMenu | Action::Mute | Action::Volume(_) | Action::SetVolume(_)
        ) {
            self.ui.volume_open = false;
        }
        let menu = self.ui.tracks.take();
        let more = std::mem::take(&mut self.ui.more);
        if menu.is_some() || more {
            self.clear_focus(cx);
        }
        match action {
            Action::Sidebar => {
                self.menu = false;
                self.ui.sidebar = !self.ui.sidebar && self.layout(window).compact_sidebar();
                self.clear_focus(cx);
                // 与齿轮和音量弹层一致，关闭后归还视频焦点，允许自动隐藏和再次 Esc 返回。
                self.keyboard_focus = self.ui.sidebar.then_some(Action::Sidebar);
                if self.is_pattern || self.trace_embedded_input() {
                    println!("room_sidebar open={}", self.ui.sidebar);
                }
            }
            Action::More => {
                self.menu = false;
                self.ui.more = !more
                    && menu.is_none()
                    && self.track_actions(self.layout(window)) == [Action::More];
                self.keyboard_focus = self.ui.more.then_some(controls::TRACK_ACTIONS[0]);
            }
            Action::Tracks(kind) => {
                if menu != Some(kind) && self.tracks(kind) > 0 {
                    self.menu = false;
                    self.ui.scroll = Default::default();
                    self.ui.tracks = Some(kind);
                    let current = self.selected_track(kind);
                    self.keyboard_focus = Some(Action::Pick(kind, current));
                    self.ui.scroll.scroll_to_item(current);
                }
            }
            #[cfg(feature = "client")]
            Action::Pick(controls::Tracks::Route, i) => self.choose_route(Some(i), cx)?,
            #[cfg(feature = "client")]
            Action::Pick(controls::Tracks::Quality, i) => self.choose_quality(i, true, false, cx),
            #[cfg(not(feature = "client"))]
            Action::Pick(_, _) => {}
            Action::Pause if self.live.is_some() => self.pause_live(cx)?,
            Action::Pause => {
                self.session.send(if self.paused() {
                    Command::Resume
                } else {
                    Command::Pause
                })?;
                if let Some(sound) = self.sound() {
                    sound.control.pause(self.paused());
                }
                if !self.paused()
                    && let Some(local) = &mut self.local
                {
                    // WASAPI 在输出线程异步复播，第一次同步渲染仍可能读到 Paused。
                    // 在桌面下一次刷新之前，允许原视频定时器先检查一次到期帧。
                    local.resume_wakes();
                    self.arm_resume_assist(window, cx);
                }
                println!("action=Pause paused={}", self.paused());
            }
            Action::Danmaku | Action::MenuToggle => {
                self.enabled = !self.enabled;
                if self.enabled {
                    self.comments.enable();
                } else {
                    self.comments.clear_screen();
                }
                println!("action=Danmaku enabled={}", self.enabled);
            }
            Action::Adjust(s, direction) => {
                s.adjust(&mut self.settings, direction);
                println!("action=Setting key={s:?} settings={:?}", self.settings);
            }
            Action::Preset(s, value) => {
                if s.apply_preset(&mut self.settings, value) {
                    println!("action=Preset key={s:?} value={value}");
                }
            }
            Action::EffectMenu => {
                self.ui.effect_open = self.menu && !self.ui.effect_open;
                self.keyboard_focus = Some(if self.ui.effect_open {
                    Action::Effect(self.settings.effect)
                } else {
                    Action::EffectMenu
                });
            }
            Action::Effect(effect) => {
                self.settings.effect = effect;
                self.keyboard_focus = self.menu.then_some(Action::EffectMenu);
            }
            Action::Reset => self.settings = Default::default(),
            Action::Capture(overlay) => self.capture(window, overlay, cx)?,
            #[cfg(feature = "client")]
            Action::Route if self.station.is_some() => {
                if self.session.state() == State::Failed {
                    self.fetch_tracks(false, false, cx);
                } else {
                    self.choose_route(None, cx)?;
                }
            }
            Action::Route => self.switch_live()?,
            #[cfg(feature = "client")]
            Action::Favorite => self.toggle_favorite(cx),
            #[cfg(feature = "client")]
            Action::Refresh | Action::Quality => {
                self.fetch_tracks(action == Action::Quality, false, cx)
            }
            #[cfg(feature = "client")]
            Action::DirectLink => self.copy_playback_link(window, cx),
            #[cfg(feature = "client")]
            Action::Browser | Action::Share => {
                if let Some(p) = &self.station {
                    if action == Action::Browser {
                        cx.open_url(&p.station.page_url);
                    } else {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                            p.station.page_url.clone(),
                        ));
                        self.station_notice("已复制公开直播间链接", cx);
                    }
                }
            }
            #[cfg(not(feature = "client"))]
            Action::Favorite
            | Action::Browser
            | Action::DirectLink
            | Action::Share
            | Action::Refresh
            | Action::Quality => {}
            Action::CopyError => {
                if let Some(code) = self.live.as_ref().and_then(|l| l.error_code()) {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(code));
                }
            }
            Action::Back if self.mode != Mode::Normal => {
                self.change_mode(Mode::Normal, window, cx)?
            }
            Action::Back => self.dismiss(window, cx),
            Action::Close => {
                if matches!(self.session.state(), State::Opening | State::Reconnecting) {
                    self.dismiss(window, cx);
                }
            }
            Action::Pin => native::pin(window, cx)?,
            Action::Diagnostics => {
                self.ui.diagnostics = !self.ui.diagnostics;
                self.ui.media_selection = None;
                self.menu = false;
                self.clear_focus(cx);
            }
            Action::Decoder(mode) => self.set_decoder(mode, window, cx)?,
            Action::Panel(Choice::Notice(id)) => self.open_notice(id, cx),
            Action::Panel(Choice::Decoder) => {
                if self.live.is_some() {
                    self.keyboard_focus = Some(action);
                    self.panel.update(cx, |p, cx| p.toggle_decoder(cx));
                }
            }
            Action::Panel(choice) => {
                let keyword = self.panel.update(cx, |p, cx| p.choose(choice, window, cx));
                if choice == Choice::Keyword {
                    // 鼠标进入编辑框后 Tab 也应从当前位置继续，而非跳到播放键。
                    self.keyboard_focus = Some(action);
                }
                if let Choice::Number(field, _) = choice {
                    self.keyboard_focus = Some(Action::Panel(Choice::Number(field, 0)));
                    if field == panel::Number::Limit {
                        self.sync_chat_limit(cx);
                    }
                }
                if let Some(keyword) = keyword {
                    if matches!(choice, Choice::Remove(..)) {
                        // 词表版本已改变，不把旧焦点指向移动到相同位置的其他词。
                        self.clear_focus(cx);
                    }
                    self.comments.block(&keyword);
                    self.ui.chat_revision = None;
                }
            }
            Action::Menu => {
                self.menu = !self.menu;
                self.ui.scroll = Default::default();
                self.clear_focus(cx);
                println!("action=Menu open={}", self.menu);
            }
            Action::VolumeMenu => {
                self.menu = false;
                self.ui.volume_open = !self.ui.volume_open;
                self.clear_focus(cx);
            }
            Action::SetVolume(volume) => {
                self.session
                    .send(Command::SetVolume(f32::from(volume) / 100.))?;
            }
            Action::Mute => self
                .session
                .send(Command::SetMuted(!self.session.muted()))?,
            Action::Volume(direction) => {
                self.session.send(Command::SetVolume(Self::stepped_volume(
                    self.session.volume(),
                    direction,
                )))?;
            }
            Action::Mode(mode) => self.change_mode(mode, window, cx)?,
            Action::Output(next) => self.switch_output(next)?,
            Action::Tab(index) => {
                self.panel.update(cx, |p, cx| p.switch_tab(index, cx));
                if self.ui.sidebar && self.trace_embedded_input() {
                    println!("room_sidebar tab={index}");
                }
            }
        }
        if matches!(
            action,
            Action::Volume(_) | Action::SetVolume(_) | Action::Mute
        ) && let Some(sound) = self.sound()
        {
            sound
                .control
                .volume(self.session.volume(), self.session.muted());
        }
        Ok(())
    }

    pub(super) fn key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if key == "escape" && self.cancel_chat_drag(cx) {
            cx.stop_propagation();
            return;
        }
        if key == "space" {
            self.trace_space("down", event.is_held, modifiers(mods), false, window, cx);
        }
        if self.ui.drawer.is_some() {
            self.trace_drawer_key(event, window, cx);
            if !mods.control
                && !mods.platform
                && !mods.alt
                && let Some(key) = drawer::Key::shortcut(key, mods.shift, event.is_held)
            {
                self.drawer_input(key, window, cx);
            }
            cx.stop_propagation();
            return;
        }
        // 编辑框使用平台输入法。候选词确认、文本及编辑按键不得触发播放器操作。
        if self.panel.read(cx).editing(window) {
            if self.panel.read(cx).composing() {
                return;
            }
            match key {
                "escape" | "tab" => {
                    self.focus.focus(window, cx);
                    if key == "tab" {
                        self.cycle_focus(mods.shift, window, cx);
                    } else {
                        self.clear_focus(cx);
                    }
                    cx.notify();
                }
                "enter" => self.activate(Action::Panel(Choice::Apply), window, cx),
                _ => {
                    if !self.panel.update(cx, |p, cx| p.edit_key(event, window, cx)) {
                        return;
                    }
                }
            }
            cx.stop_propagation();
            return;
        }
        // 数字输入框与屏蔽词一样优先接收本地编辑，禁止按键透传到视频。
        if let Some(Action::Panel(Choice::Number(field, _))) = self.keyboard_focus {
            // Windows 在 KeyDown 未被消耗时才提交对应字符。数字交给当前
            // TextField 处理，避免截断 WM_CHAR 或在两个事件中重复插入。
            if self.panel.read(cx).number_composing(cx)
                || (key.len() == 1
                    && key.as_bytes()[0].is_ascii_digit()
                    && !mods.control
                    && !mods.platform
                    && !mods.alt)
            {
                return;
            }
            match key {
                "escape" => {
                    self.panel.update(cx, |p, _| p.draft = None);
                    self.clear_focus(cx);
                    self.focus.focus(window, cx);
                }
                "tab" => {
                    self.panel.update(cx, |p, cx| p.finish_number(cx));
                    self.focus.focus(window, cx);
                    self.cycle_focus(mods.shift, window, cx);
                }
                _ => self
                    .panel
                    .update(cx, |p, cx| p.number_key(event, window, cx)),
            }
            if field == panel::Number::Limit
                && matches!(key, "tab" | "up" | "down" | "pageup" | "pagedown" | "enter")
            {
                self.sync_chat_limit(cx);
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.keyboard_focus == Some(Action::Panel(Choice::Decoder))
            && self.decoder_key(event, window, cx)
        {
            cx.stop_propagation();
            return;
        }
        if self.combo_key(event, window, cx) {
            cx.stop_propagation();
            return;
        }
        if key == "o" {
            println!(
                "pin_key active={} repeated={} modifiers={} menu={} mini={} tick_ms={}",
                window.is_window_active() as u8,
                event.is_held as u8,
                modifiers(mods),
                self.menu as u8,
                (self.mode == Mode::Mini) as u8,
                native::tick_ms()
            );
        }
        if matches!(key, "f11" | "enter" | "f" | "escape")
            || (key == "p" && self.mode == Mode::Mini)
        {
            let source = if key == "enter" && self.keyboard_focus.is_some() {
                "focus"
            } else {
                key
            };
            self.trace_input(source, window, event.is_held, modifiers(mods));
        }
        if key == "left"
            && mods.alt
            && !mods.control
            && !mods.platform
            && !event.is_held
            && self.back.is_some()
        {
            let action = if self.ui.sidebar {
                Action::Sidebar
            } else if self.ui.more {
                Action::More
            } else {
                Action::Back
            };
            self.invoke(action, "shortcut", window, cx);
            cx.stop_propagation();
            return;
        }
        if self.ui.diagnostics
            && !self.menu
            && !self.ui.volume_open
            && self.ui.tracks.is_none()
            && self.keyboard_focus.is_none()
            && mods.control
            && !mods.shift
            && !mods.alt
            && !mods.platform
            && !event.is_held
            && self.media_shortcut(key, cx)
        {
            cx.stop_propagation();
            return;
        }
        if !self.menu
            && mods.control
            && !mods.shift
            && !mods.alt
            && !mods.platform
            && !event.is_held
            && key == "c"
            && self.layout(window).side > 0.
            && self.keyboard_focus == Some(Action::Panel(Choice::Messages))
            && self.panel.read(cx).has_selection()
        {
            self.activate(Action::Panel(Choice::Copy), window, cx);
            cx.stop_propagation();
            return;
        }
        if mods.control
            || mods.alt
            || mods.platform
            || (event.is_held && !matches!(key, "up" | "down"))
        {
            return;
        }
        if key == "f2"
            && !self.ui.more
            && !self.ui.sidebar
            && !mods.shift
            && !self.menu
            && !self.ui.volume_open
            && self.ui.tracks.is_none()
            && !matches!(self.keyboard_focus, Some(Action::Panel(Choice::Number(..))))
            && !self.closing
            && self.renderer.is_some()
            && self.capture_mode.is_none()
            && !self.dragging
            && self.ui.slider.is_none()
            && self.ui.volume_drag.is_none()
        {
            self.gamepad_command(gamepad::PadCommand::Controls, window, cx);
            cx.stop_propagation();
            return;
        }
        if !self.menu
            && !self.ui.more
            && !self.ui.sidebar
            && !self.ui.volume_open
            && self.ui.tracks.is_none()
            && matches!(key, "g" | "y")
            && let Some(key) = drawer::Key::shortcut(key, mods.shift, event.is_held)
        {
            self.drawer_input(key, window, cx);
            cx.stop_propagation();
            return;
        }
        if let Some(Action::Panel(Choice::Notice(id))) = self.keyboard_focus
            && matches!(key, "up" | "down" | "home" | "end")
        {
            self.focus_notice(id, key, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.keyboard_focus == Some(Action::Panel(Choice::Messages))
            && matches!(key, "up" | "down" | "home" | "end")
        {
            self.panel.update(cx, |p, cx| p.navigate(key, cx));
            if self.is_pattern {
                self.panel.read(cx).trace_chat_selection(key);
            }
            cx.stop_propagation();
            return;
        }
        if key == "tab" || ((self.menu || self.ui.more) && matches!(key, "up" | "down")) {
            self.gamepad.info.dismiss("tab");
            self.cycle_focus(mods.shift || key == "up", window, cx);
            self.last_input = Instant::now();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let action = match key {
            "escape" if self.ui.sidebar => Action::Sidebar,
            "escape" if self.ui.more => Action::More,
            "escape" if self.ui.volume_open => Action::VolumeMenu,
            "left" | "right" if self.ui.volume_open => {
                Action::Volume(if key == "left" { -1 } else { 1 })
            }
            "escape" | "p" if self.menu => Action::Menu,
            "escape" if self.ui.diagnostics => Action::Diagnostics,
            "space" | "enter" if self.keyboard_focus.is_some() => self.keyboard_focus.unwrap(),
            _ if self.ui.more || self.ui.sidebar => return,
            "left" | "right" if self.menu => {
                let direction = if key == "left" { -1 } else { 1 };
                match self.keyboard_focus {
                    Some(Action::Adjust(s, _)) => Action::Adjust(s, direction),
                    Some(Action::EffectMenu) => Action::Adjust(Setting::Style, direction),
                    _ => return,
                }
            }
            _ if self.menu => return,
            "o" if self.mode != Mode::Mini => Action::Pin,
            "i" => Action::Diagnostics,
            "f3" => Action::Capture(false),
            "f10" => Action::Capture(!mods.shift),
            "q" if self.station_labels().is_some() => Action::Quality,
            "l" if self.station_labels().is_some() => Action::Favorite,
            "n" if self.can_route() => Action::Route,
            #[cfg(feature = "dpi-test")]
            "f4" | "f5" | "f6" | "f7" => {
                let dpi = match key {
                    "f4" => 120,
                    "f5" => 192,
                    "f6" => 96,
                    _ => 144,
                };
                if let Err(e) = native::simulate_dpi(window, dpi, cx) {
                    eprintln!("模拟 DPI 失败 {e}");
                }
                return;
            }
            "escape" if self.mode != Mode::Normal => Action::Mode(Mode::Normal),
            "escape" if self.back.is_some() && self.keyboard_focus.is_none() => Action::Back,
            "escape" => {
                self.clear_focus(cx);
                cx.notify();
                return;
            }
            "p" => Action::Menu,
            // 控件激活、抽屉和编辑器已优先处理。没有选中项的弹层也不能把空格漏给播放页。
            "space" if self.key_target(window, cx) == KeyTarget::Player => Action::Pause,
            "d" | "f9" => Action::Danmaku,
            "m" => Action::Mute,
            "a" => Action::Output(true),
            "r" => Action::Output(false),
            "up" => Action::Volume(2),
            "down" => Action::Volume(-2),
            "w" | "f12" => Action::Mode(Mode::Fill),
            "t" | "f8" => Action::Mode(Mode::Mini),
            "f" | "f11" | "enter" => Action::Mode(Mode::Fullscreen),
            _ => return,
        };
        cx.stop_propagation();
        let source = if matches!(key, "enter" | "space") {
            "focus"
        } else {
            "shortcut"
        };
        self.invoke(action, source, window, cx);
    }

    pub(super) fn gamepad_command(
        &mut self,
        command: super::gamepad::PadCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use super::gamepad::PadCommand;
        self.interrupt_slide(cx);
        match command {
            PadCommand::Invoke(action) => {
                if !self.menu
                    && !self.ui.volume_open
                    && !self.ui.sidebar
                    && !self.ui.more
                    && self.ui.tracks.is_none()
                {
                    self.clear_focus(cx);
                }
                return self.invoke(action, "gamepad", window, cx);
            }
            PadCommand::Drawer(key) => return self.drawer_input(key, window, cx),
            PadCommand::Navigate { backwards } => self.cycle_focus(backwards, window, cx),
            PadCommand::ClearFocus => self.clear_focus(cx),
            PadCommand::Controls => {
                self.clear_focus(cx);
                self.gamepad.info.toggle(cx);
            }
        }
        self.activity.request(perf::Cause::Action);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windowed_focus_never_displaces_controls_or_a_newer_interaction() {
        let at = Instant::now();
        assert!(KeyTarget::Empty.restore(Some(at), at));
        assert!(!KeyTarget::Empty.restore(None, at));
        assert!(!KeyTarget::Empty.restore(Some(at), at + Duration::from_millis(1)));
        for target in [
            KeyTarget::Player,
            KeyTarget::Other,
            KeyTarget::Editor,
            KeyTarget::Popup,
            KeyTarget::Control,
            KeyTarget::Busy,
        ] {
            assert!(!target.restore(Some(at), at));
        }
    }
}
