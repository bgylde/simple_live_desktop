use super::*;
use simple_live_sites::douyu_cookie as cookie;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    Disabled,
    Empty,
    Busy,
    Saved,
    RestoreFailed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Operation {
    Restore,
    Save,
    Clear,
}

impl State {
    pub(super) fn help(self) -> &'static str {
        match self {
            Self::Disabled => "",
            Self::Empty => "请复制已登录的斗鱼网页 Cookie，保存后启动时自动恢复",
            Self::Busy => "正在访问系统凭据服务…",
            Self::Saved => "已保存到系统凭据服务，仅用于斗鱼取流",
            Self::RestoreFailed => "未能恢复，可更换或清除已保存的 Cookie",
        }
    }

    pub(super) fn can_clear(self) -> bool {
        matches!(self, Self::Saved | Self::RestoreFailed)
    }

    fn allows(self, op: Operation) -> bool {
        match op {
            Operation::Restore => self == Self::Empty,
            Operation::Save => self == Self::Empty || self.can_clear(),
            Operation::Clear => self.can_clear(),
        }
    }

    fn after(self, op: Operation, result: &Result<bool, cookie::Error>) -> Self {
        match result {
            Ok(true) => Self::Saved,
            Ok(false) => Self::Empty,
            Err(_) if op == Operation::Restore => Self::RestoreFailed,
            Err(_) => self,
        }
    }
}

impl Home {
    pub(super) fn douyu_cookie_controls(&self, cx: &Context<Self>) -> Div {
        let state = self.form.douyu;
        if !state.allows(Operation::Save) {
            return div();
        }
        let focused = self.form.active == Some(Row::DouyuCookie);
        let button = |id, label, action, clear| {
            self.button(id, label, action, cx)
                .bg(self.palette.hover)
                .border_2()
                .border_color(gpui::rgba(0))
                .when(focused && self.form.douyu_clear_focused == clear, |el| {
                    el.border_color(self.palette.accent)
                        .aria_active_descendant()
                })
                .child(label)
        };
        let label = if state.can_clear() {
            "从剪贴板更换"
        } else {
            "从剪贴板保存"
        };
        div()
            .flex()
            .gap(px(6.))
            .child(button(
                "save-douyu-cookie",
                label,
                Row::DouyuCookie.action(),
                false,
            ))
            .when(state.can_clear(), |el| {
                el.child(button(
                    "clear-douyu-cookie",
                    "清除",
                    Action::Setting(Command::ForgetDouyuCookie),
                    true,
                ))
            })
    }

    pub(crate) fn restore_douyu_cookie(&mut self, cx: &mut Context<Self>) {
        self.update_douyu_cookie(Operation::Restore, cx);
    }

    pub(super) fn update_douyu_cookie(&mut self, op: Operation, cx: &mut Context<Self>) {
        let previous = self.form.douyu;
        if !previous.allows(op) || (op != Operation::Restore && self.page != Page::Settings) {
            return;
        }
        // 只有用户主动选择保存时才读取剪贴板。原文不进入搜索框、表单或设置库。
        let value = if op == Operation::Save {
            let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
                self.notice = Some("剪贴板中没有文本".into());
                return;
            };
            text
        } else {
            String::new()
        };
        self.form.douyu = State::Busy;
        self.form.douyu_clear_focused = false;
        let task = cx.background_executor().spawn(async move {
            match op {
                Operation::Restore => cookie::restore(),
                Operation::Save => cookie::save(&value).map(|_| true),
                Operation::Clear => cookie::clear().map(|_| false),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |home, cx| {
                home.form.douyu = previous.after(op, &result);
                if op != Operation::Restore && home.page == Page::Settings {
                    home.notice = Some(match &result {
                        Ok(true) => "斗鱼 Cookie 已保存".into(),
                        Ok(false) => "斗鱼 Cookie 已清除".into(),
                        Err(_) if op == Operation::Clear => {
                            "无法清除斗鱼 Cookie，请稍后重试".into()
                        }
                        Err(error) => error.to_string(),
                    });
                }
                // 凭据服务暂不可用时保留标记，允许用户清除原有凭据或下次启动重试。
                if let Ok(saved) = result
                    && (op != Operation::Restore || !saved)
                {
                    home.save_setting(DOUYU_RESUME, if saved { "1" } else { "0" }, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Operation::*, State::*, cookie};

    #[test]
    fn protected_profiles_and_pending_operations_never_access_the_vault() {
        for state in [Disabled, Busy] {
            for op in [Save, Clear, Restore] {
                assert!(!state.allows(op));
            }
        }
    }

    #[test]
    fn failed_restore_keeps_clear_and_replace_available() {
        let failed = Err(cookie::Error::Storage);
        let state = Empty.after(Restore, &failed);
        assert!(state.allows(Clear) && state.allows(Save));
        assert_eq!(state.after(Clear, &failed), state);
        assert_eq!(state.after(Clear, &Ok(false)), Empty);
        assert_eq!(state.after(Save, &Ok(true)), Saved);
        assert_eq!(Saved.after(Save, &failed), Saved);
        assert!(!Empty.after(Restore, &Ok(false)).allows(Clear));
    }
}
