//! 逐个管理本地屏蔽词。编辑框复用主窗的字形定位与 IME 输入，另限 UTF-16 码元数。
use gpui::{Context, Div, FocusHandle, KeyDownEvent, Stateful, Window, prelude::*, px};
use simple_live_fluent::text_field::{FieldOwner, TextField};

use super::{Action, Choice, Panel};

pub(super) struct Keyword {
    pub(super) field: TextField,
    pub(super) active: Vec<String>,
    pub(super) revision: u64,
    pub(super) hint: Option<&'static str>,
}

impl Keyword {
    pub(super) fn new(focus: FocusHandle) -> Self {
        Self {
            field: TextField::limited(focus, simple_live_danmaku::KEYWORD_UNITS),
            active: Vec::new(),
            revision: 0,
            hint: None,
        }
    }
    pub(super) fn clear(&mut self) {
        self.field.replace_value("");
    }
    pub(super) fn change(&mut self, action: Choice) -> Option<Vec<String>> {
        self.hint = None;
        match action {
            Choice::Clear => {
                self.clear();
                self.active.clear();
            }
            Choice::Remove(index, revision)
                if self.revision == revision && index < self.active.len() =>
            {
                self.active.remove(index);
            }
            Choice::Apply if !self.field.composing() => {
                let word = self.field.value();
                if word.is_empty() {
                    self.hint = Some("请先输入要屏蔽的词");
                    return None;
                }
                if self.active.contains(&word) {
                    self.hint = Some("这个词已经添加过了");
                    return None;
                }
                if self.active.len() >= simple_live_danmaku::MAX_KEYWORDS {
                    self.hint = Some("词表已满，请先移除一个词");
                    return None;
                }
                self.active.push(word);
                self.clear();
            }
            _ => return None,
        }
        self.revision = self.revision.wrapping_add(1);
        Some(self.active.clone())
    }
}

impl FieldOwner for Panel {
    fn field(&mut self) -> &mut TextField {
        &mut self.input.field
    }

    fn field_pressed(&mut self, window: &Window, cx: &mut Context<Self>) {
        // 外层播放器会在空白处按下时收回焦点，不能打断输入法或拖选。
        cx.stop_propagation();
        if !self.editing(window) || self.focus != Some(Action::Panel(Choice::Keyword)) {
            cx.emit(Action::Panel(Choice::Keyword));
        }
    }

    fn field_changed(&mut self) {
        self.input.hint = None;
    }
}

impl Panel {
    #[cfg(feature = "client")]
    pub(in crate::room) fn saved_interaction(&self) -> (u16, usize, &[String]) {
        (self.font_size, self.limit, &self.input.active)
    }

    /// 仅在新建房间、首条消息到达前使用。偏好加载时已验证每个词的 UTF-16 长度。
    #[cfg(feature = "client")]
    pub(in crate::room) fn restore_interaction(
        &mut self,
        font_size: Option<u16>,
        limit: Option<usize>,
        keywords: Vec<String>,
    ) -> Vec<String> {
        self.font_size = font_size.unwrap_or(self.font_size);
        self.limit = limit.unwrap_or(self.limit);
        self.input.clear();
        self.input.active = keywords;
        self.input.active.clone()
    }

    pub(in crate::room) fn editing(&self, window: &Window) -> bool {
        self.tab == 2 && self.input.field.focus.is_focused(window)
    }

    pub(in crate::room) fn composing(&self) -> bool {
        self.input.field.composing()
    }

    pub(in crate::room) fn edit_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.edit_field_key(event, window, cx)
    }

    pub(super) fn keyword_field(&self, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        self.input
            .field
            .element(
                "room-keyword",
                "输入关键字",
                self.palette.into(),
                window,
                cx,
            )
            .aria_label("输入屏蔽关键字")
            .w_full()
            .h(px(32.))
            .px(px(6.))
            .when(
                self.focus == Some(Action::Panel(Choice::Keyword)),
                |field| field.border_color(self.palette.accent),
            )
    }
}
