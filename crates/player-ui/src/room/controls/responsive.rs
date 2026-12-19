//! 视频控件和键盘焦点共用相同的断点。临时右栏不缩放视频，不修改用户拖动保存的宽度。
use super::*;

const TRACK_WIDTH: f32 = 80.;
const TRACK_GAP: f32 = 8.;
const WIDE_VIDEO: f32 = 640.;

impl Layout {
    pub(in crate::room) const DOCK_WIDTH: f32 = 660.;

    pub(in crate::room) fn compact_sidebar(self) -> bool {
        self.commands && self.width < Self::DOCK_WIDTH
    }

    pub(in crate::room) fn with_sidebar(mut self, open: bool) -> Self {
        if open && self.compact_sidebar() {
            self.side = (self.width - 48.).clamp(0., 280.);
        }
        self
    }

    pub(super) fn control_size(self) -> f32 {
        if self.video_w >= WIDE_VIDEO {
            48.
        } else if self.video_w >= 460. {
            40.
        } else {
            36.
        }
    }

    pub(super) fn control_gap(self) -> f32 {
        if self.video_w >= WIDE_VIDEO { 2. } else { 0. }
    }

    pub(in crate::room) fn fold_tracks(self) -> bool {
        self.video_w < WIDE_VIDEO
    }

    pub(super) fn volume_offset(self, switchable: bool) -> f32 {
        let tracks = if self.fold_tracks() {
            if switchable { self.control_size() } else { 0. }
        } else {
            2. * TRACK_WIDTH + TRACK_GAP + self.control_gap()
        };
        8. + 3.5 * self.control_size() + 3. * self.control_gap() + tracks
    }
}

pub(in crate::room) const TRACK_ACTIONS: [Action; 2] = [
    Action::Tracks(Tracks::Quality),
    Action::Tracks(Tracks::Route),
];

fn available_tracks(layout: Layout, station: bool, switchable: bool) -> &'static [Action] {
    if station {
        if layout.fold_tracks() {
            &[Action::More]
        } else {
            &TRACK_ACTIONS
        }
    } else if switchable {
        &[Action::Route]
    } else {
        &[]
    }
}

impl Room {
    pub(in crate::room) fn reconcile_controls(&mut self, layout: Layout, cx: &mut Context<Self>) {
        self.ui.sidebar &= layout.compact_sidebar();
        self.ui.more &= layout.fold_tracks();
        match self.keyboard_focus {
            Some(Action::Sidebar) if !layout.compact_sidebar() => self.clear_focus(cx),
            Some(Action::Tab(_)) if layout.side == 0. => self.clear_focus(cx),
            Some(Action::More) if !layout.fold_tracks() => {
                self.keyboard_focus = Some(Action::Tracks(Tracks::Quality));
            }
            Some(Action::Tracks(_)) if layout.fold_tracks() && !self.ui.more => {
                self.keyboard_focus = Some(Action::More);
            }
            _ => {}
        }
    }

    pub(in crate::room) fn track_actions(&self, layout: Layout) -> &'static [Action] {
        available_tracks(layout, self.station_labels().is_some(), self.can_route())
    }

    fn track_choice(
        &self,
        kind: Tracks,
        value: gpui::SharedString,
        more: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette;
        let label = match kind {
            Tracks::Quality => "切换清晰度 (Q)",
            Tracks::Route => "切换线路 (N)",
        };
        let action = Action::Tracks(kind);
        let button = if more {
            self.button(action, label, cx)
                .w_full()
                .px(px(8.))
                .text_color(p.text)
                .child(div().flex_none().child(kind.label()))
                .child(div().flex_1())
        } else {
            self.video_button(action, label, cx)
                .w(px(TRACK_WIDTH))
                .text_size(px(16.))
        };
        button
            .role(Role::ComboBox)
            .aria_expanded(self.ui.tracks == Some(kind))
            .aria_value(value.clone())
            .gap(px(4.))
            .child(div().min_w_0().truncate().child(value))
            .child(simple_live_fluent::glyph("\u{e70d}", 11.).flex_none())
    }

    fn choices(&self, more: bool, cx: &Context<Self>) -> Div {
        let items = div()
            .flex()
            .items_center()
            .gap(px(TRACK_GAP))
            .when(more, |el| el.flex_col().w_full().gap(px(2.)));
        if let Some((quality, route, _)) = self.station_labels() {
            return items
                .child(self.track_choice(Tracks::Quality, quality.to_owned().into(), more, cx))
                .child(self.track_choice(Tracks::Route, format!("线路{route}").into(), more, cx));
        }
        items
            .text_color(rgb(0xb7bac0))
            .child(unavailable("清晰度", "", false).w(px(TRACK_WIDTH)))
            .child(if self.can_route() {
                self.video_button(Action::Route, "切换线路 (N)", cx)
                    .text_color(rgb(0xffffff))
                    .w(px(TRACK_WIDTH))
                    .child("线路")
            } else {
                unavailable("线路", "", false).w(px(TRACK_WIDTH))
            })
    }

    pub(super) fn track_buttons(
        &self,
        row: Stateful<Div>,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        if !layout.fold_tracks() {
            return row.child(self.choices(false, cx));
        }
        let button = match self.track_actions(layout) {
            [Action::More] => self
                .video_button(Action::More, "更多播放选项", cx)
                .aria_expanded(self.ui.more || self.ui.tracks.is_some())
                .child(icon("\u{e712}")),
            [Action::Route] => self
                .video_button(Action::Route, "切换线路 (N)", cx)
                .child(icon("\u{e8ab}")),
            _ => return row,
        };
        row.child(button.size(px(layout.control_size())))
    }

    pub(in crate::room) fn more_popup(&self, layout: Layout, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        self.flyout("more-playback", cx)
            .bottom(px(52.))
            .right(px(32.))
            .w(px(224.))
            .max_h(px((layout.video_h - 56.).max(40.)))
            .overflow_y_scroll()
            .p(px(4.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.line)
            .bg(p.surface)
            .shadow_md()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.choices(true, cx))
    }

    pub(super) fn sidebar_button(&self, cx: &Context<Self>) -> Stateful<Div> {
        let open = self.ui.sidebar;
        self.button(
            Action::Sidebar,
            if open {
                "关闭互动栏"
            } else {
                "打开互动栏"
            },
            cx,
        )
        .aria_expanded(open)
        .text_color(self.palette.text)
        .child(icon(if open { "\u{e8bb}" } else { "\u{e8f2}" }))
    }

    pub(in crate::room) fn sidebar_shield(
        &self,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id("room-side-shield")
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000044))
            .on_click(cx.listener(|room, _: &ClickEvent, w, cx| {
                cx.stop_propagation();
                room.activate(Action::Sidebar, w, cx);
            }))
            .child(
                self.sidebar_button(cx)
                    .absolute()
                    .top(px(4.))
                    .right(px(layout.side + 4.))
                    .bg(self.palette.surface),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_sidebar_does_not_resize_video_or_replace_pinned_width() {
        for width in [360., 480., 659.75, 660., 840., 1280.] {
            for mode in [Mode::Normal, Mode::Fill, Mode::Fullscreen, Mode::Mini] {
                let layout = Layout::for_window(width, 480., 1.75, 315., mode, true);
                let open = layout.with_sidebar(true);
                assert_eq!(layout.with_sidebar(false), layout);
                if mode == Mode::Normal && width < 660. {
                    assert_eq!(layout.side, 0.);
                    assert_eq!(open.side, 280.);
                    assert_eq!(open.video_w, width);
                    assert_eq!(open.area(), layout.area());
                } else {
                    assert_eq!(open, layout);
                }
            }
        }
    }

    #[test]
    fn tracks_follow_video_width_in_normal_fill_and_fullscreen() {
        for mode in [Mode::Normal, Mode::Fill, Mode::Fullscreen] {
            for width in [360., 480., 639.75, 640., 660., 927.75, 928., 1920.] {
                let layout = Layout::for_window(width, 480., 1.75, 280., mode, true);
                let actions = available_tracks(layout, true, true);
                if layout.video_w < 640. {
                    assert_eq!(actions, [Action::More]);
                } else {
                    assert_eq!(actions, TRACK_ACTIONS);
                }
                assert_eq!(available_tracks(layout, false, true), [Action::Route]);
                assert!(available_tracks(layout, false, false).is_empty());
            }
        }
    }
}
