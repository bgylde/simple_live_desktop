//! 对应 UWP Pivot 的站点横滑。纵向跟随虚拟列表，横向只在手势确认时切一次。
use super::*;
use gpui::{
    ClickEvent, Div, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta, TouchPhase, div,
};

const THRESHOLD: f32 = 6.;

// Direct Manipulation 每个手势只在 Ended 时决定是否翻页。单次滚动期间不能
// 多次切站，取消、缩放接管和垂直滚动都不能提交前一个手势的位移。
#[derive(Default)]
pub(super) struct PivotScroll {
    pixels: Option<Point<Pixels>>,
    last_wheel: Option<Instant>,
}

impl PivotScroll {
    pub(super) fn cancel(&mut self) {
        self.pixels = None;
    }

    fn update(&mut self, e: &ScrollEvent, now: Instant) -> Option<bool> {
        if e.touch_phase == TouchPhase::Cancelled || e.modifiers.modified() {
            self.cancel();
            return None;
        }
        match e.delta {
            ScrollDelta::Pixels(step) => {
                if e.touch_phase == TouchPhase::Started {
                    self.pixels = Some(step);
                    return None;
                }
                let distance = self.pixels.as_mut()?;
                *distance += step;
                if e.touch_phase == TouchPhase::Ended {
                    return pivot(self.pixels.take()?);
                }
                None
            }
            ScrollDelta::Lines(step) => {
                self.cancel();
                if step.y != 0. || step.x == 0. {
                    return None;
                }
                // WM_MOUSEHWHEEL 没有结束通知。跨路由保留最后事件时间，
                // 让一串连续滚轮消息只切一次，普通纵向滚轮不受影响。
                let last = self.last_wheel.replace(now);
                if last.is_some_and(|t| now.duration_since(t) < Duration::from_millis(300)) {
                    return None;
                }
                Some(step.x > 0.)
            }
        }
    }
}

fn pivot(delta: Point<Pixels>) -> Option<bool> {
    (delta.x.abs() >= px(64.) && delta.x.abs() >= delta.y.abs() * 2.).then_some(delta.x > px(0.))
}

#[derive(Default)]
pub(super) enum Pan {
    #[default]
    Idle,
    Pressed(Point<Pixels>),
    Moving(Pixels),
    Across(Point<Pixels>),
    Thumb(bar::Grip),
    Cancelled,
}

impl Pan {
    fn advance(&mut self, position: Point<Pixels>) -> Option<Pixels> {
        let last = match *self {
            Self::Idle | Self::Cancelled | Self::Across(_) | Self::Thumb(_) => return None,
            Self::Pressed(origin) => {
                let dx = (position.x - origin.x).abs();
                let dy = (position.y - origin.y).abs();
                if dx.max(dy) < px(THRESHOLD) {
                    return None;
                }
                if dx > dy {
                    *self = Self::Across(origin);
                    return None;
                }
                origin.y
            }
            Self::Moving(y) => y,
        };
        *self = Self::Moving(position.y);
        (last != position.y).then_some(position.y - last)
    }

    fn finish(&mut self, position: Point<Pixels>) -> (Option<Pixels>, Option<bool>) {
        // 消息合并时可能只有按下和抬起。补齐最后一段，不重复消费已收到的移动。
        let delta = self.advance(position);
        let back = match *self {
            Self::Across(origin) => pivot(position - origin),
            _ => None,
        };
        *self = match *self {
            Self::Pressed(_) => Self::Idle,
            Self::Moving(_) | Self::Across(_) => Self::Cancelled,
            _ => return (None, None),
        };
        (delta, back)
    }

    fn permits_click(&self, event: &ClickEvent) -> bool {
        // 跨越阈值再回到起点仍是拖动。保留状态到下次按下，避免松手冒泡时误开房间。
        let ClickEvent::Mouse(click) = event else {
            return true;
        };
        // 窗口忙时中间的移动事件可能被合并，仍需核对按下和抬起的实际位置。
        let delta = click.up.position - click.down.position;
        matches!(self, Self::Idle | Self::Pressed(_))
            && delta.x.abs().max(delta.y.abs()) < px(THRESHOLD)
    }
}

impl Catalog {
    pub(crate) fn permits_click(&self, event: &ClickEvent) -> bool {
        self.pan.permits_click(event)
    }
}

impl Home {
    fn can_swipe(&self) -> bool {
        self.page.has_platforms()
            && self.catalog.groups.is_none()
            && !self.input.composing()
            && !self.editing_list
            && !self.resolving.busy()
    }

    fn list_handle(&self) -> gpui::ScrollHandle {
        self.catalog
            .groups
            .as_ref()
            .map_or(&self.scroll, |g| &g.scroll)
            .0
            .borrow()
            .base_handle
            .clone()
    }

    pub(super) fn move_list(&mut self, epoch: u64, delta: Pixels, cx: &mut Context<Self>) -> bool {
        if epoch != self.catalog.epoch || delta == px(0.) {
            return false;
        }
        let handle = self.list_handle();
        let current = handle.offset();
        let next = (current.y + delta).max(-handle.max_offset().y).min(px(0.));
        if next != current.y {
            handle.set_offset(point(current.x, next));
            cx.notify();
        }
        // 未撑满一屏时即使偏移不变，继续拖动也能触发下一批。
        self.reached_edge(epoch, delta, cx);
        next > -handle.max_offset().y && next < px(0.)
    }

    pub(crate) fn scroll_surface(
        &self,
        mut list: impl IntoElement + Styled,
        cx: &Context<Self>,
    ) -> Div {
        // GPUI 默认在纵向列表把纯横滚也当作纵滚。切换站点时不应挪动旧站的锚点。
        if self.page.has_platforms() && self.catalog.groups.is_none() {
            list.style().restrict_scroll_to_axis = Some(true);
        }
        let epoch = self.catalog.epoch;
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(list)
            .child(self.list_bar(self.list_handle(), cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |home, e: &MouseDownEvent, _, _| {
                    if home.catalog.epoch == epoch
                        && !home.editing_list
                        && !home.library_menu_open()
                    {
                        home.catalog.pivot.cancel();
                        home.catalog.pan = Pan::Pressed(e.position);
                        home.catalog.motion.press(Instant::now());
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |home, e: &MouseMoveEvent, _, cx| {
                if home.catalog.epoch != epoch || e.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                let Some(delta) = home.catalog.pan.advance(e.position) else {
                    return;
                };
                home.catalog.motion.sample(Instant::now(), delta);
                home.move_list(epoch, delta, cx);
            }))
            .capture_any_mouse_up(cx.listener(move |home, e: &MouseUpEvent, w, cx| {
                if e.button != MouseButton::Left || home.catalog.epoch != epoch {
                    return;
                }
                let (delta, back) = home.catalog.pan.finish(e.position);
                if let Some(dy) = delta {
                    home.move_list(epoch, dy, cx);
                } else if let Some(back) = back
                    && home.can_swipe()
                {
                    home.switch_platform(back, w, cx);
                    return;
                }
                let now = Instant::now();
                if home.catalog.motion.release(now, delta, cx.reduce_motion()) {
                    home.drive_motion(now, w, cx);
                }
            }))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |h, _, _, _| {
                    if h.catalog.epoch == epoch && !matches!(h.catalog.pan, Pan::Thumb(_)) {
                        h.catalog.stop_motion();
                        h.catalog.pan = Pan::Idle;
                    }
                }),
            )
            .on_scroll(cx.listener(move |home, event, w, cx| {
                if home.catalog.epoch != epoch {
                    return;
                }
                home.catalog.stop_motion();
                if home.can_swipe() {
                    if let Some(back) = home.catalog.pivot.update(event, Instant::now()) {
                        home.switch_platform(back, w, cx);
                        cx.stop_propagation();
                        return;
                    }
                    let delta = event.delta.pixel_delta(w.line_height());
                    if delta.x.abs() > delta.y.abs() {
                        return;
                    }
                } else {
                    home.catalog.pivot.cancel();
                }
                home.close_library_menu(cx);
                home.scrolled(epoch, event, w, cx);
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    #[test]
    fn release_applies_missing_move_once_and_never_switches_from_vertical() {
        let mut pan = Pan::Pressed(pos(10., 100.));
        assert_eq!(pan.finish(pos(10., 60.)), (Some(px(-40.)), None));
        assert_eq!(pan.finish(pos(10., 45.)), (None, None));
        let mut pan = Pan::Pressed(pos(10., 100.));
        assert_eq!(pan.advance(pos(10., 70.)), Some(px(-30.)));
        assert_eq!(pan.finish(pos(200., 60.)), (Some(px(-10.)), None));
        let mut pan = Pan::Pressed(pos(10., 100.));
        assert_eq!(pan.finish(pos(80., 108.)), (None, Some(true)));
        assert_eq!(pan.finish(pos(80., 108.)), (None, None));
    }

    #[test]
    fn pivot_requires_net_travel_and_dominant_horizontal_axis() {
        for (dx, dy, target) in [
            (63., 0., None),
            (72., 37., None),
            (-80., 20., Some(false)),
            (100., -40., Some(true)),
            (0., 0., None),
        ] {
            let mut pan = Pan::Pressed(pos(400., 120.));
            assert_eq!(pan.advance(pos(300., 120.)), None);
            assert_eq!(pan.finish(pos(400. + dx, 120. + dy)), (None, target));
            assert!(matches!(pan, Pan::Cancelled));
        }
    }

    #[test]
    fn precision_gesture_commits_once_on_end_and_never_after_cancel_or_page_change() {
        use TouchPhase::*;
        let sample = |phase, x, y| ScrollEvent {
            touch_phase: phase,
            delta: ScrollDelta::Pixels(pos(x, y)),
            ..Default::default()
        };
        let mut c = Catalog::default();
        let now = Instant::now();
        let end = sample(Ended, 0., 0.);
        assert_eq!(c.pivot.update(&sample(Started, -36., 1.), now), None);
        assert_eq!(c.pivot.update(&sample(Moved, -40., 1.), now), None);
        assert_eq!(c.pivot.update(&end, now), Some(false));
        assert_eq!(c.pivot.update(&end, now), None);
        c.pivot.update(&sample(Started, 86., 0.), now);
        assert_eq!(c.pivot.update(&sample(Cancelled, 1., 0.), now), None);
        assert_eq!(c.pivot.update(&end, now), None);
        c.pivot.update(&sample(Started, 86., 0.), now);
        c.reset();
        assert_eq!(c.pivot.update(&end, now), None);
    }

    #[test]
    fn discrete_wheel_is_debounced_across_routes_and_modified_scroll_does_not_switch() {
        let mut c = Catalog::default();
        let now = Instant::now();
        let mut wheel = ScrollEvent {
            delta: ScrollDelta::Lines(point(-2., 0.)),
            ..Default::default()
        };
        wheel.modifiers.shift = true;
        assert_eq!(c.pivot.update(&wheel, now), None);
        wheel.modifiers.shift = false;
        assert_eq!(c.pivot.update(&wheel, now), Some(false));
        c.reset();
        assert_eq!(
            c.pivot.update(&wheel, now + Duration::from_millis(200)),
            None
        );
        assert_eq!(
            c.pivot.update(&wheel, now + Duration::from_millis(310)),
            None
        );
        assert_eq!(
            c.pivot.update(&wheel, now + Duration::from_millis(620)),
            Some(false)
        );
        wheel.delta = ScrollDelta::Lines(point(0., 4.));
        assert_eq!(c.pivot.update(&wheel, now + Duration::from_secs(1)), None);
    }

    #[test]
    fn threshold_is_relative_to_press_then_position_is_incremental() {
        let mut pan = Pan::Pressed(pos(40., 80.));
        assert_eq!(pan.advance(pos(43., 77.)), None);
        assert_eq!(pan.advance(pos(41., 74.)), Some(px(-6.)));
        assert_eq!(pan.advance(pos(40., 61.)), Some(px(-13.)));
        assert_eq!(pan.advance(pos(40., 80.)), Some(px(19.)));
        assert!(matches!(pan, Pan::Moving(_)));
        assert!(pan.permits_click(&ClickEvent::default()));
    }

    #[test]
    fn release_without_move_still_checks_both_endpoints() {
        let origin = pos(420., 220.);
        let pan = Pan::Pressed(origin);
        for (end, permitted) in [
            (pos(421., 218.), true),
            (pos(426., 220.), false),
            (pos(420., 180.), false),
            (pos(419., 226.), false),
        ] {
            let event = ClickEvent::Mouse(gpui::MouseClickEvent {
                down: MouseDownEvent {
                    position: origin,
                    ..Default::default()
                },
                up: gpui::MouseUpEvent {
                    position: end,
                    ..Default::default()
                },
            });
            assert_eq!(pan.permits_click(&event), permitted);
            assert_eq!(Pan::Idle.permits_click(&event), permitted);
            assert!(!Pan::Cancelled.permits_click(&event));
            assert!(!Pan::Moving(end.y).permits_click(&event));
        }
    }

    #[test]
    fn horizontal_drag_does_not_turn_into_a_late_pan() {
        let mut pan = Pan::Pressed(pos(0., 0.));
        assert_eq!(pan.advance(pos(20., 4.)), None);
        assert_eq!(pan.advance(pos(0., 40.)), None);
        assert_eq!(pan.finish(pos(0., 40.)), (None, None));
        assert!(matches!(pan, Pan::Cancelled));
        let mut catalog = Catalog {
            pan,
            ..Default::default()
        };
        catalog.reset();
        assert!(matches!(catalog.pan, Pan::Idle));
    }
}
