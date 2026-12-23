use super::*;

impl Home {
    fn transfer_button(
        &self,
        name: &'static str,
        op: Operation,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let action = Action::Transfer(op);
        let selected = self.navigation.matches(&action);
        self.button(name, name, action, cx)
            .bg(self.palette.surface)
            .border_1()
            .border_color(if selected {
                self.palette.accent
            } else {
                self.palette.line
            })
            .child(name)
    }

    fn merge_buttons(&self, plan: &Preview, cx: &Context<Self>) -> Div {
        let button = |name, op| self.transfer_button(name, op, cx);
        let words = plan.keyword_lists().is_some();
        if self.exchange.overlay {
            return div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .items_center()
                .child(format!(
                    "覆盖本机列表将移除 {} 条记录。",
                    plan.overlay_removals().unwrap_or(0)
                ))
                .child(button("确认覆盖", Operation::Overlay))
                .child(button("取消", Operation::Cancel));
        }
        div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .when(plan.can_merge() && plan.added > 0, |bar| {
                bar.child(button("仅新增", Operation::Merge(false)))
            })
            .when(can_replace(plan) || plan.tag_count().is_some(), |bar| {
                bar.child(button(
                    if words {
                        "替换本地词表"
                    } else if self.exchange.list == Some(List::History) {
                        "合并并保留较新历史"
                    } else {
                        "新增并替换冲突项"
                    },
                    Operation::Merge(true),
                ))
            })
            .when(!words && plan.overlay_removals().is_some(), |el| {
                el.child(button("覆盖本地列表", Operation::Overlay))
            })
            .child(button("取消", Operation::Cancel))
    }

    pub(crate) fn favorite_files(&self, width: f32, cx: &Context<Self>) -> Div {
        let bar = div()
            .flex()
            .w_full()
            .flex_none()
            .flex_wrap()
            .gap(px(8.))
            .items_center()
            .mb(px(8.));
        if self.exchange.busy {
            return bar.child("正在处理文件…");
        }
        if let Some(plan) = &self.exchange.preview {
            return bar
                .child(preview_details(plan))
                .child(self.merge_buttons(plan, cx));
        }
        let button = |name, op| self.transfer_button(name, op, cx);
        bar.child(
            self.favorite_tools(width - 160., cx)
                .when(width < 620., |el| el.flex_none().w_full()),
        )
        .child(
            button("导入文件", Operation::Inspect(List::Favorites)).aria_keyshortcuts(
                if cfg!(target_os = "macos") {
                    "Meta+I"
                } else {
                    "Control+I"
                },
            ),
        )
        .child(
            button("导出文件", Operation::Export(List::Favorites)).aria_keyshortcuts(
                if cfg!(target_os = "macos") {
                    "Meta+E"
                } else {
                    "Control+E"
                },
            ),
        )
        .child(button("粘贴导入", Operation::Paste(List::Favorites)))
        .child(button("复制文本", Operation::Copy(List::Favorites)))
        .child(
            self.button("favorite-help", "导入导出说明", Action::FavoriteHelp, cx)
                .size(px(32.))
                .px_0()
                .text_color(self.palette.accent)
                .tooltip(|_, cx| cx.new(|_| simple_live_fluent::Tip("导入导出说明")).into())
                .child(simple_live_fluent::glyph("\u{e783}", 16.)),
        )
    }

    pub(crate) fn exchange_view(&self, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        use Operation::*;
        let p = self.palette;
        let button = |name, op| self.transfer_button(name, op, cx);
        let group = || div().flex().items_center().flex_wrap().gap(px(8.));
        let card = || {
            div()
                .w_full()
                .bg(p.surface)
                .rounded(px(6.))
                .border_1()
                .border_color(p.line)
                .flex()
                .flex_col()
                .p(px(14.))
                .gap(px(10.))
                .mb(px(12.))
        };
        let hint = |text: &'static str| div().text_size(px(13.)).text_color(p.dim).child(text);
        let mut body = div()
            .id("sync-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.navigation.sync_scroll)
            .px(px(8.))
            .child(self.sync_tabs(cx));
        if self.sync_mode() != crate::remote::Mode::File {
            return body.child(self.remote_view(window, cx));
        }
        if let Some(note) = &self.exchange.note {
            body = body.child(div().mb(px(12.)).text_color(p.accent).child(note.clone()));
        }
        if self.exchange.busy {
            return body.child("正在处理…");
        }
        if let Some(plan) = &self.exchange.preview {
            let title = match self.exchange.list {
                Some(List::Favorites) => "预览关注与标签",
                Some(List::History) => "预览观看历史",
                _ => "预览屏蔽词",
            };
            return body.child(
                card()
                    .child(title)
                    .child(preview_details(plan))
                    .child(self.merge_buttons(plan, cx)),
            );
        }
        if let Some(plan) = &self.exchange.config {
            return body.child(
                card()
                    .child("导入设置")
                    .child(plan.summary())
                    .child(hint("配置导入不支持撤销，建议先导出本机配置。"))
                    .child(
                        group()
                            .child(button("确认导入配置", ApplyConfig))
                            .child(button("取消", Cancel)),
                    ),
            );
        }
        if let Some(archive) = &self.exchange.archive {
            let mut actions = group();
            actions = actions.child(
                button("一键合并全部", ImportZipAll(false))
                    .bg(p.accent)
                    .text_color(gpui::rgb(0xffffff))
                    .border_color(p.accent),
            );
            for (list, text) in RESTORE {
                if archive.list(list).is_some() {
                    actions = actions.child(button(text, Restore(list)));
                }
            }
            return body.child(
                card()
                    .child("打开的 ZIP 备份")
                    .child(hint(
                        "推荐一键合并全部（单次事务，可一次撤销）；如需精细筛选可逐类预览。",
                    ))
                    .child(actions.child(button("关闭备份", Cancel))),
            );
        }
        if self.exchange.undo {
            return body.child(
                card()
                    .child("撤销上一次列表合并或覆盖？会保留之后修改的记录。")
                    .child(
                        group()
                            .child(button("确认撤销", Undo))
                            .child(button("取消", Cancel)),
                    ),
            );
        }
        let row = |name, icon, list, export, import, copy, paste| {
            group()
                .py(px(6.))
                .child(simple_live_fluent::glyph(icon, 16.))
                .child(div().flex_1().min_w(px(102.)).child(name))
                .child(
                    group()
                        .max_w_full()
                        .flex_none()
                        .child(button(export, Export(list)))
                        .child(button(import, Inspect(list)))
                        .child(button(copy, Copy(list)))
                        .child(button(paste, Paste(list))),
                )
        };
        body.child(
            card()
                .child(
                    group()
                        .child(div().flex_1().min_w(px(150.)).child("备份与恢复"))
                        .child(button("导出 ZIP", ExportZip))
                        .child(button("打开备份", ImportZip)),
                )
                .child(hint(
                    "打包关注、标签、历史和屏蔽词。支持打开 Simple Live 的 backup.zip。",
                )),
        )
        .child(
            card()
                .child("列表与剪贴板")
                .child(hint(
                    "支持 JSON 文件或文本。导入前可预览新增、冲突和跳过的记录。",
                ))
                .child(row(
                    "关注与标签",
                    "\u{eb51}",
                    List::Favorites,
                    "导出关注",
                    "导入关注",
                    "复制关注",
                    "粘贴关注",
                ))
                .child(row(
                    "观看历史",
                    "\u{e121}",
                    List::History,
                    "导出历史",
                    "导入历史",
                    "复制历史",
                    "粘贴历史",
                ))
                .child(row(
                    "屏蔽关键词",
                    "\u{ea18}",
                    List::Keywords,
                    "导出词表",
                    "导入词表",
                    "复制词表",
                    "粘贴词表",
                )),
        )
        .child(
            card()
                .child(
                    group()
                        .child(div().flex_1().min_w(px(120.)).child("应用配置"))
                        .child(button("导出配置", ExportConfig))
                        .child(button("导入配置", ImportConfig)),
                )
                .child(hint(
                    "迁移兼容的界面、播放设置和屏蔽词，不含账号、密码或连接地址。",
                )),
        )
        .child(
            group()
                .pb(px(20.))
                .child(button("撤销上次合并或覆盖", Undo)),
        )
    }
}
