//! 拖选期间只记录指针位置。换行、缩放、滚动和列表裁剪后均按本帧实际文字重新命中。
use super::*;
use gpui::{App, Bounds, DispatchPhase, MouseMoveEvent, Task, WeakEntity, canvas};
use std::time::Duration;

const PERIOD: Duration = Duration::from_millis(45);

#[derive(Default)]
pub(in crate::room::panel) struct Tracking {
    pub(super) pointer: Option<Point<Pixels>>,
    timer: Option<Task<()>>,
}

/// 靠边缓慢移动，向外拖加速。单步不超过虚拟列表单侧预排的 60 DIP。
fn step(view: Bounds<Pixels>, y: Pixels) -> Pixels {
    let band = (view.size.height / 4.).min(px(16.));
    let top = view.top() + band - y;
    let bottom = y - (view.bottom() - band);
    if band <= px(0.) || top.max(bottom) <= px(0.) {
        return px(0.);
    }
    let distance = (top.max(bottom) + px(4.))
        .min(px(40.))
        .min(view.size.height / 2.);
    if top > bottom { -distance } else { distance }
}

// 跟随模式在布局前的 logical_scroll_top 可能是尾后哨兵，直接
// scroll_by(-20) 会从末行底部开始减，随后又被布局吸回原处。滚动条使用视口顶部。
fn target(current: Pixels, max: Pixels, delta: Pixels) -> Option<Pixels> {
    let current = current.clamp(px(0.), max);
    let next = (current + delta).clamp(px(0.), max);
    (next != current).then_some(next)
}

fn pin_tail(list: &ListState, height: Pixels) {
    list.pause_following_tail();
    // 停在末尾时 GPUI 仍可能用“尾后”表示顶部。必须在 splice 之前换成
    // 实际首个可见行的锚点，否则新消息会推走鼠标下的内容。
    if list.logical_scroll_top().item_ix == list.item_count() && height > px(0.) {
        list.scroll_by(-height);
    }
}

fn project(
    view: Bounds<Pixels>,
    row: Bounds<Pixels>,
    mut position: Point<Pixels>,
    first: bool,
    last: bool,
) -> Option<Point<Pixels>> {
    if view.size.height < px(1.) || view.size.width <= px(0.) {
        return None;
    }
    // 保留局部可见的超长消息内的实际行，不能一律选到整条消息首尾。
    position.y = position.y.clamp(view.top(), view.bottom() - px(0.5));
    if (!first && position.y < row.top()) || (!last && position.y >= row.bottom()) {
        return None;
    }
    Some(position)
}

pub(super) fn hit_visible_row(
    owner: WeakEntity<Panel>,
    row: Row,
    layout: TextLayout,
    icons: crate::emotes::Icons,
    position: Point<Pixels>,
    count: usize,
) -> impl Fn(Vec<Bounds<Pixels>>, &mut Window, &mut App) + 'static {
    move |bounds, window, cx| {
        let Some(text) = bounds.first() else { return };
        let Some(hit) = project(
            window.content_mask().bounds,
            text.dilate(px(2.)),
            position,
            row.index == 0,
            row.index + 1 == count,
        ) else {
            return;
        };
        let byte = icons.original(index(&layout, hit));
        // 此时 ListState 正在可变借用。只把命中的 ID 和偏移带到布局之后。
        let owner = owner.clone();
        cx.defer(move |cx| {
            let _ = owner.update(cx, |panel, cx| {
                if panel.tracking.pointer == Some(position)
                    && let Some(d) = &mut panel.drag
                    && let Some(cursor) = row.hit(&panel.messages, byte)
                    && cursor != d.cursor
                {
                    d.cursor = cursor;
                    cx.notify();
                }
            });
        });
    }
}

impl Room {
    pub(in crate::room) fn cancel_chat_drag(&self, cx: &mut Context<Self>) -> bool {
        if self.panel.read(cx).drag.is_none() {
            return false;
        }
        self.panel.update(cx, |panel, cx| {
            panel.stop_drag();
            cx.notify();
        });
        true
    }
}

impl Panel {
    pub(in crate::room::panel) fn freeze_drag_view(&self) {
        pin_tail(&self.list, self.list.viewport_bounds().size.height);
    }

    // 普通 on_mouse_move 只收到悬停区内的移动。捕获阶段也能处理跨越列表边缘的移动。
    pub(in crate::room::panel) fn track_drag(
        &self,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let owner = cx.weak_entity();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let Some(owner) = owner.upgrade() else { return };
                    let Some(drag) = owner.read(cx).drag else {
                        return;
                    };
                    if !event.dragging() {
                        owner.update(cx, |panel, cx| {
                            panel.stop_drag();
                            cx.notify();
                        });
                    } else if !drag.whole {
                        owner.update(cx, |panel, cx| panel.track_pointer(event.position, cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    fn scroll_target(&self) -> Option<Pixels> {
        let pointer = self.tracking.pointer?;
        let view = self.list.viewport_bounds();
        let delta = step(view, pointer.y);
        if delta == px(0.) {
            return None;
        }
        target(
            -self.list.scroll_px_offset_for_scrollbar().y,
            self.list.max_offset_for_scrollbar().y,
            delta,
        )
    }

    fn track_pointer(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.tracking.pointer.replace(position) != Some(position) {
            cx.notify();
        }
        if self.scroll_target().is_none() {
            self.tracking.timer = None;
        } else if self.tracking.timer.is_none() {
            self.tracking.timer = Some(cx.spawn(async move |this, cx| {
                let mut previous = None;
                loop {
                    cx.background_executor().timer(PERIOD).await;
                    let again = this.update(cx, |panel, cx| {
                        let top = panel.list.logical_scroll_top();
                        // 停在边界或尚无新布局时不反复请求空帧。
                        let Some(next) = panel.scroll_target().filter(|_| previous != Some(top))
                        else {
                            panel.tracking.timer = None;
                            return false;
                        };
                        previous = Some(top);
                        panel
                            .list
                            .set_offset_from_scrollbar(gpui::point(px(0.), -next));
                        cx.notify();
                        true
                    });
                    if !matches!(again, Ok(true)) {
                        break;
                    }
                }
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    fn rect(top: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(50.), px(top)), size(px(200.), px(height)))
    }

    #[test]
    fn edge_speed_is_bounded_and_resting_at_either_limit_stops() {
        let view = rect(100., 200.);
        assert_eq!(step(view, px(200.)), px(0.));
        assert_eq!(step(view, px(100.)), -step(view, px(300.)));
        assert!(step(view, px(100.)) < step(view, px(112.)));
        assert_eq!(step(view, px(-800.)), px(-40.));
        assert_eq!(step(view, px(1100.)), px(40.));
        assert_eq!(step(rect(0., 8.), px(30.)), px(4.));
        assert_eq!(step(rect(0., 0.), px(-100.)), px(0.));
        assert_eq!(target(px(0.), px(200.), px(-40.)), None);
        assert_eq!(target(px(200.), px(200.), px(40.)), None);
        assert_eq!(target(px(0.), px(0.), px(40.)), None);
        assert_eq!(target(px(398.), px(200.), px(-20.)), Some(px(180.)));
        assert_eq!(target(px(190.), px(200.), px(40.)), Some(px(200.)));
    }

    #[test]
    fn clipping_a_wrapped_message_tracks_the_visible_line_only() {
        let view = rect(100., 160.);
        let tall = rect(70., 240.);
        let pointer = |y| point(px(60.), px(y));
        assert_eq!(
            project(view, tall, pointer(40.), false, false),
            Some(pointer(100.))
        );
        assert_eq!(
            project(view, tall, pointer(450.), false, false),
            Some(pointer(259.5))
        );
        // 虚拟行边界只命中一次，滚动后同一坐标命中新布局。
        assert_eq!(
            project(view, rect(85., 45.), pointer(130.), false, false),
            None
        );
        assert_eq!(
            project(view, rect(130., 45.), pointer(130.), false, false),
            Some(pointer(130.))
        );
        assert_eq!(
            project(view, rect(70., 30.), pointer(40.), false, false),
            None
        );
        assert_eq!(project(rect(0., 0.), tall, pointer(40.), true, true), None);
    }

    #[test]
    fn virtual_tail_is_pinned_before_append_and_rebased_on_trim() {
        let list =
            ListState::new(100, ListAlignment::Top, px(60.)).with_uniform_item_height(px(28.));
        list.set_follow_mode(FollowMode::Tail);
        assert_eq!(list.logical_scroll_top().item_ix, 100);
        pin_tail(&list, px(272.));
        assert!(!list.is_following_tail());
        assert_eq!(list.logical_scroll_top().item_ix, 90);
        assert_eq!(list.logical_scroll_top().offset_in_item, px(8.));
        list.splice(0..7, 0);
        list.splice(93..93, 7);
        assert_eq!(list.logical_scroll_top().item_ix, 83);
        pin_tail(&list, px(272.));
        assert_eq!(list.logical_scroll_top().item_ix, 83);
        assert_eq!(list.logical_scroll_top().offset_in_item, px(8.));
    }
}
