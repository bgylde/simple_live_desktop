pub(super) mod combo;
mod media;
mod responsive;
mod settings;
mod volume;

use std::time::{Duration, Instant};

use gpui::{
    ClickEvent, Context, CursorStyle, Div, MouseButton, Rgba, Role, ScrollHandle, Stateful, Window,
    div, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba,
};

use super::{Layout, Mode, Room, native, panel::Choice};
use player_core::State;
pub(super) use responsive::TRACK_ACTIONS;
pub(super) use settings::Setting;

#[derive(Default)]
pub(super) struct UiState {
    pub drawer: Option<super::drawer::Drawer>,
    pub scroll: ScrollHandle,
    pub diagnostics: bool,
    pub(super) media_selection: Option<media::Selection>,
    pub(super) media_trace: std::cell::Cell<Option<u64>>,
    pub effect_open: bool,
    pub volume_open: bool,
    pub volume_drag: Option<f32>,
    volume_hint: Option<volume::Hint>,
    pub slider: Option<(Setting, f32, f32)>,
    pub pinned: bool,
    pub tracks: Option<Tracks>,
    pub more: bool,
    pub sidebar: bool,
    pub chat_at: Option<Instant>,
    pub chat_revision: Option<(u64, u64)>,
}

impl UiState {
    pub(super) fn chat_due(&self, generation: u64) -> bool {
        self.chat_revision.is_none_or(|(g, _)| g != generation)
            || self
                .chat_at
                .is_none_or(|at| at.elapsed() >= Duration::from_millis(250))
    }

    #[cfg(feature = "client")]
    pub(super) fn station_chat_due(&self, stamp: (u64, u64), shown: bool) -> bool {
        shown && self.chat_revision != Some(stamp) && self.chat_due(stamp.0)
    }
}

#[cfg(all(test, feature = "client"))]
#[test]
fn idle_chat_flushes_once_after_throttle_even_if_no_more_messages_arrive() {
    let mut ui = UiState {
        chat_at: Some(Instant::now()),
        chat_revision: Some((4, 10)),
        ..Default::default()
    };
    let stamp = (4, 11);
    assert!(!ui.station_chat_due(stamp, true));
    ui.chat_at = Some(Instant::now() - Duration::from_millis(251));
    assert!(!ui.station_chat_due(stamp, false));
    assert!(ui.station_chat_due(stamp, true));
    ui.chat_revision = Some(stamp);
    assert!(!ui.station_chat_due(stamp, true));
    assert!(ui.station_chat_due((5, 11), true));
}

use crate::cli::Theme;
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum Tracks {
    Quality,
    Route,
}

impl Tracks {
    fn label(self) -> &'static str {
        match self {
            Self::Quality => "清晰度",
            Self::Route => "线路",
        }
    }
}

pub use crate::palette::Palette;

impl Palette {
    pub fn new(theme: Theme, window: &Window) -> Self {
        Self::from_system(theme, window, native::contrast_colors(), native::opaque)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Pause,
    Menu,
    Danmaku,
    MenuToggle,
    Adjust(Setting, i8),
    Preset(Setting, u16),
    Effect(simple_live_danmaku::Effect),
    EffectMenu,
    Reset,
    Diagnostics,
    Pin,
    Capture(bool),
    Route,
    Quality,
    Tracks(Tracks),
    More,
    Sidebar,
    Pick(Tracks, usize),
    Favorite,
    Refresh,
    Share,
    Browser,
    DirectLink,
    CopyError,
    Close,
    Back,
    Decoder(player_core::DecoderMode),
    Panel(Choice),
    Mute,
    Volume(i8),
    VolumeMenu,
    SetVolume(u8),
    Output(bool),
    Mode(Mode),
    Tab(usize),
}

impl Action {
    // 小窗按 50% / 6 秒绘制，普通窗口的样式偏好保持不变。开关独立于样式。
    pub(super) fn available_in(self, mode: Mode) -> bool {
        mode != Mode::Mini
            || !matches!(
                self,
                Self::Menu
                    | Self::Sidebar
                    | Self::More
                    | Self::Adjust(..)
                    | Self::Preset(..)
                    | Self::EffectMenu
                    | Self::Effect(_)
                    | Self::Reset
            )
    }
}

use simple_live_fluent::Tip;

fn icon(glyph: &'static str) -> Div {
    simple_live_fluent::glyph(glyph, 17.)
}

fn danmaku_switch(video_w: f32, mode: Mode, enabled: bool) -> (f32, Option<&'static str>) {
    // 按视频区 DIP 判断，侧栏和 DPI 变化不占用右侧按钮的空间。普通控制栏
    // 跟随铺满按钮的断点，小窗仅保留播放、弹幕和退出三个操作。
    let minimum = if mode == Mode::Mini { 240. } else { 460. };
    if video_w < minimum {
        return (50., None);
    }
    (
        110.,
        Some(if enabled {
            "开启弹幕"
        } else {
            "关闭弹幕"
        }),
    )
}

fn unavailable(label: &'static str, glyph: &'static str, compact: bool) -> Stateful<Div> {
    let tip = if label == "截图" {
        "等待有效视频帧后截图"
    } else {
        "播放器演示未接入站点业务"
    };
    div()
        .id(label)
        .aria_label(label)
        .aria_description(tip)
        .flex()
        .items_center()
        .justify_center()
        .px(px(9.))
        .gap(px(6.))
        .h(px(36.))
        .tooltip(move |_, cx| cx.new(|_| Tip(tip)).into())
        .when(!glyph.is_empty(), |el| el.child(icon(glyph)))
        .when(!compact, |el| el.child(label))
}

impl Room {
    pub(super) fn station_labels(&self) -> Option<(&str, usize, bool)> {
        #[cfg(feature = "client")]
        if let Some(s) = &self.station {
            return Some((
                &s.station.qualities[s.quality].label,
                s.route + 1,
                s.station.favorite,
            ));
        }
        None
    }
    pub(super) fn can_route(&self) -> bool {
        if self.station_labels().is_some() {
            return true;
        }
        self.live
            .as_ref()
            .is_some_and(|l| l.can_switch() || self.session.state() == State::Failed)
    }

    fn button(&self, action: Action, label: &'static str, cx: &Context<Self>) -> Stateful<Div> {
        self.styled_button(action, label, self.palette.hover, self.palette.selected, cx)
    }

    // 仅直接覆盖视频的控制条使用白色半透明反馈。菜单和命令栏沿用主题表面色。
    fn video_button(
        &self,
        action: Action,
        label: &'static str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        self.styled_button(action, label, rgba(0xffffff30), rgba(0xffffff52), cx)
    }

    fn styled_button(
        &self,
        action: Action,
        label: &'static str,
        hover: Rgba,
        pressed: Rgba,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let selected = matches!(
            action,
            Action::MenuToggle
                | Action::Adjust(..)
                | Action::Effect(_)
                | Action::EffectMenu
                | Action::Reset
                | Action::Capture(_)
                | Action::Diagnostics
        ) || (action == Action::Menu && self.menu);
        let border = if selected || self.palette.high_contrast {
            self.palette.accent
        } else {
            rgb(0xffffff)
        };
        simple_live_fluent::button(label, label, hover, pressed)
            .px_0()
            .when(self.keyboard_focus == Some(action), |el| {
                el.aria_active_descendant()
            })
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.))
            .border_2()
            .border_color(if self.keyboard_focus == Some(action) {
                border
            } else {
                rgba(0)
            })
            .w(px(40.))
            .h(px(36.))
            .cursor_pointer()
            .tooltip(move |_, cx| cx.new(|_| Tip(label)).into())
            .on_click(cx.listener(move |room, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                if action == Action::Mode(Mode::Fullscreen) {
                    room.trace_input("button", window, false, 0);
                }
                room.clear_focus(cx);
                room.activate(action, window, cx);
            }))
    }

    pub(super) fn frame_info(&self, layout: Layout, cx: &Context<Self>) -> Div {
        let state = self.session.state();
        let inset = if self.gamepad.info.shown() { 72. } else { 0. };
        if let Some(live) = &self.live
            && let Some(msg) = live.message(state)
        {
            let status = div()
                .absolute()
                .top(px(10. + inset))
                .left(px(10.))
                .max_w(px(layout.video_w - 20.))
                .flex()
                .gap(px(6.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(5.))
                .bg(rgb(0x10161f))
                .text_color(rgb(0xffffff));
            if state == State::Failed {
                let code = live.error_code();
                return status
                    .flex_col()
                    .w(px((layout.video_w - 20.).min(340.)))
                    .child(msg)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(rgb(0xd6e4f2))
                                    .child(code.clone().unwrap_or_default()),
                            )
                            .when(code.is_some(), |el| {
                                el.child(
                                    self.button(Action::CopyError, "复制错误码", cx)
                                        .w(px(52.))
                                        .child("复制"),
                                )
                            })
                            .child(
                                self.button(Action::Route, "重试 (N)", cx)
                                    .bg(rgb(0x215a9b))
                                    .w(px(52.))
                                    .child("重试"),
                            ),
                    );
            }
            let label = if matches!(
                state,
                State::Opening | State::Buffering | State::Reconnecting
            ) {
                let glyph = if native::reduced_motion() {
                    "○"
                } else {
                    ["◴", "◷", "◶", "◵"][(self.first.elapsed().as_millis() as usize / 200) % 4]
                };
                if state == State::Reconnecting {
                    format!("{glyph}  {msg} · 第 {} 次", live.reconnects() + 1)
                } else {
                    format!("{glyph}  {msg}")
                }
            } else {
                msg.to_owned()
            };
            return status
                .items_center()
                .child(div().min_w_0().child(label))
                .when(
                    matches!(state, State::Opening | State::Reconnecting),
                    |el| {
                        el.child(
                            self.button(Action::Close, "取消播放", cx)
                                .w(px(52.))
                                .child("取消"),
                        )
                    },
                );
        }
        if !self.ui.diagnostics {
            return div();
        }
        self.media_info(layout, inset, cx)
    }

    // Occluded GPUI hitboxes mask the video and its parent. Route drags inside the
    // flyout here, and outside through the window root until the same mouse-up.
    fn flyout(&self, id: &'static str, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id(id)
            .occlude()
            .absolute()
            .on_mouse_move(cx.listener(Self::motion))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|room, _, _, _| {
                    room.ui.volume_drag = None;
                    room.ui.slider = None;
                }),
            )
            .on_click(|_, _, cx| cx.stop_propagation())
    }

    const VOLUME_WIDTH: f32 = 154.;
    pub(super) fn seek_volume(&mut self, x: f32, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(left) = self.ui.volume_drag {
            let percent = (((x - left) / Self::VOLUME_WIDTH).clamp(0., 1.) * 100.).round() as u8;
            if (self.session.volume() * 100.).round() as u8 != percent {
                self.activate(Action::SetVolume(percent), w, cx);
            }
        }
    }

    pub(super) fn volume_popup(&self, layout: Layout, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let vol = self.session.volume();
        let muted = self.session.muted();
        let offset = layout.volume_offset(self.can_route());
        let left = (layout.video_w - offset - 124.).clamp(4., (layout.video_w - 248.).max(4.));
        let origin = left + 13. + 36. + 8. + 8.;
        self.flyout("volume-popup", cx)
            .bottom(px(54.))
            .left(px(left))
            .w(px(244.))
            .px(px(12.))
            .py(px(10.))
            .border_1()
            .border_color(p.line)
            .rounded(px(8.))
            .bg(p.surface)
            .text_color(p.text)
            .shadow_md()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child("音量")
                    .child(format!("{:.0}%", vol * 100.)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        self.button(
                            Action::Mute,
                            if muted {
                                "取消静音 (M)"
                            } else {
                                "静音 (M)"
                            },
                            cx,
                        )
                        .w(px(36.))
                        .child(icon(if muted {
                            "\u{e74f}"
                        } else {
                            "\u{e15d}"
                        })),
                    )
                    .child(
                        div()
                            .id("volume-slider")
                            .role(Role::Slider)
                            .aria_label("音量")
                            .aria_numeric_value((f64::from(vol) * 100.).round())
                            .aria_min_numeric_value(0.)
                            .aria_max_numeric_value(100.)
                            .cursor_pointer()
                            .child(simple_live_fluent::slider_rail(
                                Self::VOLUME_WIDTH,
                                vol,
                                p.dim,
                                p.accent,
                                p.surface,
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |room, event: &gpui::MouseDownEvent, w, cx| {
                                    cx.stop_propagation();
                                    room.ui.volume_drag = Some(origin);
                                    room.seek_volume(f32::from(event.position.x), w, cx);
                                }),
                            ),
                    ),
            )
    }

    pub(super) fn controls(&self, layout: Layout, cx: &Context<Self>) -> Stateful<Div> {
        let button = |a, name, glyph| {
            self.video_button(a, name, cx)
                .size(px(layout.control_size()))
                .child(icon(glyph))
        };
        let paused = self.paused();
        let mini = self.mode == Mode::Mini;
        let fill = self.mode == Mode::Fill;
        let full = self.mode == Mode::Fullscreen;
        let (switch_width, switch_label) = danmaku_switch(layout.video_w, self.mode, self.enabled);

        let muted = self.session.muted();
        let mut row = div()
            .id("controls")
            .absolute()
            .bottom_0()
            .left_0()
            .w_full()
            .h(px(48.))
            .flex()
            .items_center()
            .px(px(if mini { 0. } else { 8. }))
            .gap(px(if mini { 8. } else { layout.control_gap() }))
            .text_size(px(13.))
            .text_color(rgb(0xffffff))
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgba(0x00000000), 0.),
                linear_color_stop(rgba(0x000000dc), 1.),
            ))
            .when(self.palette.opaque, |el| el.bg(rgb(0x11151b)))
            .when(self.palette.high_contrast, |el| {
                el.bg(self.palette.background).text_color(self.palette.text)
            })
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                if paused {
                    button(Action::Pause, "播放 (Space)", "\u{E768}")
                } else {
                    button(Action::Pause, "暂停 (Space)", "\u{E769}")
                }
                .when(mini, |el| el.size(px(48.))),
            )
            .when(Action::Menu.available_in(self.mode), |el| {
                el.child(button(Action::Menu, "弹幕设置 (P)", "\u{E713}"))
            })
            .child(
                self.video_button(Action::Danmaku, "切换弹幕 (D)", cx)
                    .w(px(switch_width))
                    .role(Role::Switch)
                    .aria_toggled(self.enabled.into())
                    .child(simple_live_fluent::toggle(
                        self.enabled,
                        if self.palette.high_contrast {
                            self.palette.accent
                        } else {
                            simple_live_fluent::accent(true)
                        },
                        if self.palette.high_contrast {
                            self.palette.text
                        } else {
                            rgb(0xffffff)
                        },
                    ))
                    .when_some(switch_label, |el, label| {
                        el.gap(px(6.)).whitespace_nowrap().child(label)
                    }),
            )
            .child(div().flex_1());
        if mini {
            return row
                .child(button(Action::Mode(Mode::Mini), "恢复窗口 (T)", "\u{E923}").size(px(48.)));
        }
        row = row.child(
            button(
                Action::VolumeMenu,
                "音量",
                if muted || self.session.volume() == 0. {
                    "\u{e74f}"
                } else {
                    "\u{e15d}"
                },
            )
            .aria_expanded(self.ui.volume_open),
        );
        row = self.track_buttons(row, layout, cx);
        row.child(button(Action::Mode(Mode::Mini), "小窗 (T)", "\u{E17C}"))
            .child(button(
                Action::Mode(Mode::Fill),
                if fill {
                    "退出铺满 (W)"
                } else {
                    "铺满窗口 (W)"
                },
                if fill { "\u{E146}" } else { "\u{E9A6}" },
            ))
            .child(button(
                Action::Mode(Mode::Fullscreen),
                if full {
                    "退出全屏 (F11)"
                } else {
                    "全屏 (F11)"
                },
                if full { "\u{E73F}" } else { "\u{E740}" },
            ))
    }

    pub(super) fn caption_back(&self, cx: &Context<Self>) -> gpui::AnyElement {
        self.button(Action::Back, "返回 (Alt+←)", cx)
            .aria_keyshortcuts("Alt+ArrowLeft")
            .w(px(36.))
            .h(px(28.))
            .text_color(self.palette.text)
            .child(simple_live_fluent::glyph("\u{e72b}", 12.))
            .into_any_element()
    }

    pub(super) fn command_bar(&self, layout: Layout, cx: &Context<Self>) -> Div {
        let compact = layout.video_w < 600.;
        let cmd = |name, glyph| unavailable(name, glyph, compact);
        let station = self.station_labels();
        let tool = |act, label, glyph| {
            if station.is_none() {
                return cmd(label, glyph);
            }
            let tip = if act == Action::DirectLink {
                "复制当前播放直链，可能含临时签名"
            } else {
                label
            };
            self.button(act, tip, cx)
                .w(px(if compact { 36. } else { 74. }))
                .gap(px(4.))
                .text_color(self.palette.text)
                .child(icon(glyph))
                .when(!compact, |el| el.child(label))
        };
        div()
            .absolute()
            .bottom_0()
            .left_0()
            .w(px(layout.video_w))
            .h(px(48.))
            .flex()
            .items_center()
            .px(px(6.))
            .bg(self.palette.surface)
            .text_color(self.palette.dim)
            .text_size(px(13.))
            .child(if self.can_capture() {
                self.button(Action::Capture(true), "截图 (F10) · 仅视频 (Shift+F10)", cx)
                    .text_color(self.palette.text)
                    .w(px(if compact { 36. } else { 72. }))
                    .gap(px(5.))
                    .child(icon("\u{E722}"))
                    .when(!compact, |el| el.child("截图"))
            } else {
                cmd("截图", "\u{E722}")
            })
            .child(tool(
                Action::Favorite,
                if station.is_some_and(|x| x.2) {
                    "已关注"
                } else {
                    "关注"
                },
                if station.is_some_and(|x| x.2) {
                    "\u{EB52}"
                } else {
                    "\u{EB51}"
                },
            ))
            .when(station.is_some(), |el| {
                el.child(tool(Action::Refresh, "刷新", "\u{E72C}"))
            })
            .when(!self.can_route(), |el| el.child(cmd("刷新", "\u{E72C}")))
            .when(self.can_route() && station.is_none(), |el| {
                el.child(
                    self.button(Action::Route, "换线或重试 (N)", cx)
                        .w(px(if compact { 36. } else { 72. }))
                        .gap(px(4.))
                        .text_color(self.palette.text)
                        .child(icon("\u{E72C}"))
                        .when(!compact, |s| s.child("换线")),
                )
            })
            .child(
                self.button(Action::Diagnostics, "播放信息 (I)", cx)
                    .child(icon("\u{E946}"))
                    .text_color(if self.ui.diagnostics {
                        self.palette.accent
                    } else {
                        self.palette.text
                    })
                    .when(self.ui.diagnostics, |el| el.bg(self.palette.selected)),
            )
            .child(
                self.button(Action::Pin, "窗口置顶 (O)", cx)
                    .when(self.ui.pinned, |s| {
                        s.bg(self.palette.selected).text_color(self.palette.accent)
                    })
                    .child(icon(if self.ui.pinned {
                        "\u{e77a}"
                    } else {
                        "\u{e718}"
                    })),
            )
            .when(layout.compact_sidebar(), |el| {
                if self.ui.sidebar {
                    el.child(div().flex_none().w(px(40.)))
                } else {
                    el.child(self.sidebar_button(cx))
                }
            })
            .child(div().flex_1())
            .child(tool(Action::Share, "分享", "\u{E72D}"))
            .child(tool(Action::Browser, "浏览器", "\u{EB41}"))
            .child(tool(Action::DirectLink, "直链", "\u{E167}"))
    }

    pub(super) fn splitter(&self, layout: Layout, cx: &Context<Self>) -> Stateful<Div> {
        let theme = self.palette;
        div()
            .absolute()
            .top_0()
            .left(px(layout.video_w))
            .w(px(super::SIDE_INSET))
            .h_full()
            .bg(theme.background)
            .id("splitter")
            .aria_label("拖动调整互动区宽度")
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(move |el| el.bg(theme.selected))
            .flex()
            .items_center()
            .justify_center()
            .child(div().w(px(2.)).h(px(32.)).bg(theme.dim).rounded_full())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|room, _, _, _| room.dragging = true),
            )
    }
}

impl Room {
    pub(super) fn selected_track(&self, kind: Tracks) -> usize {
        #[cfg(feature = "client")]
        if let Some(p) = self.station.as_ref() {
            return match kind {
                Tracks::Quality => p.quality,
                Tracks::Route => p.route,
            };
        }
        let _ = kind;
        0
    }

    pub(super) fn tracks(&self, kind: Tracks) -> usize {
        #[cfg(feature = "client")]
        if let Some(p) = self.station.as_ref() {
            return match kind {
                Tracks::Quality => p.station.qualities.len(),
                Tracks::Route => p.station.sources.len(),
            };
        }
        let _ = kind;
        0
    }

    pub(super) fn track_popup(
        &self,
        layout: Layout,
        kind: Tracks,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette;
        let mut panel = div()
            .id("track-menu")
            .role(Role::ListBox)
            .aria_label(kind.label())
            .absolute()
            .right(px(112.))
            .bottom(px(56.))
            .w(px(178.))
            .max_h(px((layout.video_h - 70.).max(64.)))
            .bg(p.surface)
            .text_color(p.text)
            .border_1()
            .border_color(p.line)
            .rounded(px(8.))
            .p(px(5.))
            .overflow_y_scroll()
            .shadow_md()
            .track_scroll(&self.ui.scroll)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation());
        for i in 0..self.tracks(kind) {
            let Some((label, active)) = self.track_label(kind, i) else {
                break;
            };
            let action = Action::Pick(kind, i);
            let label: gpui::SharedString = label.into();
            panel = panel.child(
                div()
                    .id(("select-track", i))
                    .role(Role::ListBoxOption)
                    .aria_selected(active)
                    .aria_label(label.clone())
                    .cursor_pointer()
                    .w_full()
                    .rounded(px(5.))
                    .px(px(8.))
                    .py(px(5.))
                    .border_1()
                    .when(self.keyboard_focus == Some(action), |el| {
                        el.aria_active_descendant()
                    })
                    .border_color(if self.keyboard_focus == Some(action) {
                        p.accent
                    } else {
                        rgba(0)
                    })
                    .when(active, |el| el.bg(p.selected).text_color(p.accent))
                    .hover(move |el| el.bg(p.hover))
                    .child(div().truncate().child(label))
                    .on_click(cx.listener(move |r, _: &ClickEvent, w, cx| {
                        cx.stop_propagation();
                        r.activate(action, w, cx)
                    })),
            );
        }
        panel
    }

    #[cfg(feature = "client")]
    pub(super) fn track_label(&self, kind: Tracks, i: usize) -> Option<(String, bool)> {
        let p = self.station.as_ref()?;
        match kind {
            Tracks::Quality => Some((p.station.qualities.get(i)?.label.clone(), p.quality == i)),
            Tracks::Route => Some((p.station.sources.get(i)?.label.clone(), p.route == i)),
        }
    }
    #[cfg(not(feature = "client"))]
    pub(super) fn track_label(&self, _: Tracks, _: usize) -> Option<(String, bool)> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_uses_video_width_and_current_state() {
        for mode in [Mode::Normal, Mode::Fill, Mode::Fullscreen, Mode::Mini] {
            let threshold = if mode == Mode::Mini { 240. } else { 460. };
            for (on, text) in [(true, "开启弹幕"), (false, "关闭弹幕")] {
                assert_eq!(danmaku_switch(threshold - 0.25, mode, on), (50., None));
                assert_eq!(danmaku_switch(threshold, mode, on), (110., Some(text)));
                assert_eq!(danmaku_switch(1920., mode, on), (110., Some(text)));
            }
        }
    }

    #[test]
    fn expanding_the_switch_preserves_the_gap_before_the_right_buttons() {
        for mode in [Mode::Normal, Mode::Fill, Mode::Fullscreen, Mode::Mini] {
            for width in [360., 459.75, 460., 639.75, 640., 660., 927.75, 928., 1920.] {
                let layout = Layout::for_window(width, 480., 1.75, 280., mode, true);
                let w = layout.video_w;
                let (switch, _) = danmaku_switch(w, mode, true);
                // 普通栏两侧各 8，六枚图标和两项下拉框，窄窗将下拉框合并为更多。
                // 小窗为两个 48 和三个 8。
                let fixed = if mode == Mode::Mini {
                    2. * 48. + 3. * 8.
                } else {
                    let size = layout.control_size();
                    let tracks = if layout.fold_tracks() {
                        size
                    } else {
                        80. + 8. + 80.
                    };
                    16. + 6. * size + 8. * layout.control_gap() + tracks
                };
                assert!(w - fixed - switch >= 40., "{mode:?} {width} → {w}");
            }
        }
        let (switch, _) = danmaku_switch(240., Mode::Mini, true);
        assert!(240. - (2. * 48. + 3. * 8.) - switch >= 8.);
    }
}
