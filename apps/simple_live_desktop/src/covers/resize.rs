use super::*;

const SETTLE: Duration = Duration::from_millis(120);

/// 目录中的卡片共享一个物理尺寸。首次加载直接请求，已有图只在尺寸稳定后替换。
#[derive(Default)]
pub(super) struct Resize {
    target: Option<Target>,
    deadline: Option<Instant>,
    waiting: bool,
    wake: Option<Task<()>>,
}

impl Resize {
    pub(super) fn observe(&mut self, target: Target, now: Instant) {
        if self.target != Some(target) {
            self.deadline = self.target.replace(target).map(|_| now + SETTLE);
            self.waiting = false;
        }
    }

    fn delay(&self, target: Target, now: Instant) -> Option<Duration> {
        let until = self.deadline?;
        (self.target == Some(target) && until > now).then(|| until - now)
    }

    pub(super) fn defer(&mut self, target: Target, cx: &mut Context<Home>) -> bool {
        let Some(mut delay) = self.delay(target, Instant::now()) else {
            return false;
        };
        self.waiting = true;
        // 整个视口最多一个唤醒任务。连续拖动只更新期限，不给每张图或每帧注册定时器。
        if self.wake.is_none() {
            self.wake = Some(cx.spawn(async move |home, cx| {
                loop {
                    cx.background_executor().timer(delay).await;
                    let Ok(Some(remaining)) = home.update(cx, |home, cx| {
                        let resize = &mut home.covers.as_mut()?.resize;
                        if resize.waiting {
                            if let Some(left) = resize.delay(resize.target?, Instant::now()) {
                                return Some(left);
                            }
                            if home.player.is_none() {
                                cx.notify();
                            }
                        }
                        resize.waiting = false;
                        resize.wake = None;
                        None
                    }) else {
                        break;
                    };
                    delay = remaining;
                }
            }));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuous_drag_keeps_previous_crop_until_latest_target_is_due() {
        let mut resize = Resize::default();
        let now = Instant::now();
        let card = |w: u32| {
            let width = w as f32;
            Target::Cover(Target::pixels([width - 2., (width * 0.64).round()], 1.75).unwrap())
        };
        let initial = card(233);
        resize.observe(initial, now);
        let mut last = now;
        for width in 234..=300 {
            last += Duration::from_millis(16);
            let wanted = card(width);
            resize.observe(wanted, last);
            assert!(initial.compatible(wanted));
            assert!(!initial.serves(wanted, initial.cost()));
            assert_eq!(resize.delay(wanted, last), Some(SETTLE));
        }
        assert_eq!(resize.delay(card(300), last + SETTLE), None);
    }

    #[test]
    fn only_physical_size_changes_extend_the_deadline_and_rest_always_reloads() {
        let mut resize = Resize::default();
        let now = Instant::now();
        let initial = Target::Cover([408, 261]);
        let larger = Target::Cover([440, 282]);
        let final_size = Target::Cover([480, 307]);
        resize.observe(initial, now);
        assert_eq!(resize.delay(initial, now), None);
        resize.observe(larger, now);
        assert_eq!(resize.delay(larger, now), Some(SETTLE));
        assert_eq!(resize.delay(Target::Contain([48; 2]), now), None);
        let changed = now + SETTLE / 2;
        resize.observe(final_size, changed);
        resize.observe(final_size, now + SETTLE);
        assert_eq!(resize.delay(final_size, now + SETTLE), Some(SETTLE / 2));
        assert_eq!(resize.delay(final_size, changed + SETTLE), None);
        assert!(resize.wake.is_none());
    }
}
