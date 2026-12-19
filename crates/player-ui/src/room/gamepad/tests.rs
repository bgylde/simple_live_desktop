//! 只注入数据结构和虚拟时间，不触碰硬件、窗口或系统输入。
use super::*;

fn pad(buttons: XINPUT_GAMEPAD_BUTTON_FLAGS) -> XINPUT_GAMEPAD {
    XINPUT_GAMEPAD {
        wButtons: buttons,
        ..Default::default()
    }
}

fn trigger(left: u8, right: u8) -> XINPUT_GAMEPAD {
    XINPUT_GAMEPAD {
        bLeftTrigger: left,
        bRightTrigger: right,
        ..Default::default()
    }
}

#[test]
fn injected_buttons_fire_once_and_never_repeat_while_held() {
    for (input, expected) in [
        (pad(XINPUT_GAMEPAD_A), Button::A),
        (pad(XINPUT_GAMEPAD_B), Button::B),
        (pad(XINPUT_GAMEPAD_X), Button::X),
        (pad(XINPUT_GAMEPAD_Y), Button::Y),
        (pad(XINPUT_GAMEPAD_START), Button::Menu),
        (pad(XINPUT_GAMEPAD_LEFT_SHOULDER), Button::LeftShoulder),
        (pad(XINPUT_GAMEPAD_RIGHT_SHOULDER), Button::RightShoulder),
        (pad(XINPUT_GAMEPAD_DPAD_UP), Button::Up),
        (pad(XINPUT_GAMEPAD_DPAD_DOWN), Button::Down),
        (pad(XINPUT_GAMEPAD_DPAD_LEFT), Button::Left),
        (pad(XINPUT_GAMEPAD_DPAD_RIGHT), Button::Right),
        (trigger(128, 0), Button::LeftTrigger),
        (trigger(0, 255), Button::RightTrigger),
    ] {
        let mut poller = Poller::default();
        let start = Instant::now();
        let mut tick =
            |ms, button| poller.sample(true, start + Duration::from_millis(ms), |_| Some(button));
        assert_eq!(tick(0, input), None);
        assert_eq!(tick(20, XINPUT_GAMEPAD::default()), None);
        assert_eq!(tick(100, input), Some(expected));
        assert_eq!(tick(30_000, input), None);
        assert_eq!(tick(30_020, XINPUT_GAMEPAD::default()), None);
        assert_eq!(tick(30_040, input), None);
        assert_eq!(tick(30_060, XINPUT_GAMEPAD::default()), None);
        assert_eq!(tick(30_160, input), Some(expected));
    }
}

#[test]
fn slow_trigger_chords_and_release_noise() {
    let mut poller = Poller::default();
    let start = Instant::now();
    let mut tick =
        |ms, input| poller.sample(true, start + Duration::from_millis(ms), |_| Some(input));
    assert_eq!(tick(0, trigger(0, 0)), None);
    assert_eq!(tick(80, trigger(0, 85)), None);
    assert_eq!(tick(130, trigger(0, 129)), Some(Button::RightTrigger));
    assert_eq!(tick(180, trigger(0, 95)), None);
    assert_eq!(tick(260, trigger(0, 170)), None);
    assert_eq!(tick(310, trigger(0, 24)), None);
    assert_eq!(tick(330, trigger(0, 52)), None);
    assert_eq!(tick(470, trigger(0, 160)), None);
    assert_eq!(tick(490, trigger(0, 0)), None);
    assert_eq!(tick(600, trigger(190, 200)), None);
    assert_eq!(tick(670, trigger(190, 0)), None);
    assert_eq!(tick(690, trigger(0, 0)), None);
    assert_eq!(tick(800, pad(XINPUT_GAMEPAD_B | XINPUT_GAMEPAD_X)), None);
    assert_eq!(tick(860, pad(XINPUT_GAMEPAD_B)), None);
    assert_eq!(tick(900, pad(XINPUT_GAMEPAD_BUTTON_FLAGS(0))), None);
    assert_eq!(
        tick(980, pad(XINPUT_GAMEPAD_LEFT_SHOULDER | XINPUT_GAMEPAD_A)),
        None
    );
    assert_eq!(tick(1040, pad(XINPUT_GAMEPAD_LEFT_SHOULDER)), None);
}

#[test]
fn shoulder_navigation_never_changes_the_player_or_its_menus() {
    for pane in [
        Pane::Player { station: true },
        Pane::Player { station: false },
        Pane::Settings,
        Pane::Volume,
        Pane::Drawer,
        Pane::More,
        Pane::Sidebar,
        Pane::Effects,
        Pane::Tracks(Tracks::Quality),
    ] {
        for shoulder in [Button::LeftShoulder, Button::RightShoulder] {
            assert_eq!(pane.command(shoulder, None), None);
            assert_eq!(
                pane.command(shoulder, Some(Action::Adjust(Setting::Area, 1))),
                None
            );
        }
    }
}

#[test]
fn disconnected_and_background_windows_do_no_active_polling() {
    let mut poller = Poller::default();
    let start = Instant::now();
    let mut reads = 0;
    assert_eq!(
        poller.sample(true, start, |_| {
            reads += 1;
            None
        }),
        None
    );
    assert_eq!(reads, XUSER_MAX_COUNT);
    assert_eq!(poller.delay(), DISCOVER);
    poller.sample(true, start, |slot| {
        (slot == 2).then(XINPUT_GAMEPAD::default)
    });
    assert_eq!(poller.delay(), POLL);
    let now = start + RELEASE;
    assert_eq!(
        poller.sample(true, now, |slot| {
            assert_eq!(slot, 2);
            Some(pad(XINPUT_GAMEPAD_B))
        }),
        Some(Button::B)
    );
    assert_eq!(poller.sample(true, now, |_| None), None);
    assert_eq!(poller.delay(), DISCOVER);
    assert_eq!(
        poller.sample(true, now + RELEASE, |_| Some(pad(XINPUT_GAMEPAD_B))),
        None
    );
    poller.sample(true, now + RELEASE, |_| Some(XINPUT_GAMEPAD::default()));
    assert_eq!(
        poller.sample(false, now + RELEASE * 2, |_| unreachable!()),
        None
    );
    assert_eq!(
        poller.sample(true, now + RELEASE * 3, |_| Some(pad(XINPUT_GAMEPAD_B))),
        None
    );
}

#[test]
fn native_foreground_gpui_activation_window_identity_and_freshness_all_required() {
    assert!(accepts(true, true, true, true, MAX_AGE));
    assert!(!accepts(false, true, true, true, Duration::ZERO));
    assert!(!accepts(true, false, true, true, Duration::ZERO));
    assert!(!accepts(true, true, false, true, Duration::ZERO));
    assert!(!accepts(true, true, true, false, Duration::ZERO));
    assert!(!accepts(true, true, true, true, MAX_AGE + POLL));
}

#[test]
fn uwp_bindings_guard_station_only_commands() {
    use PadCommand::{Controls, Drawer, Invoke};
    let player = Pane::Player { station: true };
    for (button, command) in [
        (Button::A, Controls),
        (Button::B, Invoke(Action::Back)),
        (Button::X, Invoke(Action::Danmaku)),
        (Button::Y, Drawer(Key::Chat)),
        (Button::Menu, Drawer(Key::Menu)),
        (Button::LeftTrigger, Invoke(Action::Refresh)),
        (Button::RightTrigger, Invoke(Action::Favorite)),
    ] {
        assert_eq!(player.command(button, None), Some(command));
    }
    let local = Pane::Player { station: false };
    for button in [Button::LeftTrigger, Button::RightTrigger] {
        assert_eq!(local.command(button, None), None);
    }
    assert_eq!(
        Pane::Drawer.command(Button::B, None),
        Some(Drawer(Key::Back))
    );
    assert_eq!(
        player.command(Button::B, Some(Action::Pause)),
        Some(PadCommand::ClearFocus)
    );
}

#[test]
fn popup_navigation_cannot_invoke_stale_or_unrelated_actions() {
    use PadCommand::Invoke;
    for pane in [
        Pane::Volume,
        Pane::More,
        Pane::Sidebar,
        Pane::Settings,
        Pane::Effects,
        Pane::Tracks(Tracks::Quality),
    ] {
        assert_eq!(pane.command(Button::RightTrigger, None), None);
        assert_eq!(pane.command(Button::LeftTrigger, None), None);
        assert_eq!(pane.command(Button::A, Some(Action::Back)), None);
        assert_eq!(
            pane.command(Button::Down, None),
            Some(PadCommand::Navigate { backwards: false })
        );
    }
    assert_eq!(
        Pane::More.command(Button::B, None),
        Some(Invoke(Action::More))
    );
    assert_eq!(
        Pane::Sidebar.command(Button::B, Some(Action::Tab(1))),
        Some(Invoke(Action::Sidebar))
    );
    assert_eq!(
        Pane::More.command(Button::A, Some(Action::Tracks(Tracks::Quality))),
        Some(Invoke(Action::Tracks(Tracks::Quality)))
    );
    assert_eq!(
        Pane::Effects.command(Button::B, None),
        Some(Invoke(Action::EffectMenu))
    );
    assert_eq!(
        Pane::Settings.command(Button::B, None),
        Some(Invoke(Action::Menu))
    );
    assert_eq!(
        Pane::Settings.command(Button::Left, Some(Action::Adjust(Setting::Area, 1))),
        Some(Invoke(Action::Adjust(Setting::Area, -1)))
    );
    assert_eq!(
        Pane::Tracks(Tracks::Quality).command(Button::A, Some(Action::Pick(Tracks::Route, 0))),
        None
    );
}

#[test]
fn fullscreen_drawer_does_not_depend_on_visible_tabs_or_dispatch_station_shortcuts() {
    let player = Pane::Player { station: false };
    assert_eq!(
        player.command(Button::Y, None),
        Some(PadCommand::Drawer(Key::Chat))
    );
    for (button, key) in [
        (Button::A, Key::Select),
        (Button::Up, Key::Up),
        (Button::Down, Key::Down),
        (Button::Left, Key::Left),
        (Button::Right, Key::Right),
        (Button::Menu, Key::Menu),
        (Button::Y, Key::Chat),
    ] {
        assert_eq!(
            Pane::Drawer.command(button, Some(Action::Back)),
            Some(PadCommand::Drawer(key))
        );
    }
    for button in [Button::LeftTrigger, Button::RightTrigger, Button::X] {
        assert_eq!(Pane::Drawer.command(button, None), None);
    }
}
