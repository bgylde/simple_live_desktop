//! 只跟踪直接拖动的末段。滚轮、精确触控板和滚动条保留系统原有的位移。
use super::*;
use gpui::Pixels;

// DIP 与秒，积分与刷新率无关。速度上限对应最多 700 ms、1225 DIP 的续行。
const DECELERATION: f32 = 5000.;
const MAX_SPEED: f32 = 3500.;
const MIN_SPEED: f32 = 550.;

#[derive(Default)]
pub(super) struct Motion {
    drag: Option<Drag>,
    coast: Option<Coast>,
}

struct Drag {
    last: Instant,
    speed: f32,
    moves: u8,
    distance: f32,
}

struct Coast {
    start: Instant,
    previous: Instant,
    speed: f32,
}

impl Motion {
    pub(super) fn press(&mut self, now: Instant) {
        self.coast = None;
        self.drag = Some(Drag {
            last: now,
            speed: 0.,
            moves: 0,
            distance: 0.,
        });
    }

    pub(super) fn sample(&mut self, now: Instant, delta: Pixels) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        let dt = now.saturating_duration_since(drag.last).as_secs_f32();
        let dy = f32::from(delta);
        if dt > 0.100 || dy * drag.speed < 0. {
            // 折返或停顿后的第一段不能继承此前的动量。
            self.press(now);
            return;
        }
        if dy == 0. || dt == 0. {
            return;
        }
        let speed = (dy / dt.max(0.003)).clamp(-MAX_SPEED, MAX_SPEED);
        let weight = if drag.moves == 0 {
            1.
        } else {
            dt / (dt + 0.032)
        };
        drag.speed += (speed - drag.speed) * weight;
        drag.distance += dy.abs();
        drag.moves = drag.moves.saturating_add(1);
        drag.last = now;
    }

    pub(super) fn release(&mut self, now: Instant, dy: Option<Pixels>, reduced: bool) -> bool {
        let Some(drag) = self.drag.take() else {
            return false;
        };
        if reduced
            || drag.moves < 3
            || drag.distance < 56.
            || drag.speed.abs() < MIN_SPEED
            || dy.is_some_and(|delta| f32::from(delta) * drag.speed < 0.)
            || now.saturating_duration_since(drag.last) > Duration::from_millis(65)
        {
            return false;
        }
        self.coast = Some(Coast {
            start: now,
            previous: now,
            speed: drag.speed,
        });
        true
    }

    pub(super) fn running(&self) -> bool {
        self.coast.is_some()
    }

    fn advance(&mut self, now: Instant) -> Option<Pixels> {
        let coast = self.coast.as_mut()?;
        let elapsed = now.saturating_duration_since(coast.previous);
        if elapsed > Duration::from_millis(300) {
            self.coast = None;
            return None;
        }
        let dt = elapsed.as_secs_f32().min(coast.speed.abs() / DECELERATION);
        let speed = (coast.speed.abs() - dt * DECELERATION)
            .max(0.)
            .copysign(coast.speed);
        let travel = (speed + coast.speed) * 0.5 * dt;
        coast.previous = now;
        coast.speed = speed;
        if speed.abs() < 1. {
            self.coast = None;
        }
        Some(px(travel))
    }
}

impl Catalog {
    pub(crate) fn stop_motion(&mut self) {
        self.motion = Motion::default();
    }
}

impl Home {
    pub(super) fn drive_motion(&self, start: Instant, window: &Window, cx: &Context<Self>) {
        let weak = cx.weak_entity();
        let epoch = self.catalog.epoch;
        window.on_next_frame(move |w, cx| {
            let _ = weak.update(cx, |h, cx| {
                // 失效回调不得停止、推进后来的一次拖动。
                if h.catalog.epoch != epoch
                    || h.catalog.motion.coast.as_ref().map(|m| m.start) != Some(start)
                {
                    return;
                }
                if h.player.is_some()
                    || h.offair.is_some()
                    || h.editing_list
                    || h.library_menu_open()
                    || !w.is_window_active()
                    || !w.is_visible()
                    || cx.reduce_motion()
                {
                    h.catalog.stop_motion();
                    return;
                }
                let Some(delta) = h.catalog.motion.advance(Instant::now()) else {
                    return;
                };
                if delta != px(0.) {
                    let can_continue = h.move_list(epoch, delta, cx);
                    if !can_continue {
                        h.catalog.stop_motion();
                    }
                }
                if h.catalog.motion.running() {
                    h.drive_motion(start, w, cx);
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flick(t: Instant, step: f32, count: u64) -> Motion {
        let mut m = Motion::default();
        m.press(t);
        for i in 1..=count {
            m.sample(t + Duration::from_millis(i * 20), px(step));
        }
        m
    }

    #[test]
    fn no_coasting_for_precise_drag_hold_release_reversal_or_reduced_motion() {
        let t = Instant::now();
        let up = t + Duration::from_millis(120);
        assert!(!flick(t, 5., 6).release(up, None, false));
        assert!(!flick(t, 40., 2).release(t + Duration::from_millis(40), None, false));
        assert!(!flick(t, 40., 6).release(up + Duration::from_millis(70), None, false));
        assert!(!flick(t, 40., 6).release(up, None, true));
        assert!(!flick(t, 40., 6).release(up, Some(px(-4.)), false));
        let mut m = flick(t, 40., 6);
        m.sample(up + Duration::from_millis(20), px(-19.));
        assert!(!m.release(up + Duration::from_millis(40), None, false));
    }

    #[test]
    fn time_based_braking_covers_same_distance_in_both_directions_and_at_variable_hz() {
        for (step, expect) in [(-40., -400.), (40., 400.), (200., 1225.)] {
            for tick in [7, 16, 31, 100, 248] {
                let mut t = Instant::now();
                let mut m = flick(t, step, 6);
                t += Duration::from_millis(120);
                assert!(m.release(t, None, false));
                let mut sum = 0.;
                for _ in 0..110 {
                    t += Duration::from_millis(tick);
                    let Some(dy) = m.advance(t) else { break };
                    sum += f32::from(dy);
                }
                assert!((sum - expect).abs() < 0.02, "{sum} for {tick} ms");
                assert!(!m.running());
            }
        }
    }

    #[test]
    fn suspended_window_and_fresh_input_discard_old_motion() {
        let t = Instant::now();
        let up = t + Duration::from_millis(120);
        let mut m = flick(t, -30., 6);
        assert!(m.release(up, None, false));
        assert_eq!(m.advance(up + Duration::from_secs(1)), None);
        assert!(!m.running());
        let mut m = flick(t, -30., 6);
        assert!(m.release(up, None, false));
        m.press(up + Duration::from_millis(3));
        assert!(!m.running());
    }
}
