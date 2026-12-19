use super::{Context, Div, Room};
use gpui::{SharedString, Task, div, prelude::*, px};
use simple_live_fluent::{glyph, tip_body};
use std::cell::Cell;
use std::time::{Duration, Instant};

const DISPLAY: Duration = Duration::from_secs(2);

pub(super) struct Hint {
    since: Instant,
    text: SharedString,
    percent: u8,
    muted: bool,
    traced: Cell<bool>,
    _expiry: Task<()>,
}

fn label(percent: u8, muted: bool) -> String {
    match (percent, muted) {
        (0, _) => "静音".into(),
        (_, true) => format!("静音 · {percent}%"),
        _ => format!("音量 {percent}%"),
    }
}

impl Room {
    // 以整百分比计算，反复按键不会让本应为零的音量留下极小的非零增益。
    pub(in crate::room) fn stepped_volume(level: f32, steps: i8) -> f32 {
        let percent = (level * 100.).round() as i16;
        f32::from((percent + i16::from(steps) * 5).clamp(0, 100)) / 100.
    }

    pub(in crate::room) fn hide_volume_hint(&mut self) {
        self.ui.volume_hint = None;
    }

    pub(in crate::room) fn show_volume_hint(&mut self, cx: &Context<Self>) {
        if self.ui.volume_open || self.gamepad.info.shown() {
            self.ui.volume_hint = None;
            return;
        }
        let since = Instant::now();
        let percent = (self.session.volume() * 100.).round() as u8;
        let muted = self.session.muted();
        let expiry = cx.spawn(async move |this, cx| {
            while let Some(left) = DISPLAY.checked_sub(since.elapsed()) {
                cx.background_executor()
                    .timer(left.max(Duration::from_millis(1)))
                    .await;
            }
            let _ = this.update(cx, |room, cx| {
                if room
                    .ui
                    .volume_hint
                    .as_ref()
                    .is_some_and(|h| h.since == since)
                {
                    room.ui.volume_hint = None;
                    if room.is_pattern {
                        println!(
                            "volume_hint=expired elapsed_ms={}",
                            since.elapsed().as_millis()
                        );
                    }
                    cx.notify();
                }
            });
        });
        self.ui.volume_hint = Some(Hint {
            since,
            text: label(percent, muted).into(),
            percent,
            muted,
            traced: Cell::new(false),
            _expiry: expiry,
        });
    }

    pub(in crate::room) fn volume_hint(&self) -> Option<Div> {
        let hint = self.ui.volume_hint.as_ref()?;
        if self.gamepad.info.owns_controls()
            || self.session.muted() != hint.muted
            || (self.session.volume() * 100.).round() as u8 != hint.percent
            || self.menu
            || self.ui.volume_open
            || self.ui.more
            || self.ui.sidebar
            || self.ui.tracks.is_some()
            || self.ui.drawer.is_some()
            || hint.since.elapsed() >= DISPLAY
        {
            return None;
        }
        if self.is_pattern && !hint.traced.replace(true) {
            println!(
                "volume_hint=shown percent={} muted={}",
                hint.percent, hint.muted as u8
            );
        }
        let p = self.palette;
        // 纯展示，不创建可命中的点击层。视频的单击、双击与右键仍由画面接收。
        Some(
            div()
                .absolute()
                .bottom(px(64.))
                .w_full()
                .flex()
                .justify_center()
                .child(
                    tip_body()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(14.))
                        .when(p.high_contrast, |el| {
                            el.bg(p.background)
                                .text_color(p.text)
                                .border_1()
                                .border_color(p.text)
                        })
                        .child(glyph(
                            if hint.muted || hint.percent == 0 {
                                "\u{e74f}"
                            } else {
                                "\u{e767}"
                            },
                            16.,
                        ))
                        .child(hint.text.clone()),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_change_ten_points_and_popup_keeps_five_point_steps() {
        assert_eq!(Room::stepped_volume(0.57, -2), 0.47);
        assert_eq!(Room::stepped_volume(0.95, 2), 1.);
        assert_eq!(Room::stepped_volume(0.1, -2), 0.);
        assert_eq!(Room::stepped_volume(0.03, -2), 0.);
        assert_eq!(Room::stepped_volume(0.57, 1), 0.62);
        assert_eq!(Room::stepped_volume(0.62, -1), 0.57);
        assert_eq!(label(0, false), "静音");
        assert_eq!(label(47, true), "静音 · 47%");
        assert_eq!(label(47, false), "音量 47%");
        assert_eq!(DISPLAY, Duration::from_secs(2));
    }
}
