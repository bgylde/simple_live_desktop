//! 头像的淡入时间跟随已解码图像。侧栏、全屏及滚动重绘均复用原时间。
use super::*;
use std::{cell::Cell, time::Duration};

const FADE: Duration = Duration::from_millis(180);

pub(super) struct Avatar {
    pub(super) image: Arc<gpui::RenderImage>,
    start: Cell<Option<Instant>>,
}

impl Avatar {
    #[cfg(feature = "client")]
    pub(super) fn new(image: Arc<gpui::RenderImage>, reduced: bool) -> Self {
        Self {
            image,
            start: Cell::new((!reduced).then(Instant::now)),
        }
    }

    fn opacity(&self, now: Option<Instant>) -> f32 {
        if let (Some(start), Some(now)) = (self.start.get(), now) {
            let elapsed = now.saturating_duration_since(start);
            if elapsed < FADE {
                return gpui::ease_in_out(elapsed.as_secs_f32() / FADE.as_secs_f32());
            }
        }
        self.start.set(None);
        1.
    }
}

impl Panel {
    #[cfg(feature = "client")]
    pub(in crate::room) fn set_avatar(&mut self, image: Arc<gpui::RenderImage>, reduced: bool) {
        self.avatar = Some(Avatar::new(image, reduced));
    }
}

/// 同一视图的多个头像共用一次帧请求。隐藏后无需保留计时任务。
pub(in crate::room) struct AvatarFrame<'a> {
    window: &'a Window,
    now: Option<Instant>,
    requested: bool,
}

impl<'a> AvatarFrame<'a> {
    pub(in crate::room) fn new(window: &'a Window, reduced: bool) -> Self {
        Self {
            window,
            now: (!reduced).then(Instant::now),
            requested: false,
        }
    }

    pub(super) fn draw(&mut self, avatar: Option<&Avatar>, size: f32, placeholder: Div) -> Div {
        let Some(avatar) = avatar else {
            return placeholder;
        };
        let opacity = avatar.opacity(self.now);
        if opacity < 1. && !self.requested {
            self.window.request_animation_frame();
            self.requested = true;
        }
        div()
            .relative()
            .size(px(size))
            .flex_none()
            .when(opacity < 1., |d| d.child(placeholder.opacity(1. - opacity)))
            .child(
                img(avatar.image.clone())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .rounded_full()
                    .object_fit(gpui::ObjectFit::Cover)
                    .opacity(opacity),
            )
    }
}

#[test]
fn fade_is_bound_to_the_image_and_finishes_on_reduced_motion() {
    let start = Instant::now();
    let avatar = Avatar {
        image: Arc::new(gpui::RenderImage::new(Vec::new())),
        start: Cell::new(Some(start)),
    };
    assert_eq!(avatar.opacity(Some(start)), 0.);
    assert_eq!(avatar.opacity(Some(start + FADE / 2)), 0.5);
    assert_eq!(avatar.opacity(Some(start + FADE)), 1.);
    assert_eq!(avatar.start.get(), None);
    avatar.start.set(Some(start));
    assert_eq!(avatar.opacity(None), 1.);
    assert_eq!(avatar.opacity(Some(start)), 1.);
}
