//! 只为真实导航启动一次过渡。渲染时按墙钟采样，不保留离场页面或截图。
use gpui::{Div, Styled, Window, px};
use std::time::{Duration, Instant};

const DURATION: Duration = Duration::from_millis(190);

#[derive(Clone, Copy)]
pub(super) enum Direction {
    Enter,
    Back,
    Pivot(bool),
}

#[derive(Default)]
pub(super) struct Transition {
    active: Option<(Direction, Option<Instant>)>,
}

impl Transition {
    pub(super) fn begin(&mut self, direction: Direction) {
        self.active = Some((direction, None));
    }

    fn sample(&mut self, now: Instant, reduced: bool) -> Option<(f32, f32, f32)> {
        if reduced {
            self.active = None;
        }
        let (direction, start) = self.active.as_mut()?;
        let elapsed = now.saturating_duration_since(*start.get_or_insert(now));
        if elapsed >= DURATION {
            self.active = None;
            return None;
        }
        // 快速进入，柔和停止。标题栏、导航和窗口底色始终保持原位。
        let rest = (1. - elapsed.as_secs_f32() / DURATION.as_secs_f32()).powi(3);
        let (x, y) = match direction {
            Direction::Enter => (0., 12.),
            Direction::Back => (0., -8.),
            Direction::Pivot(forward) => (if *forward { 18. } else { -18. }, 0.),
        };
        Some((x * rest, y * rest, 1. - 0.8 * rest))
    }

    pub(super) fn draw(&mut self, view: Div, window: &Window, reduced: bool, trace: bool) -> Div {
        let first = matches!(self.active, Some((_, None)));
        let running = self.active.is_some();
        if let Some((x, y, opacity)) = self.sample(Instant::now(), reduced) {
            if trace && first {
                println!("page_motion=started");
            }
            window.request_animation_frame();
            view.relative().left(px(x)).top(px(y)).opacity(opacity)
        } else {
            if trace && running && !reduced {
                println!("page_motion=finished");
            }
            view
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_navigation_can_start_motion_and_reduced_motion_clears_it() {
        let mut motion = Transition::default();
        let t = Instant::now();
        assert!(motion.sample(t, false).is_none());
        motion.begin(Direction::Enter);
        let (_, dy, alpha) = motion.sample(t, false).unwrap();
        let (_, next, opacity) = motion.sample(t + DURATION / 2, false).unwrap();
        assert!(dy > next && next > 0. && alpha < opacity && opacity < 1.);
        assert!(motion.sample(t + DURATION, false).is_none());
        assert!(motion.sample(t + DURATION * 2, false).is_none());
        motion.begin(Direction::Pivot(true));
        assert!(motion.sample(t, false).unwrap().0 > 0.);
        motion.begin(Direction::Pivot(false));
        assert!(motion.sample(t, false).unwrap().0 < 0.);
        motion.begin(Direction::Back);
        assert!(motion.sample(t, false).unwrap().1 < 0.);
        assert!(motion.sample(t, true).is_none());
        assert!(motion.sample(t, false).is_none());
    }
}
