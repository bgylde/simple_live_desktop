use super::*;
use simple_live_fluent::glyph;

fn heading(name: &'static str) -> Div {
    div()
        .h(px(36.))
        .pl(px(4.))
        .text_size(px(if cfg!(not(windows)) { 15. } else { 18. }))
        .when(cfg!(not(windows)), |el| {
            el.font_weight(gpui::FontWeight::SEMIBOLD)
        })
        .line_height(px(24.))
        .child(name)
}

impl Home {
    pub(crate) fn settings(&self, width: f32, w: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let mut body = div()
            .id("settings")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.form.scroll)
            .px(px(((width - 800.) / 2.).max(0.)))
            .pt(px(12.))
            .pb(px(12.));
        for row in self.settings_rows() {
            if row == Row::Account {
                let focused = self.form.active == Some(row);
                if self.account.demo {
                    self.trace_account_card(focused);
                }
                body = body.child(
                    div()
                        .child(heading(row.caption().0))
                        .child(self.account_view(focused, cx)),
                );
                continue;
            }
            let group = match row {
                Row::Combo(Field::Theme) => Some("常规"),
                Row::NewWindow => Some("播放"),
                Row::DouyuCookie => Some("斗鱼"),
                Row::Danmaku => Some("互动"),
                Row::About => Some("关于"),
                _ => None,
            };
            let (name, help) = row.caption();
            let help: gpui::SharedString = match row {
                #[cfg(windows)]
                Row::Combo(Field::Material) => self
                    .material_state
                    .and_then(|(_, s)| s.fallback)
                    .unwrap_or_default()
                    .into(),
                Row::CheckUpdates if self.offline => "离线模式下无法检查更新".into(),
                Row::CheckUpdates => self.updates.status().unwrap_or(help).to_owned().into(),
                Row::DouyuCookie => self.form.douyu.help().into(),
                _ => help.into(),
            };
            let p = self.palette;
            let text = div()
                .min_w_0()
                .flex_1()
                .child(div().truncate().child(name))
                .when(!help.is_empty(), |el| {
                    el.child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(p.dim)
                            .truncate()
                            .child(help.clone()),
                    )
                });
            let compact = width < 365.;
            let mut content = div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .h(px(if cfg!(not(windows)) {
                    if help.is_empty() { 46. } else { 58. }
                } else {
                    62.
                }))
                .child(text);
            let enabled = match row {
                Row::MouseBack => Some(self.prefs.mouse_back),
                #[cfg(windows)]
                Row::Gamepad => Some(self.prefs.gamepad),
                Row::NewWindow => Some(self.prefs.new_window),
                Row::Muted => Some(self.prefs.muted),
                Row::Danmaku => Some(self.form.player.danmaku),
                Row::SuperChat => Some(self.form.player.keep_super_chat),
                Row::AutoUpdateCheck => Some(self.prefs.auto_update_check),
                _ => None,
            };
            if let Some(enabled) = enabled {
                content = content.child(
                    self.button(name, name, row.action(), cx)
                        .role(Role::Switch)
                        .aria_toggled(enabled.into())
                        .px(px(2.))
                        .child(toggle(enabled, p.accent, p.dim)),
                );
            } else {
                content = match row {
                    Row::Combo(field) => content.child(self.options(name, field, cx)),
                    Row::FontSize | Row::Limit => content.child(self.number_box(row, w, cx)),
                    Row::Keywords => content.h(px(42.)),
                    Row::DouyuCookie => content
                        .when(width < 480., |el| {
                            el.flex_col().items_start().py(px(8.)).h(px(96.))
                        })
                        .child(self.douyu_cookie_controls(cx)),
                    Row::About => content
                        .child(
                            self.button("show-log", "运行日志", row.action(), cx)
                                .bg(p.hover)
                                .child("运行日志"),
                        )
                        .when(!self.offline && !compact, |el| {
                            el.child(
                                self.button(
                                    "project",
                                    "项目主页",
                                    Action::Setting(Command::Project),
                                    cx,
                                )
                                .bg(p.hover)
                                .child("项目主页"),
                            )
                        }),
                    Row::CheckUpdates => {
                        let checking = self.updates.checking();
                        let label = if checking {
                            "检查中…"
                        } else {
                            "检查更新"
                        };
                        content
                            .when(
                                !self.offline && self.updates.manual_page().is_some(),
                                |el| {
                                    el.child(
                                        self.button(
                                            "release-page",
                                            "发布页",
                                            Action::Setting(Command::Releases),
                                            cx,
                                        )
                                        .bg(p.hover)
                                        .child("发布页"),
                                    )
                                },
                            )
                            .child(
                                self.button("check-updates", label, row.action(), cx)
                                    .aria_description(help)
                                    .bg(p.hover)
                                    .when(checking || self.offline, |el| el.opacity(0.55))
                                    .child(label),
                            )
                    }
                    Row::Import => content.child(
                        self.button("import", "选择快照", row.action(), cx)
                            .bg(p.hover)
                            .child(if self.importing {
                                "正在导入…"
                            } else {
                                "选择快照"
                            }),
                    ),
                    Row::Report => content.child(
                        self.button("report", "查看明细", row.action(), cx)
                            .bg(p.hover)
                            .child("查看明细"),
                    ),
                    _ => unreachable!(),
                };
            }
            let last = matches!(
                row,
                Row::MouseBack
                    | Row::Muted
                    | Row::DouyuCookie
                    | Row::Keywords
                    | Row::AutoUpdateCheck
            );
            let mut card = div()
                .px(px(10.))
                .rounded(px(if cfg!(not(windows)) { 10. } else { 4. }))
                .border_1()
                .when(cfg!(not(windows)), |el| {
                    el.when(group.is_none(), |el| {
                        el.rounded_t_none()
                            .when(self.form.active != Some(row), |el| el.border_t_0())
                    })
                    .when(!last, |el| el.rounded_b_none())
                })
                .bg(p.surface)
                .border_color(if self.form.active == Some(row) {
                    p.accent
                } else {
                    p.line
                })
                .child(content);
            if row == Row::Keywords {
                card = card.child(self.keyword_box(width.min(800.), w, cx));
            }
            if row == Row::About {
                card = card.child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(p.dim)
                        .pb(px(8.))
                        .child("播放器使用 FFmpeg 动态库（LGPL 2.1 或更高版本）。对应源码见项目发布页。"),
                );
                if self.form.show_log {
                    card = card.child(self.session_log());
                }
            }
            body = body.child(
                div()
                    .pb(px(if cfg!(windows) || last { 8. } else { 0. }))
                    .when_some(group, |el, label| el.child(heading(label)))
                    .child(card),
            );
        }
        body
    }

    fn number_box(&self, row: Row, w: &Window, cx: &Context<Self>) -> Div {
        use simple_live_fluent::number_box;
        let p = self.palette;
        let label = row.caption().0;
        let active = self.form.editor.as_ref().is_some_and(|(r, _)| *r == row);
        let field = if active {
            self.search_field(w, cx)
                .role(gpui::Role::SpinButton)
                .aria_label(label)
                .aria_value(self.input.value())
                .border_0()
                .px(px(6.))
                .size_full()
        } else {
            number_box::face(label, row.number(&self.form.player).unwrap(), p.into()).on_click(
                cx.listener(move |h, _, w, cx| {
                    cx.stop_propagation();
                    h.handle(row.action(), w, cx);
                }),
            )
        };
        number_box::compact(label, p.into(), active, field, |button, step| {
            button.on_click(cx.listener(move |h, _, w, cx| {
                cx.stop_propagation();
                h.handle(Action::Setting(Command::Step(row, i32::from(step))), w, cx);
            }))
        })
        .w(px(132.))
    }

    fn keyword_box(&self, width: f32, w: &Window, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let mut editor = div().flex().items_center().gap(px(6.)).pb(px(10.));
        if self
            .form
            .editor
            .as_ref()
            .is_some_and(|(r, _)| *r == Row::Keywords)
        {
            editor = editor
                .child(self.search_field(w, cx).flex_1().min_w_0().h(px(32.)))
                .child(
                    self.button("commit-word", "添加", Action::Setting(Command::Commit), cx)
                        .text_color(p.accent)
                        .child(glyph("\u{e710}", 14.)),
                );
        } else {
            editor = editor.child(
                self.button("word", "输入关键字", Row::Keywords.action(), cx)
                    .w_full()
                    .border_1()
                    .border_color(p.line)
                    .bg(p.hover)
                    .text_color(p.dim)
                    .justify_start()
                    .child(div().flex_1().min_w_0().truncate().child("输入关键字"))
                    .child(glyph("\u{e710}", 14.)),
            );
        }
        let mut list = div()
            .id("blocked-words")
            .track_scroll(&self.form.keyword_scroll)
            .w_full()
            .h(px(240.))
            .bg(p.surface)
            .rounded(px(4.))
            .border_1()
            .border_color(p.line)
            .overflow_y_scroll();
        for (i, value) in self.form.player.keywords.iter().enumerate() {
            let selected = self.form.keyword_focus.selected(value);
            let word = value.clone();
            let remove =
                simple_live_fluent::button(("delete-word", i), "删除", p.hover, p.selected)
                    .size(px(40.))
                    .px_0()
                    .aria_keyshortcuts("Delete")
                    .when(selected, |el| {
                        el.border_2()
                            .border_color(p.accent)
                            .aria_active_descendant()
                    })
                    .child(glyph("\u{e74d}", 16.))
                    .on_click(cx.listener(move |h, event: &ClickEvent, w, cx| {
                        cx.stop_propagation();
                        if event.click_count() == 1 {
                            h.handle(Action::Setting(Command::Remove(word.clone())), w, cx);
                        }
                    }));
            list = list.child(
                div()
                    .h(px(40.))
                    .when(selected, |el| el.bg(p.selected))
                    .pl(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().truncate().child(value.clone()))
                    .child(remove),
            );
        }
        div()
            .w(px((width - 22.).clamp(0., 280.)))
            .max_w_full()
            .pb(px(10.))
            .child(editor)
            .child(list)
    }

    fn session_log(&self) -> Stateful<Div> {
        let mut log = div()
            .id("session-log")
            .text_size(px(12.))
            .max_h(px(168.))
            .overflow_y_scroll()
            .pb(px(8.));
        #[cfg(windows)]
        if let Some((_, state)) = self.material_state {
            log = log.child(div().child(format!("{} DPI   {}", state.dpi, state.material.label())));
        }
        for (time, event) in self.form.events.iter().rev() {
            log = log.child(div().child(format!("{:02}:{:02}  {event}", time / 60, time % 60)));
        }
        log
    }
}
