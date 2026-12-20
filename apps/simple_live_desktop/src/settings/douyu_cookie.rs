use super::*;

impl Home {
    pub(super) fn douyu_cookie_help(&self) -> gpui::SharedString {
        if self.form.douyu_cookie_saving {
            "正在访问系统凭据服务…".into()
        } else if self
            .form
            .editor
            .as_ref()
            .is_some_and(|(row, _)| *row == Row::DouyuCookie)
        {
            "粘贴斗鱼网页 Cookie，按 Enter 保存".into()
        } else if simple_live_sites::douyu_cookie::configured() {
            "已保存，用于斗鱼清晰度与取流请求".into()
        } else {
            "从已登录的斗鱼网页复制 Cookie，可解锁登录画质".into()
        }
    }

    pub(super) fn douyu_cookie_controls(
        &self,
        compact: bool,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.palette;
        let editing = self
            .form
            .editor
            .as_ref()
            .is_some_and(|(row, _)| *row == Row::DouyuCookie);
        if editing {
            return div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    self.search_field(w, cx)
                        .aria_label("斗鱼 Cookie")
                        .w(px(if compact { 130. } else { 260. }))
                        .min_w_0()
                        .h(px(32.)),
                )
                .child(
                    self.button(
                        "save-douyu-cookie",
                        "保存",
                        Action::Setting(Command::Commit),
                        cx,
                    )
                    .bg(p.hover)
                    .child("保存"),
                );
        }
        if self.form.douyu_cookie_saving {
            return div().text_size(px(12.)).text_color(p.dim).child("保存中…");
        }
        if simple_live_sites::douyu_cookie::configured() {
            return div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    self.button(
                        "replace-douyu-cookie",
                        "更换",
                        Row::DouyuCookie.action(),
                        cx,
                    )
                    .bg(p.hover)
                    .child("更换"),
                )
                .child(
                    self.button(
                        "clear-douyu-cookie",
                        "清除",
                        Action::Setting(Command::ForgetDouyuCookie),
                        cx,
                    )
                    .bg(p.hover)
                    .child("清除"),
                );
        }
        div().child(
            self.button("set-douyu-cookie", "填写", Row::DouyuCookie.action(), cx)
                .bg(p.hover)
                .child("填写"),
        )
    }

    pub(super) fn save_douyu_cookie(&mut self, value: String, cx: &mut Context<Self>) {
        if self.form.douyu_cookie_saving {
            return;
        }
        self.form.douyu_cookie_saving = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { simple_live_sites::douyu_cookie::save(&value) })
                .await;
            let _ = this.update(cx, |home, cx| {
                home.form.douyu_cookie_saving = false;
                home.notice = Some(match result {
                    Ok(()) => "斗鱼 Cookie 已保存".into(),
                    Err(error) => error.to_string(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn forget_douyu_cookie(&mut self, cx: &mut Context<Self>) {
        if self.form.douyu_cookie_saving {
            return;
        }
        self.form.douyu_cookie_saving = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { simple_live_sites::douyu_cookie::clear() })
                .await;
            let _ = this.update(cx, |home, cx| {
                home.form.douyu_cookie_saving = false;
                home.notice = Some(match result {
                    Ok(()) => "斗鱼 Cookie 已清除".into(),
                    Err(_) => "无法清除斗鱼 Cookie，请稍后重试".into(),
                });
                cx.notify();
            });
        })
        .detach();
    }
}
