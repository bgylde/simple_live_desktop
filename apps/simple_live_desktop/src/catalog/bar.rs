//! 使用虚拟列表本帧的视口和滚动范围。只在列表右边距内绘制，不占卡片宽度。
use super::{pan::Pan, *};
use gpui::{
    AvailableSpace, DispatchPhase, MouseMoveEvent, MouseUpEvent, Orientation, Pixels, Role,
    ScrollHandle, canvas, div,
};

const GUTTER: f32 = 10.;
const PAD: f32 = 4.;

#[derive(Clone, Copy)]
struct Track {
    view: f32,
    limit: f32,
    position: f32,
    start: f32,
    length: f32,
    travel: f32,
}

#[derive(Clone, Copy)]
pub(super) struct Grip {
    origin: f32,
    track: Track,
}

impl Track {
    fn new(view: f32, limit: f32, position: f32) -> Option<Self> {
        let rail = view - 2. * PAD;
        if limit <= 0. || rail < 25. {
            return None;
        }
        let position = position.clamp(0., limit);
        let length = (rail * view / (view + limit)).clamp(24., rail - 1.);
        let travel = rail - length;
        let start = PAD + travel * position / limit;
        Some(Self {
            view,
            limit,
            position,
            start,
            length,
            travel,
        })
    }

    fn read(handle: &ScrollHandle) -> Option<Self> {
        Self::new(
            handle.bounds().size.height.into(),
            handle.max_offset().y.into(),
            -f32::from(handle.offset().y),
        )
    }

    fn page(self, y: f32) -> Option<f32> {
        if y < self.start {
            Some(self.view)
        } else if y > self.start + self.length {
            Some(-self.view)
        } else {
            None
        }
    }
}

impl Grip {
    fn target(self, y: f32) -> f32 {
        // 续载会立即改变滑块长度。一次按住只映射到按下时的范围，松手不跳到新页底部。
        let track = self.track;
        (track.position + (y - self.origin) * track.limit / track.travel).clamp(0., track.limit)
    }
}

impl Home {
    pub(super) fn list_bar(
        &self,
        handle: ScrollHandle,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let epoch = self.catalog.epoch;
        let p = self.palette;
        let pressed = matches!(self.catalog.pan, Pan::Thumb(_));
        let on_press = handle.clone();
        let rail = div()
            .id("list-scrollbar")
            .group("list-scrollbar")
            .role(Role::ScrollBar)
            .aria_label("列表滚动条")
            .aria_orientation(Orientation::Vertical)
            .relative()
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |h, e: &MouseDownEvent, _, cx| {
                    if h.catalog.epoch != epoch || h.editing_list || h.library_menu_open() {
                        return;
                    }
                    let Some(track) = Track::read(&on_press) else {
                        return;
                    };
                    let y = e.position.y;
                    if let Some(delta) = track.page(f32::from(y - on_press.bounds().top())) {
                        h.catalog.pan = Pan::Cancelled;
                        h.move_list(epoch, px(delta), cx);
                    } else {
                        h.catalog.pan = Pan::Thumb(Grip {
                            origin: y.into(),
                            track,
                        });
                        cx.notify();
                    }
                    cx.stop_propagation();
                }),
            )
            .on_scroll(cx.listener(move |h, e: &ScrollEvent, w, cx| {
                h.catalog.stop_motion();
                h.close_library_menu(cx);
                h.move_list(epoch, e.delta.pixel_delta(w.line_height()).y, cx);
                cx.stop_propagation();
            }));
        let drag = |release: bool| {
            let handle = handle.clone();
            cx.listener(move |h, y: &Pixels, _, cx| {
                let Pan::Thumb(grip) = h.catalog.pan else {
                    return;
                };
                if h.catalog.epoch != epoch {
                    return;
                }
                let next = px(-grip.target(f32::from(*y)));
                h.move_list(epoch, next - handle.offset().y, cx);
                if release {
                    h.catalog.pan = Pan::Cancelled;
                    cx.notify();
                }
                cx.stop_propagation();
            })
        };
        let moved = drag(false);
        let released = drag(true);
        canvas(
            move |bounds, w, cx| {
                // uniform_list 在 prepaint 才提交新尺寸和键盘定位，不能在 render 读取上一帧。
                let track = Track::read(&handle)?;
                let bold = pressed || p.high_contrast;
                let thumb = simple_live_fluent::indicator(if bold { p.text } else { p.dim })
                    .top(px(track.start))
                    .left(px(if bold { 2. } else { 3.5 }))
                    .w(px(if bold { 6. } else { 3. }))
                    .h(px(track.length))
                    .group_hover("list-scrollbar", |s| s.left(px(2.)).w(px(6.)).bg(p.text));
                let mut rail = rail
                    .aria_min_numeric_value(0.)
                    .aria_max_numeric_value(track.limit.into())
                    .aria_numeric_value(track.position.into())
                    .child(thumb)
                    .into_any_element();
                let origin = point(bounds.left(), handle.bounds().top());
                rail.prepaint_as_root(
                    origin,
                    size(
                        AvailableSpace::Definite(px(GUTTER)),
                        AvailableSpace::Definite(px(track.view)),
                    ),
                    w,
                    cx,
                );
                Some(rail)
            },
            move |_, rail, w, cx| {
                if let Some(mut rail) = rail {
                    rail.paint(w, cx);
                }
                // 拖出窄轨道后继续在本窗口跟踪。只有按在滑块上的左键会消费移动和抬起。
                w.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture
                        && e.pressed_button == Some(MouseButton::Left)
                    {
                        moved(&e.position.y, w, cx);
                    }
                });
                w.on_mouse_event(move |e: &MouseUpEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                        released(&e.position.y, w, cx);
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .bottom_0()
        .right(px(-GUTTER))
        .w(px(GUTTER))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_only_exists_for_a_scrollable_viewport() {
        assert!(Track::new(500., 0., 0.).is_none());
        assert!(Track::new(0., 500., 0.).is_none());
        assert!(Track::new(32.5, 500., 0.).is_none());
        let top = Track::new(508., 508., -10.).unwrap();
        assert_eq!((top.start, top.length), (4., 250.));
        assert_eq!(top.page(254.), None);
        assert_eq!(top.page(255.), Some(-508.));
        let end = Track::new(508., 200_000., 210_000.).unwrap();
        assert_eq!(end.length, 24.);
        assert_eq!(end.start + end.length, 504.);
        assert_eq!(end.page(101.), Some(508.));
    }

    #[test]
    fn grip_preserves_click_offset_and_the_original_end_after_append() {
        let track = Track::new(508., 508., 127.).unwrap();
        let origin = track.start + 15.;
        let grip = Grip { origin, track };
        assert_eq!(grip.target(origin), 127.);
        assert_eq!(grip.target(origin - 100.), 0.);
        assert_eq!(grip.target(origin + 500.), 508.);
        let appended = Track::new(508., 1524., grip.target(origin + 500.)).unwrap();
        assert_eq!(appended.position, 508.);
        assert!(appended.start + appended.length < 504.);
    }
}
