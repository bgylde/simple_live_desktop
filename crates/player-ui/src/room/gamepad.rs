//! XInput 只读采样。窗口失活时取消任务，后台只在有效按下时将一条指令交回 UI。
use super::{
    Action, Room,
    controls::{Setting, Tracks},
    drawer::Key,
    native,
    panel::Choice,
};
use gpui::{Context, Task, Window};
use std::time::{Duration, Instant};
use windows::Win32::UI::{
    Input::XboxController::*,
    WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    },
};

mod info;
#[cfg(test)]
mod tests;

const POLL: Duration = Duration::from_millis(20);
const DISCOVER: Duration = Duration::from_secs(1);
const RELEASE: Duration = Duration::from_millis(48);
const MAX_AGE: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    A,
    B,
    X,
    Y,
    Menu,
    LeftTrigger,
    RightTrigger,
    LeftShoulder,
    RightShoulder,
    Up,
    Down,
    Left,
    Right,
}

/// 一次只处理一支手柄。松手后才允许下一次按下，接入、重连和焦点恢复同样适用。
#[derive(Default)]
struct Poller {
    slot: Option<u32>,
    released: Option<Instant>,
}

impl Poller {
    fn delay(&self) -> Duration {
        if self.slot.is_some() { POLL } else { DISCOVER }
    }

    fn sample(
        &mut self,
        foreground: bool,
        now: Instant,
        mut read: impl FnMut(u32) -> Option<XINPUT_GAMEPAD>,
    ) -> Option<Button> {
        if !foreground {
            *self = Self::default();
            return None;
        }
        let found = match self.slot {
            Some(slot) => read(slot).map(|pad| (slot, pad)),
            None => (0..XUSER_MAX_COUNT).find_map(|slot| read(slot).map(|pad| (slot, pad))),
        };
        let Some((slot, pad)) = found else {
            *self = Self::default();
            return None;
        };
        self.slot = Some(slot);
        let threshold = XINPUT_GAMEPAD_TRIGGER_THRESHOLD.0 as u8;
        let (lt, rt) = (pad.bLeftTrigger, pad.bRightTrigger);
        let button = match (pad.wButtons, lt > threshold, rt > threshold) {
            (XINPUT_GAMEPAD_BUTTON_FLAGS(0), false, false) => {
                self.released.get_or_insert(now);
                return None;
            }
            // 扳机在 30 至半程之间保持原状态，抑制噪声和慢按时的重复触发。
            (XINPUT_GAMEPAD_BUTTON_FLAGS(0), true, false) if lt >= 128 => Button::LeftTrigger,
            (XINPUT_GAMEPAD_BUTTON_FLAGS(0), false, true) if rt >= 128 => Button::RightTrigger,
            (XINPUT_GAMEPAD_BUTTON_FLAGS(0), true, false)
            | (XINPUT_GAMEPAD_BUTTON_FLAGS(0), false, true) => {
                if self
                    .released
                    .is_some_and(|t| now.saturating_duration_since(t) < RELEASE)
                {
                    self.released = None;
                }
                return None;
            }
            (XINPUT_GAMEPAD_A, false, false) => Button::A,
            (XINPUT_GAMEPAD_B, false, false) => Button::B,
            (XINPUT_GAMEPAD_X, false, false) => Button::X,
            (XINPUT_GAMEPAD_Y, false, false) => Button::Y,
            (XINPUT_GAMEPAD_START, false, false) => Button::Menu,
            (XINPUT_GAMEPAD_LEFT_SHOULDER, false, false) => Button::LeftShoulder,
            (XINPUT_GAMEPAD_RIGHT_SHOULDER, false, false) => Button::RightShoulder,
            (XINPUT_GAMEPAD_DPAD_UP, false, false) => Button::Up,
            (XINPUT_GAMEPAD_DPAD_DOWN, false, false) => Button::Down,
            (XINPUT_GAMEPAD_DPAD_LEFT, false, false) => Button::Left,
            (XINPUT_GAMEPAD_DPAD_RIGHT, false, false) => Button::Right,
            _ => {
                // 组合按键和未绑定按钮均须先完全松开，尤其不能误触 B 或关注。
                self.released = None;
                return None;
            }
        };
        (now.saturating_duration_since(self.released.take()?) >= RELEASE).then_some(button)
    }
}

#[derive(Clone, Copy)]
enum Pane {
    Player { station: bool },
    Settings,
    Effects,
    Tracks(Tracks),
    More,
    Sidebar,
    Volume,
    Drawer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PadCommand {
    Invoke(Action),
    Navigate { backwards: bool },
    Controls,
    Drawer(Key),
    ClearFocus,
}

impl Pane {
    fn command(self, button: Button, focus: Option<Action>) -> Option<PadCommand> {
        use Button::*;
        use PadCommand::{Invoke, Navigate};
        if let Self::Player { station } = self {
            return match button {
                A => Some(PadCommand::Controls),
                B if focus.is_some() => Some(PadCommand::ClearFocus),
                B => Some(Invoke(Action::Back)),
                X => Some(Invoke(Action::Danmaku)),
                Menu => Some(PadCommand::Drawer(Key::Menu)),
                Y => Some(PadCommand::Drawer(Key::Chat)),
                LeftTrigger if station => Some(Invoke(Action::Refresh)),
                RightTrigger if station => Some(Invoke(Action::Favorite)),
                Up | Down => Some(Invoke(Action::Volume(if button == Up { 2 } else { -2 }))),
                _ => None,
            };
        }
        if matches!(self, Self::Drawer) {
            return Some(PadCommand::Drawer(match button {
                A => Key::Select,
                B => Key::Back,
                Menu => Key::Menu,
                Y => Key::Chat,
                Up => Key::Up,
                Down => Key::Down,
                Left => Key::Left,
                Right => Key::Right,
                _ => return None,
            }));
        }
        // 菜单内只接受当前菜单的焦点，避免旧焦点执行其他窗口动作。
        let direction = if button == Left { -1 } else { 1 };
        let action = match (self, button, focus) {
            (Self::Effects, B, _) => Action::EffectMenu,
            (Self::Effects | Self::Settings, B | Menu, _) => Action::Menu,
            (Self::Volume, B | Menu, _) => Action::VolumeMenu,
            (Self::Tracks(kind), B | Menu, _) => Action::Tracks(kind),
            (Self::More, B | Menu, _) => Action::More,
            (Self::Sidebar, B | Menu, _) => Action::Sidebar,
            (Self::More, A, Some(a @ Action::Tracks(_))) => a,
            (Self::Sidebar, A, Some(a @ (Action::Sidebar | Action::Tab(_) | Action::Panel(_)))) => {
                a
            }
            (Self::Settings, Left | Right, Some(Action::Adjust(setting, _))) => {
                Action::Adjust(setting, direction)
            }
            (Self::Settings, Left | Right, Some(Action::EffectMenu)) => {
                Action::Adjust(Setting::Style, direction)
            }
            (Self::Volume, Left | Right, _) => Action::Volume(direction),
            (_, Up | Down | Left | Right, _) => {
                return Some(Navigate {
                    backwards: matches!(button, Up | Left),
                });
            }
            (
                Self::Settings,
                A,
                Some(
                    a @ (Action::Adjust(..)
                    | Action::EffectMenu
                    | Action::MenuToggle
                    | Action::Reset
                    | Action::Menu),
                ),
            ) => a,
            (Self::Volume, A, Some(a @ (Action::Mute | Action::VolumeMenu))) => a,
            (Self::Effects, A, Some(a @ Action::Effect(_))) => a,
            (Self::Tracks(kind), A, Some(a @ Action::Pick(selected, _))) if selected == kind => a,
            (_, A, None) => return Some(Navigate { backwards: false }),
            _ => return None,
        };
        Some(Invoke(action))
    }
}

fn read(slot: u32) -> Option<XINPUT_GAMEPAD> {
    let mut state = XINPUT_STATE::default();
    // SAFETY: slot 是 XInput 的合法索引；state 独占可写，系统调用不保留指针。
    let status = unsafe { XInputGetState(slot, &mut state) };
    (status == 0).then_some(state.Gamepad)
}

fn foreground(target: usize) -> bool {
    // SAFETY: target 仅用于比较。pid 由本次调用独占，系统不会保存其指针。
    unsafe {
        let hwnd = GetForegroundWindow();
        let mut pid = 0;
        hwnd.0 as usize == target
            && !hwnd.is_invalid()
            && GetWindowThreadProcessId(hwnd, Some(&mut pid)) != 0
            && pid == std::process::id()
            && IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
    }
}

fn accepts(
    active: bool,
    visible: bool,
    foreground: bool,
    same_window: bool,
    age: Duration,
) -> bool {
    active && visible && foreground && same_window && age <= MAX_AGE
}

/// 仅在当前可见、活动窗口中监听。调用方在失活、隐藏或切换视图时丢弃 Task，
/// 恢复后重新监听。后台只等待下一次有效按下，控件焦点由各个界面在 handler 内判断。
pub fn watch_gamepad<T: 'static>(
    window: &Window,
    cx: &Context<T>,
    handler: fn(&mut T, Button, &mut Window, &mut Context<T>),
) -> Option<Task<()>> {
    if !window.is_window_active() || !window.is_visible() {
        return None;
    }
    let target = native::handle(window).ok()?.0 as usize;
    Some(cx.spawn_in(window, async move |this, cx| {
        let mut poller = Poller::default();
        loop {
            let executor = cx.background_executor().clone();
            let (next, button, at) = cx
                .background_executor()
                .spawn(async move {
                    loop {
                        let now = Instant::now();
                        if let Some(button) = poller.sample(foreground(target), now, read) {
                            break (poller, button, now);
                        }
                        executor.timer(poller.delay()).await;
                    }
                })
                .await;
            poller = next;
            let result = cx.update(|window, cx| {
                this.update(cx, |view, cx| {
                    // 采样后可能发生窗口切换或销毁。核对 HWND、前台进程及事件时效。
                    if accepts(
                        window.is_window_active(),
                        window.is_visible(),
                        foreground(target),
                        native::handle(window).is_ok_and(|h| h.0 as usize == target),
                        at.elapsed(),
                    ) {
                        handler(view, button, window, cx);
                    }
                })
            });
            if !matches!(result, Ok(Ok(()))) {
                break;
            }
        }
    }))
}

#[derive(Default)]
pub(super) struct Gamepad {
    _observers: Option<[gpui::Subscription; 2]>,
    task: Option<Task<()>>,
    pub(super) info: info::Info,
}

impl Gamepad {
    pub(super) fn new(enabled: bool, window: &mut Window, cx: &Context<Room>) -> Self {
        let mut gamepad = Self::default();
        if enabled {
            let activation = cx.observe_window_activation(window, |room, window, cx| {
                // 失焦时停止 XInput 采样，不替代用户关闭信息条或打断侧栏返回路径。
                room.gamepad.info.activation(window.is_window_active());
                room.gamepad.sync(window, cx);
            });
            let visibility = cx.observe_window_visibility(window, |room, _, window, cx| {
                room.gamepad.sync(window, cx);
            });
            gamepad._observers = Some([activation, visibility]);
            gamepad.sync(window, cx);
        }
        gamepad
    }

    fn sync(&mut self, window: &Window, cx: &Context<Room>) {
        if !window.is_window_active() || !window.is_visible() {
            self.task = None;
            return;
        }
        if self.task.is_none() {
            self.task = watch_gamepad(window, cx, Self::handle);
        }
    }

    fn handle(room: &mut Room, button: Button, window: &mut Window, cx: &mut Context<Room>) {
        if !room.focus.is_focused(window)
            || room.panel.read(cx).editing(window)
            || matches!(room.keyboard_focus, Some(Action::Panel(Choice::Number(..))))
            || room.closing
            || room.renderer.is_none()
            || room.capture_mode.is_some()
            || room.dragging
            || room.ui.slider.is_some()
            || room.ui.volume_drag.is_some()
        {
            return;
        }
        let pane = if room.ui.drawer.is_some() {
            Pane::Drawer
        } else if room.ui.sidebar {
            Pane::Sidebar
        } else if room.ui.more {
            Pane::More
        } else if room.ui.volume_open {
            Pane::Volume
        } else if let Some(kind) = room.ui.tracks {
            Pane::Tracks(kind)
        } else if room.menu && room.ui.effect_open {
            Pane::Effects
        } else if room.menu {
            Pane::Settings
        } else {
            Pane::Player {
                station: room.station_labels().is_some(),
            }
        };
        if let Some(command) = pane.command(button, room.keyboard_focus) {
            room.gamepad_command(command, window, cx);
        }
    }
}
