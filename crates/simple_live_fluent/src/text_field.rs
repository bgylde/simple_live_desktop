//! 单行文本框，供主窗搜索、设置与直播间屏蔽词编辑使用。编辑与 GPUI 字形使用 UTF-8 字节位置，仅在 IME 边界转换 UTF-16。
use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Div, Entity, FocusHandle, InputHandler,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Rgba, Role,
    ShapedLine, SharedString, Stateful, TextAlign, TextRun, UTF16Selection, Window, canvas, div,
    fill, point, prelude::*, px, size,
};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy)]
pub struct FieldStyle {
    pub text: Rgba,
    pub dim: Rgba,
    pub surface: Rgba,
    pub line: Rgba,
    pub accent: Rgba,
    pub selected: Rgba,
    pub high_contrast: bool,
}

pub struct TextField {
    pub focus: FocusHandle,
    edit: Editor,
    layout: Option<Layout>,
    dragging: bool,
}

struct Layout {
    line: ShapedLine,
    bounds: Bounds<Pixels>,
    scroll: Pixels,
}

impl Layout {
    fn x(&self, index: usize) -> Pixels {
        self.bounds.left() - self.scroll + self.line.x_for_index(index)
    }
}

impl TextField {
    pub fn new(focus: FocusHandle) -> Self {
        Self {
            focus,
            edit: Editor::default(),
            layout: None,
            dragging: false,
        }
    }

    /// 在布局的 4096 字节上限之外，按平台协议限制 UTF-16 码元数。
    pub fn limited(focus: FocusHandle, units: usize) -> Self {
        let mut input = Self::new(focus);
        input.edit.limit_utf16 = Some(units);
        input
    }

    /// 最多四位十进制数字。越界粘贴整次拒绝，不能把长整数悄悄截成另一数值。
    pub fn integer(focus: FocusHandle, value: u16) -> Self {
        let mut input = Self::new(focus);
        input.edit.integer = true;
        input.replace_value(&value.min(9999).to_string());
        input.select_all();
        input
    }

    pub fn insert(&mut self, value: &str) {
        self.edit.replace(None, value);
    }
    pub fn replace_value(&mut self, value: &str) {
        self.edit = Editor {
            limit_utf16: self.edit.limit_utf16,
            integer: self.edit.integer,
            ..Editor::default()
        };
        self.layout = None;
        self.dragging = false;
        self.insert(value);
    }
    pub fn select_all(&mut self) {
        self.edit.anchor = 0;
        self.edit.caret = self.edit.text.len();
    }
    /// 保留用户输入的空白。即便没有可提交的关键字，也允许一键清空。
    pub fn has_text(&self) -> bool {
        !self.edit.text.is_empty()
    }
    pub fn value(&self) -> String {
        self.edit.text.trim().to_owned()
    }

    pub fn composing(&self) -> bool {
        self.edit.marked.is_some()
    }

    // 快速连续输入时，上次绘制的字节位置可能已失效。占位文字也不能被选中。
    fn current_layout(&self) -> Option<&Layout> {
        self.layout
            .as_ref()
            .filter(|l| l.line.text.as_str() == self.edit.text)
    }

    fn hit(&self, position: Point<Pixels>) -> usize {
        let Some(layout) = self.current_layout() else {
            return self.edit.caret;
        };
        let x = position.x - layout.bounds.left() + layout.scroll;
        let index = layout.line.closest_index_for_x(x);
        if index == self.edit.text.len() {
            return self
                .edit
                .hit_tail(x, layout.line.width(), |i| layout.line.x_for_index(i));
        }
        self.edit.snap_to_grapheme(index)
    }
}

#[derive(Default)]
struct Editor {
    text: String,
    anchor: usize,
    caret: usize,
    marked: Option<Range<usize>>,
    limit_utf16: Option<usize>,
    integer: bool,
}

/// 将越界位置夹至文本尾，代理对中间的位置向前对齐。
fn byte_offset(text: &str, mut utf16: usize) -> usize {
    for (i, ch) in text.char_indices() {
        if utf16 < ch.len_utf16() {
            return i;
        }
        utf16 -= ch.len_utf16();
    }
    text.len()
}

impl Editor {
    // GPUI 0.3 在最后一个字形原点之后直接返回行尾。最后一个字簇
    // 仍有左右两个插入位置，尤其是高 DPI 下靠近原点的取整误差。
    fn hit_tail(&self, x: Pixels, width: Pixels, position: impl FnOnce(usize) -> Pixels) -> usize {
        if x < width
            && let Some((last, _)) = self.text.grapheme_indices(true).next_back()
            && x - position(last) <= width - x
        {
            return last;
        }
        self.text.len()
    }

    fn snap_to_grapheme(&self, index: usize) -> usize {
        if index >= self.text.len() {
            return self.text.len();
        }
        self.text
            .grapheme_indices(true)
            .take_while(|&(i, _)| i <= index)
            .last()
            .map_or(0, |(i, _)| i)
    }

    fn bytes(&self, utf16: Range<usize>) -> Range<usize> {
        let start = byte_offset(&self.text, utf16.start);
        start..byte_offset(&self.text, utf16.end).max(start)
    }

    fn utf16(&self, bytes: Range<usize>) -> Range<usize> {
        let offset = |i| self.text[..i].encode_utf16().count();
        offset(bytes.start)..offset(bytes.end)
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn move_to(&mut self, to: usize, extend: bool) {
        self.caret = to;
        if !extend {
            self.anchor = to;
        }
    }

    fn step(&self, backward: bool) -> usize {
        let mut boundaries = self.text.grapheme_indices(true).map(|(i, _)| i);
        if backward {
            boundaries.rfind(|&i| i < self.caret).unwrap_or(0)
        } else {
            boundaries
                .find(|&i| i > self.caret)
                .unwrap_or(self.text.len())
        }
    }

    fn paste(&mut self, text: &str) {
        if self.integer {
            if text.len() <= 64 && !text.trim().is_empty() {
                self.replace(None, text.trim());
            }
            return;
        }
        if self.limit_utf16.is_some() {
            // 屏蔽词沿用旧版的单行过滤，不把换行符变成词内空格。
            self.replace(None, text);
            return;
        }
        // 分享文案常在网址后另起一行。直接删除分隔符会把下一行拼到房间号上。
        // 粘贴超长文本时和编辑器共用同一字节上限。
        let end = text.floor_char_boundary(text.len().min(4096));
        let one_line = text[..end].replace(['\n', '\r', '\t', '\u{2028}', '\u{2029}'], " ");
        self.replace(None, &one_line);
    }

    fn replace(&mut self, utf16: Option<Range<usize>>, text: &str) -> Range<usize> {
        let range = utf16
            .map(|r| self.bytes(r))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection());
        let digits;
        let text = if self.integer {
            let space = 4usize.saturating_sub(self.text.len() - range.len());
            if text.len() > space * 3
                || text.chars().count() > space
                || !text
                    .chars()
                    .all(|c| c.is_ascii_digit() || ('０'..='９').contains(&c))
            {
                return self.caret..self.caret;
            }
            digits = text
                .chars()
                .map(|c| {
                    if c.is_ascii() {
                        c
                    } else {
                        char::from(b'0' + (c as u32 - '０' as u32) as u8)
                    }
                })
                .collect::<String>();
            digits.as_str()
        } else {
            text
        };
        // 限制单行布局开销，截断大段粘贴时保留完整的 UTF-8 字符。
        let limit = 4096 - (self.text.len() - range.len());
        let mut remaining = self.limit_utf16.map_or(usize::MAX, |units| {
            let before = self.text[..range.start].encode_utf16().count();
            let after = self.text[range.end..].encode_utf16().count();
            units.saturating_sub(before + after)
        });
        let mut insert = String::new();
        for ch in text
            .chars()
            .filter(|c| !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}'))
        {
            if insert.len() + ch.len_utf8() > limit || ch.len_utf16() > remaining {
                break;
            }
            remaining -= ch.len_utf16();
            insert.push(ch);
        }
        let inserted = range.start..range.start + insert.len();
        self.text.replace_range(range, &insert);
        self.marked = None;
        self.move_to(inserted.end, false);
        inserted
    }

    fn compose(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
    ) {
        let r = self.replace(range, text);
        if self.integer && r.is_empty() && !text.is_empty() {
            return;
        }
        if let Some(sel) = selection {
            // IME 的选区相对于本次预编辑串，并非相对于整个输入框。
            let marked = &self.text[r.clone()];
            self.anchor = r.start + byte_offset(marked, sel.start);
            self.caret = r.start + byte_offset(marked, sel.end);
        }
        self.marked = (!r.is_empty()).then_some(r);
    }
}

/// 输入和绑定控件共用同一实体，避免每帧创建一个仅用于输入的子视图。
pub trait FieldOwner: Sized + 'static {
    fn field(&mut self) -> &mut TextField;
    fn field_pressed(&mut self, _window: &Window, _cx: &mut Context<Self>) {}
    fn field_changed(&mut self) {}

    fn edit_field_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let input = self.field();
        if !input.focus.is_focused(window) || input.composing() || modifiers.alt {
            return false;
        }
        let edit = &mut input.edit;
        let selection = edit.selection();
        let mut changed = false;
        match (modifiers.secondary(cx), key) {
            (true, "a") => {
                edit.anchor = 0;
                edit.caret = edit.text.len();
            }
            (true, "c" | "x") if !selection.is_empty() => {
                cx.write_to_clipboard(ClipboardItem::new_string(edit.text[selection].to_owned()));
                if key == "x" {
                    edit.replace(None, "");
                    changed = true;
                }
            }
            (true, "v") => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    edit.paste(&text);
                    changed = true;
                }
            }
            #[cfg(target_os = "macos")]
            (true, "left" | "right") => {
                let to = if key == "left" { 0 } else { edit.text.len() };
                edit.move_to(to, modifiers.shift);
            }
            (false, "backspace" | "delete") => {
                if selection.is_empty() {
                    edit.anchor = edit.step(key == "backspace");
                }
                edit.replace(None, "");
                changed = true;
            }
            (false, "left" | "right" | "home" | "end") => {
                let to = match key {
                    "home" => 0,
                    "end" => edit.text.len(),
                    "left" if !modifiers.shift && !selection.is_empty() => selection.start,
                    "right" if !modifiers.shift && !selection.is_empty() => selection.end,
                    _ => edit.step(key == "left"),
                };
                edit.move_to(to, modifiers.shift);
            }
            _ => return false,
        }
        if changed {
            window.notify_text_input_changed(&input.focus);
            self.field_changed();
        } else {
            window.notify_text_selection_changed(&input.focus);
        }
        cx.notify();
        true
    }
}

impl TextField {
    pub fn element<T: FieldOwner>(
        &self,
        id: &'static str,
        placeholder: &'static str,
        p: FieldStyle,
        window: &Window,
        cx: &Context<T>,
    ) -> Stateful<Div> {
        let focus = self.focus.clone();
        let focused = focus.is_focused(window);
        let entity = cx.entity();
        let edit = &self.edit;
        let (text, color): (SharedString, _) = if edit.text.is_empty() {
            (placeholder.into(), p.dim)
        } else {
            (edit.text.clone().into(), p.text)
        };
        let caret = edit.caret;
        let selection = edit.selection();
        let marked = edit.marked.clone();
        let scroll = self.layout.as_ref().map_or(px(0.), |l| l.scroll);
        let line = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                window.handle_input(
                    &focus,
                    Handler {
                        owner: entity.clone(),
                        bounds,
                    },
                    cx,
                );
                let run = TextRun {
                    len: text.len(),
                    font: window.text_style().font(),
                    color: color.into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window.text_system().shape_line(text, px(14.), &[run], None);
                let x = line.x_for_index(caret);
                let visible = (bounds.size.width - px(2.)).max(px(0.));
                let scroll = scroll
                    .min(line.width() - visible)
                    .min(x)
                    .max(x - visible)
                    .max(px(0.));
                let layout = Layout {
                    line,
                    bounds,
                    scroll,
                };
                let vertical = |i| point(layout.x(i), bounds.top());
                if focused && !selection.is_empty() {
                    let a = vertical(selection.start);
                    let b = point(layout.x(selection.end), bounds.bottom());
                    if p.high_contrast {
                        window.paint_quad(fill(
                            Bounds::from_corners(point(a.x, b.y - px(2.)), b),
                            p.accent,
                        ));
                    } else {
                        window.paint_quad(fill(Bounds::from_corners(a, b), p.selected));
                    }
                }
                let _ = layout.line.paint(
                    point(bounds.left() - scroll, bounds.top()),
                    bounds.size.height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                if focused && let Some(r) = marked {
                    window.paint_quad(fill(
                        Bounds::from_corners(
                            point(layout.x(r.start), bounds.bottom() - px(1.)),
                            point(layout.x(r.end), bounds.bottom()),
                        ),
                        p.accent,
                    ));
                }
                if focused && selection.is_empty() {
                    window.paint_quad(fill(
                        Bounds::new(vertical(caret), size(px(1.5), bounds.size.height)),
                        p.accent,
                    ));
                }
                entity.update(cx, |owner, _| owner.field().layout = Some(layout));
            },
        )
        .size_full();
        div()
            .id(id)
            .role(Role::TextInput)
            .aria_label(placeholder)
            .track_focus(&self.focus)
            .flex_none()
            .flex()
            .items_center()
            .min_w_0()
            .h(px(36.))
            .px(px(8.))
            .bg(p.surface)
            .rounded(px(5.))
            .border_1()
            .border_color(if focused { p.accent } else { p.line })
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|owner, event: &MouseDownEvent, window, cx| {
                    owner.field_pressed(window, cx);
                    let input = owner.field();
                    if input.composing() && input.focus.is_focused(window) {
                        return;
                    }
                    input.focus.focus(window, cx);
                    window.request_virtual_keyboard();
                    input.dragging = event.click_count == 1;
                    if input.dragging {
                        input
                            .edit
                            .move_to(input.hit(event.position), event.modifiers.shift);
                    } else {
                        input.select_all();
                    }
                    window.notify_text_selection_changed(&input.focus);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|owner, event: &MouseMoveEvent, window, cx| {
                let input = owner.field();
                if input.dragging
                    && event.dragging()
                    && input.focus.is_focused(window)
                    && !input.composing()
                {
                    input.edit.move_to(input.hit(event.position), true);
                    window.notify_text_selection_changed(&input.focus);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|h, _, _, _| h.field().dragging = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|h, _, _, _| h.field().dragging = false),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(22.))
                    .overflow_hidden()
                    .child(line),
            )
    }
}

// GPUI 的 ElementInputHandler 需要视图各自实现 EntityInputHandler。
// 这里直接把平台输入转发到已有实体里的文本框，主窗与播放器共用同一套 IME 换算。
struct Handler<T> {
    owner: Entity<T>,
    bounds: Bounds<Pixels>,
}

impl<T: FieldOwner> Handler<T> {
    fn read<R>(&self, cx: &mut App, f: impl FnOnce(&TextField) -> R) -> R {
        self.owner.update(cx, |owner, _| f(owner.field()))
    }

    fn change(&self, window: &mut Window, cx: &mut App, edit: impl FnOnce(&mut Editor)) {
        self.owner.update(cx, |owner, cx| {
            let input = owner.field();
            edit(&mut input.edit);
            window.notify_text_input_changed(&input.focus);
            owner.field_changed();
            cx.notify();
        });
    }
}

impl<T: FieldOwner> InputHandler for Handler<T> {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<String> {
        self.read(cx, |input| {
            let edit = &input.edit;
            let r = edit.bytes(range);
            *actual = Some(edit.utf16(r.clone()));
            Some(edit.text[r].to_owned())
        })
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<UTF16Selection> {
        self.read(cx, |input| {
            let edit = &input.edit;
            Some(UTF16Selection {
                range: edit.utf16(edit.selection()),
                reversed: edit.caret < edit.anchor,
            })
        })
    }

    fn set_selected_text_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut App) {
        self.owner.update(cx, |owner, cx| {
            let input = owner.field();
            let r = input.edit.bytes(range);
            input.edit.anchor = r.start;
            input.edit.caret = r.end;
            window.notify_text_selection_changed(&input.focus);
            cx.notify();
        });
    }

    fn text_length_utf16(&mut self, _: &mut Window, cx: &mut App) -> Option<usize> {
        self.read(cx, |input| Some(input.edit.text.encode_utf16().count()))
    }

    fn marked_text_range(&mut self, _: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.read(cx, |input| {
            input.edit.marked.clone().map(|r| input.edit.utf16(r))
        })
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut App) {
        self.change(window, cx, |edit| edit.marked = None);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.change(window, cx, |edit| {
            edit.replace(range, text);
        });
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.change(window, cx, |edit| edit.compose(range, text, selection));
    }

    fn element_bounds(&mut self, _: &mut Window, _: &mut App) -> Option<Bounds<Pixels>> {
        Some(self.bounds)
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        let bounds = self.bounds;
        self.read(cx, |input| {
            let Some(layout) = input.current_layout() else {
                return Some(bounds);
            };
            let bytes = input.edit.bytes(range);
            let x = |i| layout.x(i).max(bounds.left()).min(bounds.right() - px(1.));
            let left = x(bytes.start);
            Some(Bounds::new(
                point(left, bounds.top()),
                size((x(bytes.end) - left).max(px(1.)), bounds.size.height),
            ))
        })
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<usize> {
        self.read(cx, |input| {
            Some(input.edit.text[..input.hit(point)].encode_utf16().count())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_rejects_mixed_pastes_without_losing_selection() {
        let mut e = Editor {
            integer: true,
            ..Editor::default()
        };
        e.replace(None, "200");
        e.anchor = 0;
        for bad in ["12345", "5.0", "-4", "3\n1", "M", "1个", " "] {
            e.paste(bad);
            assert_eq!(e.selection(), 0..3);
            assert_eq!(e.text, "200");
        }
        e.paste(" １２3４ ");
        assert_eq!(e.text, "1234");
        e.replace(None, "5");
        assert_eq!(e.text, "1234");
        e.replace(Some(1..3), "０");
        assert_eq!(e.text, "104");
        e.replace(Some(0..3), "");
        assert!(e.text.is_empty());
    }

    #[test]
    fn pasted_share_links_do_not_swallow_text_on_another_line() {
        let mut edit = Editor::default();
        edit.paste("分享\nhttps://live.bilibili.com/12\r\n345");
        assert_eq!(
            edit.text.split_whitespace().nth(1),
            Some("https://live.bilibili.com/12")
        );
    }

    #[test]
    fn composing_replaces_only_the_marked_range() {
        let mut edit = Editor::default();
        edit.replace(None, "🎬台");
        edit.compose(Some(2..2), "bo", Some(1..2));
        assert_eq!(edit.utf16(edit.selection()), 3..4);
        edit.compose(None, "播", Some(1..1));
        assert_eq!(edit.text, "🎬播台");
        edit.replace(None, "直播");
        assert_eq!(edit.text, "🎬直播台");
        assert_eq!(edit.utf16(edit.selection()), 4..4);
        assert!(edit.marked.is_none());
        assert_eq!(edit.bytes(1..usize::MAX), 0..edit.text.len());
    }

    #[test]
    fn selection_and_deletion_use_whole_graphemes() {
        let mut edit = Editor::default();
        edit.replace(None, "直播👩‍💻e\u{301}");
        edit.move_to(edit.step(true), true);
        assert_eq!(&edit.text[edit.selection()], "e\u{301}");
        edit.move_to(edit.step(true), true);
        assert_eq!(&edit.text[edit.selection()], "👩‍💻e\u{301}");
        edit.replace(None, "间\r\n\u{2028}");
        assert_eq!(edit.text, "直播间");
        edit.replace(None, &"🎬".repeat(4096));
        assert_eq!(edit.text.len(), 4093);
    }

    #[test]
    fn keyword_budget_excludes_replaced_text_and_never_splits_surrogates() {
        let mut edit = Editor {
            limit_utf16: Some(64),
            ..Editor::default()
        };
        edit.paste(&format!("{}\r\n😀", "弹".repeat(63)));
        assert_eq!(edit.text, "弹".repeat(63));
        edit.replace(Some(1..2), "🎬截断");
        assert_eq!(edit.utf16(edit.selection()), 3..3);
        assert_eq!(edit.text, format!("弹🎬{}", "弹".repeat(61)));
        edit.compose(Some(1..3), "bo", Some(0..2));
        assert_eq!(edit.utf16(edit.selection()), 1..3);
        edit.compose(None, "播", Some(1..1));
        edit.replace(None, "播放中");
        assert_eq!(edit.text, format!("弹播放{}", "弹".repeat(61)));
        assert_eq!(edit.text.encode_utf16().count(), 64);
    }

    #[test]
    fn final_glyph_uses_both_caret_positions_after_fractional_dpi_rounding() {
        let mut edit = Editor::default();
        for last in ["霞", "👩‍💻", "e\u{301}"] {
            edit.replace(Some(0..usize::MAX), &format!("晚多余{last}"));
            let hit = |x| {
                edit.hit_tail(px(x), px(56.), |i| {
                    assert_eq!(i, "晚多余".len());
                    px(42.)
                })
            };
            // 175% 下的 74 个物理像素略超过第三个全角字的末端。
            assert_eq!(hit(74. / 1.75), "晚多余".len());
            assert_eq!(hit(49.), "晚多余".len());
            assert_eq!(hit(49.1), edit.text.len());
            assert_eq!(hit(56.), edit.text.len());
        }
    }

    #[test]
    fn pointer_and_shift_selection_preserve_anchor_in_both_directions() {
        let mut edit = Editor::default();
        edit.replace(None, "甲👩‍💻乙e\u{301}丙");
        let left = edit.snap_to_grapheme("甲👩".len());
        let right = edit.snap_to_grapheme("甲👩‍💻乙e".len());
        edit.move_to(left, false);
        edit.move_to(right, true);
        let selection = edit.selection();
        assert_eq!(&edit.text[selection.clone()], "👩‍💻乙");
        edit.move_to(right, false);
        edit.move_to(left, true);
        assert_eq!(selection, edit.selection());
        assert!(edit.caret < edit.anchor);
        edit.replace(None, "");
        assert_eq!(edit.text, "甲e\u{301}丙");
        assert_eq!(edit.utf16(edit.selection()), 1..1);
    }
}
