//! 文件、剪贴板与 Flutter 备份共用预览和撤销。所有磁盘操作在后台执行。
use super::*;
use actions::Action;
use gpui::{ClipboardItem, Div, PathPromptOptions, Stateful, div};
use simple_live_store::{List, Preview, Store};
use simple_live_sync::backup::{Backup, MAX_ARCHIVE};
use std::io::{Read, Write};

mod config;
#[cfg(test)]
mod tests;
mod view;

pub(super) const RESTORE: [(List, &str); 3] = [
    (List::Favorites, "预览关注与标签"),
    (List::History, "预览历史"),
    (List::Keywords, "预览屏蔽词"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Operation {
    Export(List),
    Inspect(List),
    Copy(List),
    Paste(List),
    ExportConfig,
    ImportConfig,
    ApplyConfig,
    ExportZip,
    ImportZip,
    ImportZipAll(bool),
    Restore(List),
    Merge(bool),
    Overlay,
    Undo,
    Cancel,
}

#[derive(Default)]
pub(super) struct Transfer {
    preview: Option<Preview>,
    config: Option<config::Preview>,
    archive: Option<Arc<Backup>>,
    list: Option<List>,
    undo: bool,
    overlay: bool,
    pub(super) busy: bool,
    note: Option<String>,
    revision: u64,
}

impl Transfer {
    pub(super) fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    pub fn clear(&mut self) {
        *self = Self {
            busy: self.busy,
            revision: self.revision.wrapping_add(1),
            ..Default::default()
        };
    }

    fn cancel(&mut self) {
        if self.overlay {
            self.overlay = false;
            return;
        }
        if self.preview.is_some() && self.archive.is_some() {
            self.list = None;
            self.preview = None;
            return;
        }
        self.clear();
    }
}

pub(super) fn snapshot(s: &Store) -> Result<Backup, &'static str> {
    let err = "无法导出本机列表，请检查数据内容";
    Ok(Backup {
        favorites: Some(s.export_list(List::Favorites).map_err(|_| err)?),
        tags: Some(s.export_tags().map_err(|_| err)?),
        history: Some(s.export_list(List::History).map_err(|_| err)?),
        keywords: Some(s.export_list(List::Keywords).map_err(|_| err)?),
        sync_meta: None,
        has_other_files: false,
    })
}

fn save_zip(path: &std::path::Path, backup: Backup) -> Result<(), &'static str> {
    let bytes = backup.encode()?;
    let err = "保存备份失败，请选用未占用的新文件名";
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().ok_or(err)?).map_err(|_| err)?;
    tmp.write_all(&bytes).map_err(|_| err)?;
    tmp.as_file().sync_all().map_err(|_| err)?;
    tmp.persist_noclobber(path).map_err(|_| err)?;
    Ok(())
}

fn load_zip(path: &std::path::Path) -> Result<Backup, &'static str> {
    let mut bytes = Vec::new();
    let err = "读取备份失败，请选择 Simple Live 的 backup.zip";
    let file = std::fs::File::open(path).map_err(|_| err)?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(err);
    }
    file.take((MAX_ARCHIVE + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| err)?;
    Backup::decode(&bytes)
}

enum Response {
    Preview(List, Box<Preview>),
    Archive(Arc<Backup>),
    Config(config::Preview),
    Applied(Prefs),
    Copy(String),
    Done(String),
    Cancelled,
}

struct Job {
    op: Operation,
    plan: Option<Preview>,
    settings: Option<config::Preview>,
    archive: Option<Arc<Backup>>,
    text: Option<String>,
    history: bool,
}

impl Job {
    fn run(self, db: Database, path: Option<PathBuf>) -> Result<Response, &'static str> {
        use Operation::*;
        let cancelled = Ok(Response::Cancelled);
        let inspect = "无法预览，请检查所选列表的类型、格式和内容";
        let lock = || db.lock().map_err(|_| "数据库不可用");
        let response = match self.op {
            ExportZip => {
                let Some(path) = path else { return cancelled };
                let backup = snapshot(&*lock()?)?;
                save_zip(&path, backup)?;
                Response::Done("已备份关注、标签、历史和屏蔽词".into())
            }
            ImportZip => {
                let Some(path) = path else { return cancelled };
                Response::Archive(Arc::new(load_zip(&path)?))
            }
            ImportZipAll(overlay) => {
                let archive = self.archive.ok_or(inspect)?;
                let zip_bytes = archive.encode()?;
                let mut s = lock()?;
                let report = simple_live_sync::engine::local::import_zip_bundle(
                    &mut s, &zip_bytes, overlay,
                )?;
                Response::Done(report.summary_text())
            }
            Restore(list) => {
                let archive = self.archive.ok_or(inspect)?;
                let data = archive.list(list).ok_or(inspect)?;
                let s = lock()?;
                let plan = if let (List::Favorites, Some(tags)) = (list, archive.tags.as_deref()) {
                    s.preview_favorites_with_tags(data, tags)
                } else {
                    s.preview_list(data, list)
                };
                Response::Preview(list, Box::new(plan.map_err(|_| inspect)?))
            }
            ExportConfig => {
                let Some(path) = path else { return cancelled };
                config::export(&*lock()?, &path)
                    .map_err(|_| "导出失败，请选用未占用的新文件名并检查本地设置")?;
                Response::Done("已导出可迁移的设置与屏蔽词，不含账号和密码".into())
            }
            ImportConfig => {
                let Some(path) = path else { return cancelled };
                Response::Config(
                    config::preview(&*lock()?, &path)
                        .map_err(|_| "不支持的配置格式、字段或词表，请检查 Simple Live 配置文件")?,
                )
            }
            ApplyConfig => {
                let s = lock()?;
                config::apply(&s, self.settings.ok_or("请重新预览")?)
                    .map_err(|_| "配置文件或本机设置已改变，请重新预览")?;
                Response::Applied(Prefs::load(&s, 0).map_err(|_| "设置已导入，重启后生效")?)
            }
            Inspect(list) => {
                let Some(path) = path else { return cancelled };
                Response::Preview(
                    list,
                    Box::new(
                        lock()?
                            .preview_list_file(&path, list)
                            .map_err(|_| inspect)?,
                    ),
                )
            }
            Export(list) => {
                let Some(path) = path else { return cancelled };
                let n = lock()?
                    .export_list_file(&path, list)
                    .map_err(|_| "导出失败，请选用未占用的新文件名")?;
                Response::Done(format!("已导出 {n} 条记录"))
            }
            Copy(list) => {
                let data = lock()?.export_list(list).map_err(|_| "导出列表失败")?;
                if data == b"[]" {
                    return Err("列表为空，剪贴板内容未更改");
                }
                Response::Copy(String::from_utf8(data).map_err(|_| "无法导出文本")?)
            }
            Paste(list) => {
                let text = self.text.ok_or("剪贴板中没有文本")?;
                if text.len() > 8 * 1024 * 1024 {
                    return Err("文本超过 8 MiB");
                }
                Response::Preview(
                    list,
                    Box::new(
                        lock()?
                            .preview_list(text.trim().as_bytes(), list)
                            .map_err(|_| inspect)?,
                    ),
                )
            }
            Merge(_) | Overlay => {
                let preview = self.plan.ok_or("请重新预览")?;
                let mut store = lock()?;
                let n = match self.op {
                    Overlay => store.apply_sync(preview, true),
                    Merge(true) if self.history => store.apply_sync(preview, false),
                    _ => store.apply_exchange(preview, self.op == Merge(true)),
                }
                .map_err(|_| "文件或本机数据可能已改变，请重新预览")?;
                Response::Done(format!("已更新 {n} 条记录"))
            }
            Undo => {
                let n = lock()?.undo_exchange().map_err(|_| "无法撤销上次导入")?;
                Response::Done(format!("已恢复 {n} 条记录"))
            }
            Cancel => Response::Cancelled,
        };
        Ok(response)
    }
}

impl Home {
    pub(super) fn sync_ready(&self) -> bool {
        self.host.ready() && !self.resolving.busy() && self.player.is_none()
    }

    pub(super) fn transfer(&mut self, op: Operation, cx: &mut Context<Self>) {
        use Operation::*;
        if self.exchange.busy || self.importing {
            return;
        }
        let favorite = self.page == Page::Favorites;
        if favorite {
            if self.editing_list
                || !matches!(
                    op,
                    Inspect(List::Favorites)
                        | Export(List::Favorites)
                        | Copy(List::Favorites)
                        | Paste(List::Favorites)
                        | Merge(_)
                        | Overlay
                        | Cancel
                )
                || self.exchange.preview.is_some() != matches!(op, Merge(_) | Overlay | Cancel)
            {
                return;
            }
            self.notice = None;
        } else if self.page != Page::Sync || self.sync_mode() != crate::remote::Mode::File {
            return;
        }
        if op == Cancel {
            self.exchange.cancel();
            return;
        }
        if op == Undo && !self.exchange.undo {
            self.exchange.clear();
            self.exchange.undo = true;
            return;
        }
        if op == Overlay && !self.exchange.overlay {
            if self
                .exchange
                .preview
                .as_ref()
                .and_then(Preview::overlay_removals)
                .is_some()
            {
                self.exchange.overlay = true;
            }
            return;
        }
        let config = matches!(op, ExportConfig | ImportConfig | ApplyConfig);
        let words = config
            || matches!(
                op,
                ExportZip
                    | Undo
                    | Export(List::Keywords)
                    | Inspect(List::Keywords)
                    | Copy(List::Keywords)
                    | Paste(List::Keywords)
                    | Restore(List::Keywords)
            )
            || self.exchange.list == Some(List::Keywords);
        if words && !self.sync_ready() {
            self.exchange.note = Some("请先关闭播放窗口，让本次修改的设置保存到本地".into());
            return;
        }
        let pending = if config {
            let Ok(rx) = self.form.writer.before_import(&self.db) else {
                self.exchange.note = Some("设置正在保存，请稍后重试".into());
                return;
            };
            Some(rx)
        } else {
            None
        };
        let job = Job {
            op,
            plan: self.exchange.preview.take(),
            settings: self.exchange.config.take(),
            text: if matches!(op, Paste(_)) {
                cx.read_from_clipboard().and_then(|c| c.text())
            } else {
                None
            },
            archive: self.exchange.archive.clone(),
            history: self.exchange.list == Some(List::History),
        };
        self.exchange.clear();
        self.exchange.archive = job.archive.clone();
        self.exchange.busy = true;
        let revision = self.exchange.revision;
        self.importing = op == ApplyConfig;
        let db = self.db.clone();
        let output = match op {
            Export(List::Favorites) => Some("SimpleLive_follows.json"),
            Export(List::History) => Some("SimpleLive_histories.json"),
            Export(List::Keywords) => Some("SimpleLive_blocked_word.json"),
            ExportZip => Some("backup.zip"),
            ExportConfig => Some("simple_live_config.json"),
            _ => None,
        }
        .map(|name| cx.prompt_for_new_path(&std::env::home_dir().unwrap_or_default(), Some(name)));
        let input = matches!(op, Inspect(_) | ImportConfig | ImportZip).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(
                    if op == ImportZip {
                        "选择 Simple Live 备份 ZIP"
                    } else {
                        "选择 JSON 文件"
                    }
                    .into(),
                ),
            })
        });
        cx.spawn(async move |this, cx| {
            let response = async {
                if let Some(receiver) = pending
                    && !matches!(receiver.await, Ok(Ok(_)))
                {
                    return Err("读取本地设置失败");
                }
                let path = if let Some(dialog) = output {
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
                cx.background_executor()
                    .spawn(async move { job.run(db, path) })
                    .await
            }
            .await;
            let _ = this.update(cx, |h, cx| {
                h.exchange.busy = false;
                if op == ApplyConfig {
                    h.importing = false;
                }
                let changed = matches!(op, Merge(_) | Overlay | ImportZipAll(_) | Undo)
                    && matches!(response, Ok(Response::Done(_)));
                if let Ok(Response::Applied(mut prefs)) = response {
                    prefs.site = h.prefs.site;
                    h.prefs = prefs;
                    h.expanded = false;
                    h.read_settings(cx);
                    h.exchange.note = Some("设置已导入".into());
                } else if h.exchange.revision == revision {
                    match response {
                        Ok(Response::Preview(list, p)) => {
                            h.exchange.preview = Some(*p);
                            h.exchange.list = Some(list);
                        }
                        Ok(Response::Config(p)) => h.exchange.config = Some(p),
                        Ok(Response::Archive(a)) => h.exchange.archive = Some(a),
                        Ok(Response::Done(note)) => h.exchange.note = Some(note),
                        Ok(Response::Copy(text)) => {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            h.exchange.note = Some("列表已复制为 JSON 文本".into());
                        }
                        Ok(Response::Applied(_) | Response::Cancelled) => (),
                        Err(msg) => h.exchange.note = Some(msg.into()),
                    }
                    if favorite {
                        h.notice = h.exchange.note.take();
                    }
                }
                if changed && h.page.library() {
                    h.refresh(cx);
                }
                if changed && matches!(op, Merge(_) | Overlay | ImportZipAll(_)) {
                    h.schedule_auto_sync(cx);
                }
                cx.notify();
            });
        })
        .detach();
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
    root.when_some(plan.tag_count(), |el, n| {
        el.child(format!("包含 {n} 个自定义标签"))
    })
    .child(format!(
        "新增 {} 条　冲突 {} 条　跳过 {} 条",
        plan.added, plan.conflicts, plan.skipped
    ))
}
