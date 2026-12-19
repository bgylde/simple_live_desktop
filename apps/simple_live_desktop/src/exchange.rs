//! 用户选定的本地文件同步，不在导航时启动网络或覆盖本地内容。
use super::*;
use actions::Action;
use gpui::{Div, PathPromptOptions, Stateful, div};
use simple_live_store::{List, Preview};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Operation {
    Export(List),
    Inspect(List),
    Merge(bool),
    Undo,
    Cancel,
}

#[derive(Default)]
pub(super) struct Transfer {
    preview: Option<Preview>,
    undo: bool,
    pub(super) busy: bool,
    note: Option<String>,
    revision: u64,
}

impl Transfer {
    pub(super) fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    pub fn clear(&mut self) {
        self.undo = false;
        self.preview = None;
        self.note = None;
        self.revision = self.revision.wrapping_add(1);
    }
}
enum Response {
    Preview(Preview),
    Done(String),
    Cancelled,
}

impl Home {
    pub(super) fn transfer(&mut self, op: Operation, cx: &mut Context<Self>) {
        if self.exchange.busy {
            return;
        }
        let favorite = self.page == Page::Favorites;
        if favorite {
            // 关注页只可操作自身的文件。离页会清空预览，不能复用同步页的计划。
            if self.editing_list
                || !matches!(
                    op,
                    Operation::Inspect(List::Favorites)
                        | Operation::Export(List::Favorites)
                        | Operation::Merge(_)
                        | Operation::Cancel
                )
                || self.exchange.preview.is_some()
                    != matches!(op, Operation::Merge(_) | Operation::Cancel)
            {
                return;
            }
            self.notice = None;
        } else if self.page != Page::Sync || self.sync_mode() != crate::remote::Mode::File {
            return;
        }
        let keywords = matches!(
            op,
            Operation::Export(List::Keywords) | Operation::Inspect(List::Keywords)
        ) || (matches!(op, Operation::Merge(_))
            && self
                .exchange
                .preview
                .as_ref()
                .is_some_and(|p| p.keyword_lists().is_some()));
        if keywords && !self.host.ready() {
            self.exchange.note = Some("请先关闭播放窗口，让本次修改的屏蔽词保存到本地".into());
            return;
        }
        match op {
            Operation::Cancel => {
                self.exchange.clear();
                return;
            }
            Operation::Undo if !self.exchange.undo => {
                self.exchange.clear();
                self.exchange.undo = true;
                return;
            }
            _ => {}
        }
        let preview = self.exchange.preview.take();
        self.exchange.clear();
        let revision = self.exchange.revision;
        self.exchange.busy = true;
        let db = self.db.clone();
        let export = if let Operation::Export(list) = op {
            let directory = std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .unwrap_or_default();
            Some(cx.prompt_for_new_path(
                &directory,
                Some(match list {
                    List::Favorites => "favorite.json",
                    List::History => "history.json",
                    List::Keywords => "shield-words.json",
                }),
            ))
        } else {
            None
        };
        let input = if matches!(op, Operation::Inspect(_)) {
            Some(cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("选择 JSON 文件".into()),
            }))
        } else {
            None
        };
        cx.spawn(async move |this, cx| {
            let path = if let Some(dialog) = export {
                dialog.await.ok().and_then(Result::ok).flatten()
            } else if let Some(dialog) = input {
                dialog
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .flatten()
                    .and_then(|v| v.into_iter().next())
            } else {
                None
            };
            let response = cx
                .background_executor()
                .spawn(async move {
                    let mut store = db.lock().map_err(|_| "数据库不可用")?;
                    let done = match op {
                        Operation::Inspect(list) => {
                            let Some(path) = path else {
                                return Ok(Response::Cancelled);
                            };
                            let preview = store
                                .preview_list_file(&path, list)
                                .map_err(|_| "无法预览，请检查文件格式和内容")?;
                            Response::Preview(preview)
                        }
                        Operation::Export(list) => {
                            let Some(path) = path else {
                                return Ok(Response::Cancelled);
                            };
                            let n = store
                                .export_list_file(&path, list)
                                .map_err(|_| "导出失败，请选用未占用的新文件名")?;
                            Response::Done(format!("已导出 {n} 条记录"))
                        }
                        Operation::Merge(replace) => {
                            let n = store
                                .apply_exchange(preview.ok_or("请重新预览")?, replace)
                                .map_err(|_| "合并失败，文件或本地内容可能已更改，请重新预览")?;
                            Response::Done(format!("已合并 {n} 条记录"))
                        }
                        Operation::Undo => {
                            let n = store.undo_exchange().map_err(|_| "无法撤销上次导入")?;
                            Response::Done(format!("已恢复 {n} 条记录"))
                        }
                        Operation::Cancel => Response::Cancelled,
                    };
                    Ok::<_, &'static str>(done)
                })
                .await;
            let _ = this.update(cx, |h, cx| {
                h.exchange.busy = false;
                let changed = matches!(op, Operation::Merge(_) | Operation::Undo)
                    && matches!(response, Ok(Response::Done(_)));
                if h.exchange.revision == revision {
                    match response {
                        Ok(Response::Preview(p)) => h.exchange.preview = Some(p),
                        Ok(Response::Done(t)) => h.exchange.note = Some(t),
                        Ok(Response::Cancelled) => {}
                        Err(e) => h.exchange.note = Some(e.into()),
                    }
                    if favorite {
                        h.notice = h.exchange.note.take();
                    }
                }
                // 导出、预览或取消不能让列表回到首批。
                if changed && h.page.library() {
                    h.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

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
        div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .when(plan.can_merge() && (!words || plan.added > 0), |bar| {
                bar.child(button("仅新增", Operation::Merge(false)))
            })
            .when(can_replace(plan), |bar| {
                bar.child(button(
                    if words {
                        "替换本地词表"
                    } else {
                        "新增并替换冲突项"
                    },
                    Operation::Merge(true),
                ))
            })
            .child(button("取消", Operation::Cancel))
    }

    pub(super) fn favorite_files(&self, width: f32, cx: &Context<Self>) -> Div {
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
        bar.child(self.favorite_tools(width, cx))
            .child(
                button("导入列表", Operation::Inspect(List::Favorites)).aria_keyshortcuts(
                    if cfg!(target_os = "macos") {
                        "Meta+I"
                    } else {
                        "Control+I"
                    },
                ),
            )
            .child(
                button("导出列表", Operation::Export(List::Favorites)).aria_keyshortcuts(
                    if cfg!(target_os = "macos") {
                        "Meta+E"
                    } else {
                        "Control+E"
                    },
                ),
            )
            .child(
                self.button("favorite-help", "导入导出说明", Action::FavoriteHelp, cx)
                    .size(px(32.))
                    .px_0()
                    .text_color(self.palette.accent)
                    .tooltip(|_, cx| cx.new(|_| simple_live_fluent::Tip("导入导出说明")).into())
                    .child(simple_live_fluent::glyph("\u{e783}", 16.)),
            )
    }

    pub(super) fn exchange_view(&self, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let button = |name, op| self.transfer_button(name, op, cx);
        let row = |name, icon, list, export, import| {
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .h(px(56.))
                .border_b_1()
                .border_color(p.line)
                .child(simple_live_fluent::glyph(icon, 16.))
                .child(div().flex_1().child(name))
                .child(button(export, Operation::Export(list)))
                .child(button(import, Operation::Inspect(list)))
        };
        let mut body = div()
            .id("sync-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.navigation.sync_scroll)
            .px(px(8.));
        if self.sync_mode() != crate::remote::Mode::File {
            return body
                .flex()
                .flex_col()
                .child(self.sync_tabs(cx).flex_none())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .flex_grow_1()
                        .items_center()
                        .when(self.center_sync(), |el| el.justify_center())
                        .child(self.remote_view(window, cx)),
                );
        }
        body = body.child(self.sync_tabs(cx));
        if let Some(msg) = &self.exchange.note {
            body = body.child(div().my(px(8.)).text_color(p.accent).child(msg.clone()));
        }
        if self.exchange.busy {
            return body.child(div().my(px(10.)).child("正在处理文件…"));
        }
        if let Some(plan) = &self.exchange.preview {
            return body
                .child(preview_details(plan))
                .child(self.merge_buttons(plan, cx));
        }
        if self.exchange.undo {
            return body
                .child(
                    div()
                        .my(px(10.))
                        .child("撤销最近一次已确认的列表或词表合并，保留此后修改的记录。"),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(button("确认撤销", Operation::Undo))
                        .child(button("取消", Operation::Cancel)),
                );
        }
        body.child(row(
            "关注列表",
            "\u{eb51}",
            List::Favorites,
            "导出关注",
            "导入关注",
        ))
        .child(row(
            "历史记录",
            "\u{e121}",
            List::History,
            "导出历史",
            "导入历史",
        ))
        .child(row(
            "屏蔽关键词",
            "\u{ea18}",
            List::Keywords,
            "导出词表",
            "导入词表",
        ))
        .child(
            div()
                .flex()
                .mt(px(14.))
                .child(button("撤销上次合并", Operation::Undo)),
        )
    }
}

pub(super) fn can_replace(plan: &Preview) -> bool {
    plan.conflicts > 0
        && plan
            .keyword_lists()
            .is_none_or(|(_, incoming)| !incoming.is_empty())
}

pub(super) fn preview_details(plan: &Preview) -> Div {
    let root = div().my(px(10.)).flex().flex_col().gap(px(6.));
    if let Some((local, incoming)) = plan.keyword_lists() {
        let summary = if incoming.is_empty() {
            "来源词表为空，保留本地词表"
        } else if !plan.can_merge() {
            "合并后超过 256 个词，无法仅新增。请核对替换后的词表。"
        } else {
            "仅新增会保留本地词，替换则使用下方的整份来源词表。"
        };
        return root
            .child(summary)
            .child(format!(
                "新增 {} 个　替换时移除 {} 个　重复 {} 个",
                plan.added, plan.conflicts, plan.skipped
            ))
            .child(format!("本地（{}） {}", local.len(), local.join("、")))
            .child(format!(
                "来源（{}） {}",
                incoming.len(),
                incoming.join("、")
            ));
    }
    root.child(format!(
        "新增 {} 条　冲突 {} 条　跳过 {} 条",
        plan.added, plan.conflicts, plan.skipped
    ))
}
