//! 跨互动消息选择。拖动只保存列表行号和 UTF-8 偏移，不持有虚拟行的布局或消息副本。
use super::*;
use gpui::{HighlightStyle, MouseButton, MouseUpEvent, Pixels, Point, TextLayout};
use std::ops::Range;

mod scroll;
pub(super) use scroll::Tracking;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Edge {
    row: usize,
    byte: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Drag {
    anchor: Edge,
    cursor: Edge,
    whole: bool,
}

impl Drag {
    fn ordered(self) -> (Edge, Edge) {
        (self.anchor.min(self.cursor), self.anchor.max(self.cursor))
    }

    // 只有被 list.splice 原样保留的连续区间才可沿用。任一端被裁掉则取消整个选择。
    fn retained(mut self, head: usize, len: usize) -> Option<Self> {
        self.anchor.row = self.anchor.row.checked_sub(head)?;
        self.cursor.row = self.cursor.row.checked_sub(head)?;
        (self.anchor.row.max(self.cursor.row) < len).then_some(self)
    }

    fn range(self, row: usize, text: &str) -> Option<Range<usize>> {
        let (first, last) = self.ordered();
        if !(first.row..=last.row).contains(&row) {
            return None;
        }
        if self.whole {
            return Some(0..text.len());
        }
        let start = if row == first.row { first.byte } else { 0 };
        let end = if row == last.row {
            last.byte
        } else {
            text.len()
        };
        if end > text.len() || start > end {
            return None;
        }
        Some(text.floor_char_boundary(start)..text.floor_char_boundary(end))
    }

    fn copy(self, messages: &[Message]) -> Option<String> {
        let (first, last) = self.ordered();
        let mut out = String::new();
        for (i, message) in messages.get(first.row..=last.row)?.iter().enumerate() {
            if i != 0 {
                out.push_str("\r\n");
            }
            let text = line(message).0;
            let range = self.range(first.row + i, &text)?;
            out.push_str(text.get(range)?);
        }
        (!out.is_empty()).then_some(out)
    }

    // 只在合成源诊断中把完整消息按显示顺序拼接后一次切片，独立比对正式复制结果。
    fn matches_transcript(self, messages: &[Message], text: &str) -> bool {
        let (first, last) = self.ordered();
        let Some(rows) = messages.get(first.row..=last.row) else {
            return false;
        };
        let lines: Vec<_> = rows.iter().map(|m| line(m).0).collect();
        let joined = lines.join("\r\n");
        lines.last().is_some_and(|tail| {
            last.byte <= tail.len()
                && joined.get(first.byte..joined.len() - tail.len() + last.byte) == Some(text)
        })
    }

    pub(super) fn trace(self, messages: &[Message], text: &str) {
        let (first, last) = self.ordered();
        if first.row == last.row {
            return;
        }
        // 不记录正文、昵称或摘要。停帧时相同行号与字节位置可完整确定 Unicode 选区。
        let matches = self.matches_transcript(messages, text);
        println!(
            "chat_span start={} end={} reverse={} bytes={} first_byte={} last_byte={} matches={matches}",
            first.row,
            last.row,
            self.cursor < self.anchor,
            text.len(),
            first.byte,
            last.byte
        );
    }
}

// 一次绘制后到鼠标消息到达前可能有新的聊天批次。定位时只接受同一代、同一条消息。
#[derive(Clone, Copy)]
struct Row {
    index: usize,
    id: u64,
    generation: u64,
}

impl Row {
    fn hit(self, messages: &[Message], byte: usize) -> Option<Edge> {
        let matches = |m: &Message| m.id == self.id && m.generation == self.generation;
        let row = if messages.get(self.index).is_some_and(matches) {
            self.index
        } else {
            messages.iter().position(matches)?
        };
        Some(Edge { row, byte })
    }
}

fn index(layout: &TextLayout, position: Point<Pixels>) -> usize {
    layout
        .index_for_position(position)
        .unwrap_or_else(|nearest| nearest)
}

fn highlight(
    text: gpui::SharedString,
    name_end: usize,
    range: Option<Range<usize>>,
    p: Palette,
) -> StyledText {
    let styled = StyledText::new(text);
    let nickname = if p.high_contrast || p.dark {
        p.dim
    } else {
        gpui::rgb(0x808080)
    };
    let Some(range) = range else {
        return styled.with_highlights([(0..name_end, nickname.into())]);
    };
    let selected = HighlightStyle {
        color: Some(p.background.into()),
        background_color: Some(p.accent.into()),
        ..Default::default()
    };
    // 选区可能跨过昵称和正文的分隔符，GPUI 的字节区间必须互不重叠。
    let prefix = 0..range.start.min(name_end);
    let suffix = range.end..name_end;
    styled.with_highlights(
        [
            (prefix, nickname.into()),
            (range, selected),
            (suffix, nickname.into()),
        ]
        .into_iter()
        .filter(|(r, _)| !r.is_empty()),
    )
}

impl Panel {
    pub(super) fn stop_drag(&mut self) {
        self.drag = None;
        self.tracking = Tracking::default();
    }

    pub(super) fn retain_selection(&mut self, head: usize, retained: &[Message]) {
        self.drag = self.drag.and_then(|d| d.retained(head, retained.len()));
        if self.drag.is_none() {
            self.stop_drag();
        }
        let previous = self.range;
        self.range = previous.and_then(|d| d.retained(head, retained.len()));
        if previous.is_some() && self.range.is_none() {
            // 不能将丢失的跨行选区退化为复制尚存端点的整行。
            self.selected = None;
        } else {
            self.selected = self
                .selected
                .filter(|id| retained.iter().any(|m| m.id == *id));
        }
    }

    pub(super) fn selected_text(&self) -> Option<String> {
        let id = self.selected?;
        match self.range {
            Some(span) => span.copy(&self.messages),
            None => self.messages.iter().find(|m| m.id == id).map(|m| line(m).0),
        }
    }

    pub(super) fn finish_selection(&mut self, cursor: Option<Edge>, cx: &mut Context<Self>) {
        let Some(mut drag) = self.drag else {
            return;
        };
        self.stop_drag();
        if let Some(cursor) = cursor
            && !drag.whole
        {
            drag.cursor = cursor;
        }
        let Some(message) = self.messages.get(drag.cursor.row) else {
            return;
        };
        self.range = (drag.whole || drag.anchor != drag.cursor).then_some(drag);
        self.selected = Some(message.id);
        self.list.pause_following_tail();
        cx.emit(Action::Panel(Choice::Messages));
        cx.notify();
    }

    pub(super) fn chat_row(
        &self,
        i: usize,
        message: &Message,
        owner: gpui::WeakEntity<Self>,
    ) -> gpui::AnyElement {
        let p = self.palette;
        let size = f32::from(self.font_size);
        let (text, end) = line(message);
        let id = message.id;
        let row = Row {
            index: i,
            id,
            generation: message.generation,
        };
        let selected = self.drag.is_none() && self.selected == Some(id);
        let range = self.drag.or(self.range).and_then(|d| d.range(i, &text));
        let (text, icons) =
            crate::emotes::Icons::prepare(text.into(), end, message.images.as_deref());
        let range = range.map(|r| icons.displayed(r.start)..icons.displayed(r.end));
        let styled = highlight(text, end, range, p);
        let icons_down = icons.clone();
        let icons_up = icons.clone();
        let layer = icons.clone().layer(styled.layout().clone(), size);
        let layout = styled.layout().clone();
        let start = layout.clone();
        let finish = layout.clone();
        let down = owner.clone();
        let up = owner.clone();
        div()
            .when_some(self.tracking.pointer, |el, position| {
                el.on_children_prepainted(scroll::hit_visible_row(
                    owner,
                    row,
                    layout,
                    icons,
                    position,
                    self.messages.len(),
                ))
            })
            .id(("message", id))
            .w_full()
            // UWP 项容器 8 + 正文 4，列表焦点框已占 2。
            .px(px(10.))
            .py(px(2.))
            .cursor_text()
            .text_size(px(size))
            .line_height(px((size * 1.45).ceil().max(24.)))
            .hover(|s| s.bg(p.hover))
            .when(selected, |s| s.bg(p.selected))
            .child(styled)
            .children(layer)
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                let byte = icons_down.original(index(&start, event.position));
                let _ = down.update(cx, |panel, cx| {
                    let Some(anchor) = row.hit(&panel.messages, byte) else {
                        return;
                    };
                    if panel.tab != 0 {
                        return;
                    }
                    panel.stop_drag();
                    panel.drag = Some(Drag {
                        anchor,
                        cursor: anchor,
                        whole: event.click_count >= 2,
                    });
                    panel.list.pause_following_tail();
                    cx.notify();
                });
            })
            // 由指针当前所在的行命中端点。面板级释放仅兜底，不能让起点行在捕获阶段抢先结束。
            .on_mouse_up(MouseButton::Left, move |event: &MouseUpEvent, _, cx| {
                let _ = up.update(cx, |panel, cx| {
                    let cursor = row.hit(
                        &panel.messages,
                        icons_up.original(index(&finish, event.position)),
                    );
                    panel.finish_selection(cursor, cx);
                });
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn message(id: u64, text: &str) -> Message {
        Message {
            id,
            generation: 2,
            images: None,
            user: Some("小满".into()),
            text: text.into(),
            at: Duration::ZERO,
            kind: simple_live_danmaku::Kind::Scroll,
            style: Default::default(),
            priority: 0,
        }
    }

    fn drag(a: (usize, usize), b: (usize, usize)) -> Drag {
        Drag {
            anchor: Edge {
                row: a.0,
                byte: a.1,
            },
            cursor: Edge {
                row: b.0,
                byte: b.1,
            },
            whole: false,
        }
    }

    #[test]
    fn reverse_and_forward_span_whole_utf8_characters() {
        let rows = [message(17, "好🌅呀")];
        let a = "小满：".len();
        let b = "小满：好🌅".len();
        assert_eq!(drag((0, b), (0, a)).copy(&rows).as_deref(), Some("好🌅"));
        assert_eq!(
            drag((0, a + 1), (0, b)).copy(&rows).as_deref(),
            Some("好🌅")
        );
        let mut d = drag((0, a), (0, a));
        assert!(d.copy(&rows).is_none());
        d.whole = true;
        assert_eq!(d.copy(&rows).as_deref(), Some("小满：好🌅呀"));
    }

    #[test]
    fn virtual_rows_copy_in_display_order_in_both_directions() {
        let rows = [
            message(31, "你好🌅"),
            message(8, "中间\n第二行"),
            message(9, "再见"),
        ];
        let a = (0, "小满：你".len());
        let b = (2, "小满：再".len());
        for d in [drag(a, b), drag(b, a)] {
            assert_eq!(
                d.copy(&rows).as_deref(),
                Some("好🌅\r\n小满：中间\n第二行\r\n小满：再")
            );
            assert!(d.matches_transcript(&rows, &d.copy(&rows).unwrap()));
            assert!(!d.matches_transcript(&rows, "再🌅\r\n小满：中间\n第二行\r\n小满：好"));
            assert_eq!(d.range(1, "中间"), Some(0.."中间".len()));
            assert_eq!(d.range(3, "外"), None);
        }
    }

    #[test]
    fn same_room_selection_survives_new_rows_on_resume() {
        let before = [
            message(10, "旧"),
            message(11, "你好🌅"),
            message(12, "再见"),
        ];
        let after = [before[1].clone(), before[2].clone(), message(13, "新")];
        let (head, len) = retained_rows(&before, &after);
        assert_eq!((head, len), (1, 2));
        let a = (1, "小满：你".len());
        let b = (2, "小满：再".len());
        for span in [drag(a, b), drag(b, a)] {
            let retained = span.retained(head, len).unwrap();
            assert_eq!(retained.copy(&after), span.copy(&before));
            assert_eq!(retained.copy(&after).as_deref(), Some("好🌅\r\n小满：再"));
        }
    }

    #[test]
    fn trimming_rebases_both_ends_or_discards_the_entire_selection() {
        let rows = [message(2, "头"), message(3, "尾")];
        for d in [drag((3, 3), (4, 3)), drag((4, 3), (3, 3))] {
            assert_eq!(
                d.retained(3, 2).unwrap().copy(&rows).as_deref(),
                Some("满：头\r\n小")
            );
            assert!(d.retained(4, 2).is_none());
            assert!(d.retained(3, 1).is_none());
            assert!(d.retained(0, 0).is_none());
        }
        let row = Row {
            index: 4,
            id: 3,
            generation: 2,
        };
        assert_eq!(row.hit(&rows, 3), Some(Edge { row: 1, byte: 3 }));
        assert!(
            Row {
                generation: 1,
                ..row
            }
            .hit(&rows, 3)
            .is_none()
        );
        assert!(row.hit(&rows[..1], 3).is_none());
    }

    #[test]
    fn invalid_selection_never_copies_an_unrequested_whole_line() {
        let rows = [message(17, "弹幕")];
        for d in [
            drag((0, 0), (0, 52)),
            drag((0, 0), (0, 0)),
            drag((0, 0), (1, 0)),
        ] {
            assert!(d.copy(&rows).is_none());
        }
    }
}
