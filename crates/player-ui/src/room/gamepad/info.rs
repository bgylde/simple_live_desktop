//! LiveRoomPage.XBoxControl。信息条只在显式操作后存在，暂停时也能独立到期。
use crate::room::popularity::{flame, heat};
use crate::room::{Action, Layout, Mode, Palette, Room, native};
use gpui::{
    Context, Div, Entity, Render, Rgba, SharedString, StyleRefinement, Task, Window, div,
    linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba,
};
use simple_live_fluent::glyph;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Desktop,
    Hidden,
    Shown,
    Drawer,
}

impl State {
    fn toggle(self) -> Self {
        match self {
            Self::Shown => Self::Hidden,
            Self::Hidden | Self::Desktop => Self::Shown,
            Self::Drawer => self,
        }
    }

    fn drawer(self, open: bool) -> Self {
        match (self, open) {
            (Self::Shown, true) => Self::Drawer,
            (Self::Drawer, false) => Self::Shown,
            _ => self,
        }
    }
}

#[derive(Default)]
pub(in crate::room) struct Info {
    state: State,
    serial: u64,
    since: Option<Instant>,
    expiry: Option<Task<()>>,
    bar: Option<Entity<Bar>>,
    message: Option<&'static str>,
}

impl Info {
    pub(in crate::room) fn owns_controls(&self) -> bool {
        self.state != State::Desktop
    }

    pub(in crate::room) fn shown(&self) -> bool {
        self.state == State::Shown
    }

    fn trace(&self, event: &str, source: &str, serial: u64) {
        let elapsed = self.since.map_or(0, |at| at.elapsed().as_millis());
        println!(
            "info_event={event} source={source} id={serial} current={} elapsed_ms={elapsed} tick_ms={}",
            self.serial,
            native::tick_ms()
        );
    }

    fn hide(&mut self, state: State, source: &str) {
        if self.shown() {
            self.trace("hidden", source, self.serial);
            println!("gamepad_info=hidden");
        }
        // serial 不能随 UI 状态重置，离开侧栏后必须获得全新的期限。
        self.state = state;
        self.since = None;
        self.expiry = None;
        self.bar = None;
        self.message = None;
    }

    pub(in crate::room) fn desktop(&mut self) -> bool {
        self.dismiss("motion")
    }

    pub(super) fn activation(&self, active: bool) {
        if self.shown() {
            self.trace(
                "focus",
                if active { "active" } else { "inactive" },
                self.serial,
            );
        }
    }

    pub(in crate::room) fn dismiss(&mut self, source: &'static str) -> bool {
        if !self.owns_controls() {
            return false;
        }
        self.hide(State::Desktop, source);
        true
    }

    fn arm(&mut self, now: Instant) -> u64 {
        self.serial = self.serial.wrapping_add(1);
        self.since = Some(now);
        self.state = State::Shown;
        self.serial
    }

    fn due(&self, serial: u64, now: Instant) -> bool {
        self.shown()
            && self.serial == serial
            && self
                .since
                .is_some_and(|at| now.saturating_duration_since(at) >= TIMEOUT)
    }

    fn show(&mut self, source: &str, message: Option<&'static str>, cx: &Context<Room>) {
        let refresh = self.shown();
        let now = Instant::now();
        let serial = self.arm(now);
        self.trace(if refresh { "renewed" } else { "shown" }, source, serial);
        if !refresh {
            println!("gamepad_info=shown");
        }
        self.message = message;
        // 计时从显示动作开始。即使取消前旧任务已排入 UI 队列，也无权收起新一轮信息条。
        self.expiry = Some(cx.spawn(async move |this, cx| {
            while let Some(left) = TIMEOUT.checked_sub(now.elapsed()) {
                cx.background_executor()
                    .timer(left.max(Duration::from_millis(1)))
                    .await;
            }
            let _ = this.update(cx, |room, cx| {
                let info = &mut room.gamepad.info;
                if info.due(serial, Instant::now()) {
                    info.hide(State::Hidden, "expiry");
                    cx.notify();
                } else {
                    info.trace("ignored", "expiry", serial);
                }
            });
        }));
    }

    pub(in crate::room) fn toggle(&mut self, cx: &Context<Room>) {
        match self.state.toggle() {
            State::Shown => self.show("toggle", None, cx),
            State::Hidden => self.hide(State::Hidden, "toggle"),
            _ => {}
        }
    }

    pub(in crate::room) fn drawer(&mut self, open: bool, cx: &Context<Room>) {
        let next = self.state.drawer(open);
        if self.state != next {
            if next == State::Shown {
                self.show("drawer", None, cx);
            } else {
                self.hide(next, "drawer");
            }
        }
    }

    pub(in crate::room) fn action(&mut self, action: Action, pad: bool, cx: &Context<Room>) {
        if self.state == State::Drawer {
            return;
        }
        match action {
            Action::Danmaku | Action::Favorite | Action::Refresh | Action::Volume(_)
                if pad || self.shown() =>
            {
                self.show("action", None, cx)
            }
            Action::Mode(_) | Action::Back | Action::Mute if self.shown() => {
                self.show("action", None, cx)
            }
            _ => {
                self.dismiss("action");
            }
        }
    }

    #[cfg(feature = "client")]
    pub(in crate::room) fn favorite(&mut self, saved: bool, enabled: bool, cx: &Context<Room>) {
        // 等数据库写入完成再反馈，若期间已主动收起，不重新抢占画面。
        if self.shown() {
            self.show("favorite", Some(favorite_result(saved, enabled)), cx);
        }
    }
}

#[cfg(any(feature = "client", test))]
fn favorite_result(saved: bool, enabled: bool) -> &'static str {
    match (saved, enabled) {
        (false, _) => "关注操作失败",
        (true, true) => "已添加关注",
        (true, false) => "已取消关注",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hints {
    mode: Mode,
    danmaku: bool,
    paid: usize,
    favorite: Option<bool>,
    saving: bool,
}

impl Hints {
    fn back(self) -> &'static str {
        match self.mode {
            Mode::Normal => "退出播放",
            Mode::Fill => "退出铺满",
            Mode::Fullscreen => "退出全屏",
            Mode::Mini => "退出小窗",
        }
    }

    fn follow(self) -> Option<&'static str> {
        self.favorite.map(|on| {
            if self.saving {
                "正在保存"
            } else if on {
                "取消关注"
            } else {
                "关注主播"
            }
        })
    }

    fn chat(self) -> SharedString {
        if self.paid == 0 {
            "醒目留言".into()
        } else {
            format!("醒目留言 ({})", self.paid).into()
        }
    }

    fn comments(self) -> &'static str {
        if self.danmaku {
            "关闭弹幕"
        } else {
            "打开弹幕"
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Content {
    hints: Hints,
    online: Option<u64>,
    message: Option<&'static str>,
    volume: Option<(u8, bool)>,
    compact: bool,
    text: Rgba,
    solid: Option<Rgba>,
    hot: Rgba,
}

// 保留一份静态视图，弹幕和视频逐帧更新时只比较小型值，不重复拼接文本或排版。
struct Bar {
    content: Content,
    title: SharedString,
    anchor: SharedString,
}

impl Room {
    pub(in crate::room) fn gamepad_bar(
        &mut self,
        layout: Layout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let panel = self.panel.read(cx);
        let local = if self.is_pattern {
            "测试画面"
        } else if self.live.is_some() {
            "直播播放"
        } else {
            "本地播放"
        };
        #[cfg(feature = "client")]
        let (title, favorite, saving) = self.station.as_ref().map_or((local, None, false), |s| {
            (
                s.station.room.title.as_str(),
                Some(s.station.favorite),
                s.saving,
            )
        });
        #[cfg(not(feature = "client"))]
        let (title, favorite, saving) = (local, None, false);
        let online = panel.online();
        let anchor = if favorite.is_some() || online.is_some() {
            panel.host_name.as_ref()
        } else {
            ""
        };
        let Palette {
            high_contrast,
            opaque,
            text,
            background,
            ..
        } = self.palette;
        let content = Content {
            hints: Hints {
                mode: self.mode,
                danmaku: self.enabled,
                paid: panel.paid.len(),
                favorite,
                saving,
            },
            online,
            message: self.gamepad.info.message,
            volume: self.local.is_some().then(|| {
                (
                    (self.session.volume() * 100.).round() as u8,
                    self.session.muted(),
                )
            }),
            compact: layout.video_w < 840.,
            text: if high_contrast { text } else { rgb(0xffffff) },
            solid: if high_contrast {
                Some(background)
            } else {
                opaque.then(|| rgb(0x11151b))
            },
            hot: if high_contrast { text } else { rgb(0xffa500) },
        };
        let cached = &mut self.gamepad.info.bar;
        let view = if let Some(entity) = cached
            && entity.read(cx).content == content
        {
            entity.clone()
        } else {
            let bar = Bar {
                content,
                title: title.to_owned().into(),
                anchor: anchor.to_owned().into(),
            };
            let entity = cx.new(|_| bar);
            *cached = Some(entity.clone());
            entity
        };
        view.cached(
            StyleRefinement::default()
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        )
    }
}

impl Bar {
    fn band(&self, top: bool) -> Div {
        let outer = rgba(0x000000c8);
        let inner = rgba(0);
        let (a, b) = if top { (outer, inner) } else { (inner, outer) };
        div()
            .absolute()
            .left_0()
            .w_full()
            .flex()
            .bg(linear_gradient(
                180.,
                linear_color_stop(a, 0.),
                linear_color_stop(b, 1.),
            ))
            .when_some(self.content.solid, |el, color| el.bg(color))
    }

    fn header(&self) -> Div {
        let c = self.content;
        let title = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(18.))
                    .child(self.title.clone()),
            )
            .when_some(c.volume, |el, (volume, muted)| {
                el.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(13.))
                        .child(glyph(if muted { "\u{e74f}" } else { "\u{e767}" }, 15.))
                        .child(format!("{volume}%")),
                )
            });
        self.band(true)
            .top_0()
            .flex_col()
            .p(px(12.))
            .gap(px(4.))
            .child(title)
            .when(!self.anchor.is_empty() || c.online.is_some(), |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(self.anchor.clone()),
                        )
                        .when_some(c.online, |row, value| {
                            row.child(flame(c.hot)).child(
                                div()
                                    .flex_none()
                                    .text_size(px(13.))
                                    .when(c.solid.is_none(), |v| v.opacity(0.6))
                                    .child(heat(value)),
                            )
                        }),
                )
            })
    }

    fn footer(&self) -> Div {
        let hints = self.content.hints;
        let compact = self.content.compact;
        let item = |symbol, label: SharedString| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .whitespace_nowrap()
                .h(px(26.))
                .px(px(if compact { 7. } else { 12. }))
                .gap(px(if compact { 6. } else { 12. }))
                .child(glyph(symbol, if compact { 17. } else { 20. }))
                .child(label)
        };
        self.band(false)
            .bottom_0()
            .min_h(px(56.))
            .py(px(8.))
            .items_center()
            .flex_wrap()
            .text_size(px(if compact { 12. } else { 14. }))
            .child(item("\u{f094}", hints.back().into()))
            .child(item("\u{f093}", "显示/隐藏信息".into()))
            .child(item("\u{ede3}", "打开设置".into()))
            .when_some(hints.follow(), |el, label| {
                el.child(item("\u{f10b}", label.into()))
                    .child(item("\u{f10a}", "刷新直播".into()))
            })
            .child(item("\u{f096}", hints.comments().into()))
            .child(item("\u{f095}", hints.chat()))
    }
}

impl Render for Bar {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .text_size(px(14.))
            .text_color(self.content.text)
            .child(self.header())
            .child(self.footer())
            .when_some(self.content.message, |el, message| {
                el.child(
                    div()
                        .absolute()
                        .left_0()
                        .bottom(px(82.))
                        .w_full()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .rounded(px(5.))
                                .px(px(14.))
                                .py(px(7.))
                                .bg(self.content.solid.unwrap_or_else(|| rgba(0x11151be6)))
                                .child(message),
                        ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_and_f2_share_state_and_only_reopen_an_explicitly_shown_bar() {
        assert_eq!(State::Desktop.toggle(), State::Shown);
        assert_eq!(State::Shown.toggle(), State::Hidden);
        assert_eq!(State::Hidden.toggle(), State::Shown);
        for state in [State::Desktop, State::Hidden, State::Shown] {
            assert_eq!(state.drawer(true).drawer(true).drawer(false), state);
        }
        assert_eq!(State::Shown.drawer(true).toggle(), State::Drawer);
        assert_eq!(TIMEOUT, Duration::from_secs(5));
        let mut info = Info {
            state: State::Shown,
            message: Some("已添加关注"),
            ..Info::default()
        };
        info.hide(State::Hidden, "toggle");
        assert!(info.owns_controls() && !info.shown() && info.message.is_none());
        assert!(info.desktop());
        assert!(!info.owns_controls() && !info.desktop());
    }

    #[test]
    fn renewed_and_reopened_bars_reject_previous_deadlines() {
        let mut info = Info::default();
        let start = Instant::now();
        let a = info.arm(start);
        let b = info.arm(start + Duration::from_millis(500));
        assert!(!info.due(a, start + TIMEOUT));
        assert!(!info.due(b, start + TIMEOUT));
        info.hide(State::Drawer, "drawer");
        assert!(!info.due(b, start + TIMEOUT * 2));
        let reopened = start + Duration::from_millis(1100);
        let c = info.arm(reopened);
        info.activation(false);
        info.activation(true);
        assert!(info.shown());
        assert_ne!(c, a);
        assert_ne!(c, b);
        assert!(!info.due(a, reopened + TIMEOUT));
        assert!(!info.due(b, reopened + TIMEOUT));
        assert!(!info.due(c, reopened + TIMEOUT - Duration::from_millis(1)));
        assert!(info.due(c, reopened + TIMEOUT));
        info.dismiss("motion");
        assert!(!info.due(c, reopened + TIMEOUT));
    }

    #[test]
    fn offline_hints_do_not_offer_station_actions_and_back_tracks_the_actual_mode() {
        let mut hints = Hints {
            mode: Mode::Normal,
            danmaku: false,
            paid: 0,
            favorite: None,
            saving: false,
        };
        assert_eq!(hints.follow(), None);
        assert_eq!(hints.comments(), "打开弹幕");
        assert_eq!(hints.chat().as_ref(), "醒目留言");
        for (mode, name) in [
            (Mode::Normal, "退出播放"),
            (Mode::Fullscreen, "退出全屏"),
            (Mode::Mini, "退出小窗"),
            (Mode::Fill, "退出铺满"),
        ] {
            hints.mode = mode;
            assert_eq!(hints.back(), name);
        }
        hints.favorite = Some(false);
        hints.paid = 18;
        hints.danmaku = true;
        assert_eq!(hints.follow(), Some("关注主播"));
        assert_eq!(hints.comments(), "关闭弹幕");
        assert_eq!(hints.chat().as_ref(), "醒目留言 (18)");
        hints.saving = true;
        assert_eq!(hints.follow(), Some("正在保存"));
        hints.favorite = Some(true);
        hints.saving = false;
        assert_eq!(hints.follow(), Some("取消关注"));
    }

    #[test]
    fn favorite_feedback_requires_success_and_heat_uses_uwp_units() {
        assert_eq!(favorite_result(false, true), "关注操作失败");
        assert_eq!(favorite_result(false, false), "关注操作失败");
        assert_eq!(favorite_result(true, true), "已添加关注");
        assert_eq!(favorite_result(true, false), "已取消关注");
        assert_eq!(heat(9999), "9999");
        assert_eq!(heat(10_000), "1.0万");
        assert_eq!(heat(123_456), "12.3万");
        assert_eq!(heat(129_999), "13.0万");
        assert_eq!(heat(u64::MAX), "1844674407370955.2万");
    }
}
