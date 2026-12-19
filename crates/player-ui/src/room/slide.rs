//! 对应 UWP 的 BrightnessShield、HandleSlideBrightnessDelta 和 HandleSlideVolumeDelta。
//! 只修改窗口内的视频遮罩和当前播放会话的音量，不改显示设备或系统音量。
use super::*;
use gpui::{Div, MouseDownEvent, Pixels, Point, rgba};
use simple_live_fluent::{glyph, tip_body};

#[derive(Default, Debug, PartialEq, Clone, Copy)]
pub(super) struct Shade(u8);

impl Shade {
    pub(super) fn from_brightness(value: u8) -> Self {
        Self(100 - value.min(100))
    }

    pub(super) fn brightness(self) -> u8 {
        100 - self.0
    }

    // UWP 的 #99000000 在 0% 亮度时仍能看到画面。默认 100% 时不创建遮罩。
    fn alpha(self) -> u32 {
        (0x99 * u32::from(self.0) + 50) / 100
    }

    pub(super) fn overlay(self) -> Option<Div> {
        let alpha = self.alpha();
        (alpha != 0).then(|| div().absolute().inset_0().bg(rgba(alpha)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Axis {
    Brightness,
    Volume,
}

#[derive(Clone, Copy)]
pub(super) struct Slide {
    origin: Point<Pixels>,
    axis: Axis,
    height: f32,
    level: f32,
    last: Option<Point<Pixels>>,
    percent: u8,
}

impl Slide {
    fn new(origin: Point<Pixels>, layout: Layout, brightness: u8, volume: f32) -> Self {
        let (axis, percent) = if origin.x < px(layout.video_w / 2.) {
            (Axis::Brightness, brightness)
        } else {
            (Axis::Volume, (volume * 100.).round().clamp(0., 100.) as u8)
        };
        Self {
            origin,
            axis,
            height: layout.height.max(1.) * 0.8,
            level: f32::from(percent),
            percent,
            last: None,
        }
    }

    // 首次拖动锁定方向；到达上下限后可立即反向。小数余量避免慢拖时逐步舍入。
    fn advance(&mut self, position: Point<Pixels>) -> Step {
        if self.last.is_none() {
            let delta = position - self.origin;
            if delta.x.abs().max(delta.y.abs()) < px(6.) {
                return Step::Idle;
            }
            if delta.x.abs() > delta.y.abs() {
                return Step::Cancel;
            }
        }
        let last = self.last.replace(position);
        let dy = f32::from(last.unwrap_or(self.origin).y - position.y);
        self.level = (self.level + dy * 100. / self.height).clamp(0., 100.);
        let percent = self.level.round() as u8;
        if last.is_some() && self.percent == percent {
            return Step::Idle;
        }
        self.percent = percent;
        Step::Show(self.axis, percent)
    }
}

#[derive(Debug, PartialEq)]
enum Step {
    Idle,
    Cancel,
    Show(Axis, u8),
}

impl Room {
    pub(super) fn start_slide(
        &mut self,
        e: &MouseDownEvent,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        let Some(layout) = self.last_layout else {
            return;
        };
        if self.closing
            || self.capture_mode.is_some()
            || self.ui.drawer.is_some()
            || self.ui.diagnostics
            || self.menu
            || self.ui.volume_open
            || self.ui.more
            || self.ui.tracks.is_some()
            || self.dragging
            || self.pointer.blocked()
            || self.gamepad.info.owns_controls()
            || (self.painted_controls == Some(true)
                && e.position.y >= px(layout.top + layout.video_h - 48.))
        {
            return;
        }
        self.slide = Some(Slide::new(
            e.position,
            layout,
            self.shade.brightness(),
            self.session.volume(),
        ));
    }

    pub(super) fn move_slide(
        &mut self,
        position: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(slide) = self.slide.as_mut() else {
            return;
        };
        match slide.advance(position) {
            Step::Idle => {}
            Step::Cancel => {
                self.slide = None;
                self.pointer.block();
            }
            Step::Show(axis, percent) => {
                self.pointer.block();
                self.hide_volume_hint();
                match axis {
                    Axis::Brightness => {
                        self.shade = Shade::from_brightness(percent);
                        self.activity.request(perf::Cause::Action);
                        cx.notify();
                    }
                    Axis::Volume => self.activate(Action::SetVolume(percent), w, cx),
                }
            }
        }
    }

    // 失焦时未必收到 MouseUp。保留已应用的值，拦住残余点击和后续位移。
    pub(super) fn interrupt_slide(&mut self, cx: &mut Context<Self>) {
        if self.slide.is_some() {
            self.pointer.block();
            self.end_slide(cx);
        }
    }

    pub(super) fn end_slide(&mut self, cx: &mut Context<Self>) {
        if let Some(slide) = self.slide.take().filter(|s| s.last.is_some()) {
            if self.is_pattern {
                println!(
                    "video_slide={:?} percent={} brightness={} volume={} muted={}",
                    slide.axis,
                    slide.percent,
                    self.shade.brightness(),
                    (self.session.volume() * 100.).round() as u8,
                    self.session.muted() as u8
                );
            }
            cx.notify();
        }
    }

    pub(super) fn slide_tip(&self) -> Option<Div> {
        let slide = self.slide.filter(|s| s.last.is_some())?;
        let (icon, text) = match slide.axis {
            Axis::Brightness => ("\u{e706}", "亮度"),
            Axis::Volume if self.session.muted() || slide.percent == 0 => ("\u{e74f}", "静音"),
            Axis::Volume => ("\u{e767}", "音量"),
        };
        let p = self.palette;
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    tip_body()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(16.))
                        .when(p.high_contrast, |v| {
                            v.bg(p.background)
                                .text_color(p.text)
                                .border_1()
                                .border_color(p.text)
                        })
                        .child(glyph(icon, 18.))
                        .child(format!("{text} {}%", slide.percent)),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::point;

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    fn slide(x: f32) -> Slide {
        Slide::new(
            at(x, 300.),
            Layout {
                top: 32.,
                width: 1280.,
                height: 500.,
                video_w: 992.,
                video_h: 452.,
                side: 280.,
                commands: true,
                scale: 1.75,
            },
            100,
            0.5,
        )
    }

    #[test]
    fn vertical_rail_uses_video_midpoint_and_preserves_fractional_motion() {
        let mut left = slide(495.);
        assert_eq!(left.advance(at(495., 305.)), Step::Idle);
        assert_eq!(
            left.advance(at(495., 400.)),
            Step::Show(Axis::Brightness, 75)
        );
        assert_eq!(
            left.advance(at(750., 380.)),
            Step::Show(Axis::Brightness, 80)
        );
        let mut right = slide(496.);
        for i in 1..=100 {
            right.advance(at(496., 300. - i as f32));
        }
        assert_eq!(right.percent, 75);
        assert_eq!(right.axis, Axis::Volume);
    }

    #[test]
    fn bounds_reversal_and_horizontal_motion_do_not_turn_into_clicks() {
        let mut right = slide(700.);
        assert_eq!(right.advance(at(720., 302.)), Step::Cancel);
        let mut right = slide(700.);
        assert_eq!(right.advance(at(700., 0.)), Step::Show(Axis::Volume, 100));
        assert_eq!(right.advance(at(700., 40.)), Step::Show(Axis::Volume, 90));
        assert_eq!(right.advance(at(700., 450.)), Step::Show(Axis::Volume, 0));
        assert_eq!(right.advance(at(700., 440.)), Step::Show(Axis::Volume, 3));
        assert_eq!(Shade::default().alpha(), 0);
        assert_eq!(Shade::from_brightness(0).alpha(), 0x99);
        assert_eq!(Shade::from_brightness(50).alpha(), 77);
    }
}
