//! 只处理从画面空白区开始并在该区结束的点击。GPUI 负责系统双击间隔和距离。

use super::*;
use gpui::{ClickEvent, Pixels, Point};

#[derive(Clone, Copy, PartialEq)]
struct VideoUi {
    controls: bool,
    diagnostics: bool,
    mode: Mode,
    menu: bool,
    paused: bool,
}

#[derive(Default)]
pub(super) struct Pointer {
    pub(super) cursor: native::VideoCursor,
    hidden_at: Option<Point<Pixels>>,
    visible_on_press: bool,
    blocked: bool,
    first_tap: bool,
    traced: Option<VideoUi>,
}

#[derive(Debug, PartialEq)]
enum Hit {
    Controls,
    Invoke(Action),
}

fn displaced(a: Point<Pixels>, b: Point<Pixels>) -> bool {
    (a.x - b.x).abs() > px(4.) || (a.y - b.y).abs() > px(4.)
}

fn idle_video(state: State, controls: bool, ui: &controls::UiState, busy: bool) -> bool {
    state == State::Playing
        && !controls
        && !busy
        && !ui.diagnostics
        && ui.drawer.is_none()
        && !ui.volume_open
        && !ui.more
        && !ui.sidebar
        && ui.volume_drag.is_none()
        && ui.tracks.is_none()
        && ui.slider.is_none()
}

impl Pointer {
    pub(super) fn press(&mut self, visible: bool) {
        // 记录按下之前画面上的状态。按下事件本身也会更新自动隐藏计时器。
        self.visible_on_press = visible;
        self.blocked = false;
    }

    pub(super) fn blocked(&self) -> bool {
        self.blocked
    }

    pub(super) fn block(&mut self) {
        self.blocked = true;
        self.first_tap = false;
    }

    pub(super) fn reset(&mut self) {
        self.first_tap = false;
        self.hidden_at = None;
    }

    pub(super) fn hidden(&self) -> bool {
        self.hidden_at.is_some()
    }

    pub(super) fn motion(&mut self, position: Point<Pixels>) {
        // 同一位置的移动消息和轻微抖动不能立即唤回刚收起的控制栏。
        if self.hidden_at.is_some_and(|p| displaced(p, position)) {
            self.hidden_at = None;
        }
    }

    fn click(&mut self, event: &ClickEvent, mode: Mode, dismiss: Option<Action>) -> Option<Hit> {
        let first = std::mem::take(&mut self.first_tap);
        if self.blocked {
            return None;
        }
        let secondary = match event {
            ClickEvent::Mouse(m) => {
                if m.down.button != m.up.button || displaced(m.down.position, m.up.position) {
                    return None;
                }
                match m.up.button {
                    MouseButton::Left => false,
                    MouseButton::Right => true,
                    _ => return None,
                }
            }
            ClickEvent::Touch(t) => t.long_press,
            ClickEvent::Keyboard(_) => return None,
        };
        if secondary {
            return Some(Hit::Invoke(Action::Diagnostics));
        }
        if let Some(action) = dismiss {
            return Some(Hit::Invoke(action));
        }
        match event.click_count() {
            1 => {
                self.first_tap = true;
                self.hidden_at = self.visible_on_press.then(|| event.position());
                Some(Hit::Controls)
            }
            // 全窗口共享点击计数。前一次点击控件或收起菜单，不能算作画面双击。
            2 if first => Some(Hit::Invoke(Action::Mode(if mode == Mode::Mini {
                Mode::Normal
            } else {
                Mode::Fullscreen
            }))),
            _ => None,
        }
    }
}

impl Room {
    pub(super) fn sync_video_cursor(
        &mut self,
        controls: bool,
        layout: Layout,
        window: &Window,
        cx: &App,
    ) {
        let busy = self.closing
            || self.menu
            || self.dragging
            || self.slide.is_some()
            || self.capture_mode.is_some()
            || self.gamepad.info.shown()
            || !self.visible
            || self.occluded();
        let idle = idle_video(self.session.state(), controls, &self.ui, busy);
        self.pointer.cursor.sync(idle, window, layout, cx);
    }

    pub(super) fn video_click(
        &mut self,
        event: &ClickEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ui.drawer.is_some() || self.capture_mode.is_some() || self.closing {
            return;
        }
        let dismiss = self
            .ui
            .tracks
            .map(Action::Tracks)
            .or(self.ui.more.then_some(Action::More))
            .or(self.ui.volume_open.then_some(Action::VolumeMenu))
            .or(self.menu.then_some(Action::Menu))
            .or(self.ui.diagnostics.then_some(Action::Diagnostics));
        match self.pointer.click(event, self.mode, dismiss) {
            Some(Hit::Controls) => {
                self.last_input = Instant::now();
                self.activity.request(perf::Cause::Pointer);
                cx.notify();
            }
            Some(Hit::Invoke(action)) => {
                if matches!(action, Action::Mode(_)) {
                    self.trace_input("double", w, false, 0);
                }
                self.activate(action, w, cx);
            }
            None => return,
        }
        cx.stop_propagation();
    }

    /// 仅合成画面启用，记录渲染时的实际状态变化，不打印鼠标位置及用户内容。
    pub(super) fn trace_video_ui(&mut self, controls: bool) {
        let state = VideoUi {
            controls,
            diagnostics: self.ui.diagnostics,
            mode: self.mode,
            menu: self.menu,
            paused: self.paused(),
        };
        if self.pointer.traced != Some(state) {
            self.pointer.traced = Some(state);
            println!(
                "video_ui controls={} diagnostics={} mode={:?} menu={} paused={}",
                controls as u8,
                state.diagnostics as u8,
                state.mode,
                state.menu as u8,
                state.paused as u8
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{MouseClickEvent, MouseDownEvent, MouseUpEvent, point};

    #[test]
    fn cursor_stays_available_for_pauses_popups_drags_and_recovery() {
        let mut ui = controls::UiState::default();
        assert!(idle_video(State::Playing, false, &ui, false));
        assert!(!idle_video(State::Playing, true, &ui, false));
        assert!(!idle_video(State::Playing, false, &ui, true));
        for state in [
            State::Paused,
            State::Opening,
            State::Reconnecting,
            State::Buffering,
            State::Failed,
        ] {
            assert!(!idle_video(state, false, &ui, false));
        }
        ui.diagnostics = true;
        assert!(!idle_video(State::Playing, false, &ui, false));
        ui.diagnostics = false;
        ui.tracks = Some(controls::Tracks::Quality);
        assert!(!idle_video(State::Playing, false, &ui, false));
        ui.tracks = None;
        ui.volume_open = true;
        assert!(!idle_video(State::Playing, false, &ui, false));
        ui.volume_open = false;
        ui.volume_drag = Some(12.);
        assert!(!idle_video(State::Playing, false, &ui, false));
    }

    fn mouse(button: MouseButton, click_count: usize, travel: f32) -> ClickEvent {
        ClickEvent::Mouse(MouseClickEvent {
            down: MouseDownEvent {
                button,
                click_count,
                ..Default::default()
            },
            up: MouseUpEvent {
                button,
                click_count,
                position: point(px(travel), px(0.)),
                ..Default::default()
            },
        })
    }

    #[test]
    fn tap_uses_drawn_visibility_and_small_motion_keeps_controls_hidden() {
        let mut p = Pointer::default();
        let tap = mouse(MouseButton::Left, 1, 0.);
        p.press(true);
        assert_eq!(p.click(&tap, Mode::Normal, None), Some(Hit::Controls));
        p.motion(point(px(2.), px(1.)));
        assert!(p.hidden());
        p.press(false);
        assert_eq!(p.click(&tap, Mode::Normal, None), Some(Hit::Controls));
        assert!(!p.hidden());
        p.press(true);
        assert_eq!(p.click(&tap, Mode::Normal, None), Some(Hit::Controls));
        p.motion(point(px(5.), px(1.)));
        assert!(!p.hidden());
    }

    #[test]
    fn mini_double_tap_restores_and_other_modes_use_fullscreen_toggle() {
        for mode in [Mode::Mini, Mode::Normal, Mode::Fill, Mode::Fullscreen] {
            let mut p = Pointer::default();
            assert_eq!(
                p.click(&mouse(MouseButton::Left, 1, 0.), mode, None),
                Some(Hit::Controls)
            );
            let action = p.click(&mouse(MouseButton::Left, 2, 0.), mode, None);
            let target = if mode == Mode::Mini {
                Mode::Normal
            } else {
                Mode::Fullscreen
            };
            assert_eq!(action, Some(Hit::Invoke(Action::Mode(target))));
        }
    }

    #[test]
    fn controls_drags_and_dismissals_do_not_start_video_double_clicks() {
        let mut p = Pointer::default();
        let click = |p: &mut Pointer, button, count, travel, dismiss| {
            p.click(&mouse(button, count, travel), Mode::Normal, dismiss)
        };
        use MouseButton::{Left, Middle, Right};
        p.block();
        assert_eq!(click(&mut p, Right, 1, 0., None), None);
        p.press(true);
        assert_eq!(click(&mut p, Left, 1, 8., None), None);
        assert_eq!(click(&mut p, Right, 1, 12., None), None);
        assert_eq!(click(&mut p, Middle, 1, 0., None), None);
        assert_eq!(
            click(&mut p, Right, 1, 0., None),
            Some(Hit::Invoke(Action::Diagnostics))
        );
        for popup in [Action::Diagnostics, Action::VolumeMenu, Action::Menu] {
            assert_eq!(
                click(&mut p, Left, 1, 0., Some(popup)),
                Some(Hit::Invoke(popup))
            );
            assert_eq!(click(&mut p, Left, 2, 0., None), None);
        }
    }
}
