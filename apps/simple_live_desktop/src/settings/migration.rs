//! 沿用“导入 UWP 数据”入口。设置与数据库均先预览，取消不产生写入。
use super::*;
use gpui::{PathPromptOptions, PromptButton, PromptLevel};
use simple_live_store::{UwpSettings, UwpSettingsPreview, UwpSnapshotPreview};

enum Preview {
    Database(UwpSnapshotPreview),
    Settings(UwpSettingsPreview),
}

fn inspect(db: Database, path: PathBuf) -> anyhow::Result<Preview> {
    if path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("dat"))
    {
        let snapshot = UwpSettings::read(path)?;
        let db = db.lock().map_err(|_| anyhow::anyhow!("数据库不可用"))?;
        return db.preview_uwp_settings(snapshot).map(Preview::Settings);
    }
    let db = db.lock().map_err(|_| anyhow::anyhow!("数据库不可用"))?;
    db.preview_uwp_snapshot(path).map(Preview::Database)
}

impl Home {
    pub(crate) fn import_snapshot(&mut self, cx: &mut Context<Self>) {
        let Ok(pending) = self.form.writer.before_import(&self.db) else {
            self.notice = Some("设置队列繁忙，请重试".into());
            return;
        };
        self.importing = true;
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择 UWP 数据库或 settings.dat 快照".into()),
        });
        let db = self.db.clone();
        let window = self.window;
        cx.spawn(async move |this, cx| {
            let mut restored = None;
            let outcome = async {
                let Some(mut files) = dialog
                    .await
                    .map_err(|_| "无法打开文件选择器")?
                    .map_err(|_| "无法打开文件选择器")?
                else {
                    return Ok(None);
                };
                let Some(path) = files.pop() else {
                    return Ok(None);
                };
                if !matches!(pending.await, Ok(Ok(_))) {
                    return Err("读取设置失败");
                }
                let source = db.clone();
                let dat = path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("dat"));
                let result = cx
                    .background_executor()
                    .spawn(async move { inspect(source, path) })
                    .await
                    .map_err(|_| {
                        if dat {
                            "请检查设置快照及词表上限，未写入更改"
                        } else {
                            "请使用已关闭且完整的 UWP 单文件数据库快照"
                        }
                    })?;
                let ready = |h: &Home| h.host.ready() && !h.resolving.busy() && h.player.is_none();
                let (title, info) = match &result {
                    Preview::Database(p) if p.already_imported => return Ok(Some("已导入过该快照".to_string())),
                    Preview::Database(p) => ("导入关注和历史？", format!(
                        "新增关注 {} 条，新增或更新历史 {} 条。跳过 {} 条，异常 {} 条。保留本机观看记录。",
                        p.favorites, p.history, p.skipped, p.issues
                    )),
                    Preview::Settings(p) => {
                        if p.unchanged() {
                            return Ok(Some("设置已是最新".to_string()));
                        }
                        if !this.read_with(cx, |h, _| ready(h)).unwrap_or(false) {
                            return Err("请关闭播放窗口，待设置保存后重试");
                        }
                        ("导入 UWP 设置？", format!(
                            "将应用 {} 项设置，新增 {} 个屏蔽词。保留当前词表，不导入账号。",
                            p.fields(), p.added_words()
                        ))
                    }
                };
                let answer = window
                    .update(cx, |_, w, cx| {
                        w.prompt(
                            PromptLevel::Warning,
                            title,
                            Some(&info),
                            &[PromptButton::cancel("取消"), PromptButton::new("导入")],
                            cx,
                        )
                    })
                    .map_err(|_| "无法打开确认窗口")?;
                if !matches!(answer.await, Ok(1)) {
                    return Ok(None);
                }
                let plan = match result {
                    Preview::Database(plan) => {
                        let report = cx.background_executor().spawn(async move {
                            db.lock().map_err(|_| "数据库不可用")?
                                .apply_uwp_snapshot(plan)
                                .map_err(|_| "快照或本地数据已变化，或导入失败，请重新预览")
                        }).await?;
                        return Ok(Some(format!(
                            "导入完成 · 关注 {}  历史 {}  跳过 {}  异常 {}",
                            report.favorites, report.history, report.skipped, report.issues
                        )));
                    }
                    Preview::Settings(p) => p,
                };
                let site = this
                    .read_with(cx, |h, _| ready(h).then_some(h.prefs.site))
                    .ok()
                    .flatten()
                    .ok_or("播放窗口已变化，请重新预览")?;
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        let store = db.lock().map_err(|_| "数据库不可用")?;
                        store
                            .apply_uwp_settings(plan)
                            .map_err(|_| "设置已变化或写入失败，请重新预览")?;
                        let prefs = Prefs::load(&store, site).map_err(|_| "已导入，重启后生效")?;
                        let player = store.player_defaults().map_err(|_| "已导入，重启后生效")?;
                        Ok::<_, &str>((prefs, player))
                    })
                    .await?;
                restored = Some(result);
                Ok(Some("设置已导入".to_string()))
            }
            .await;
            let _ = this.update(cx, |h, cx| {
                h.importing = false;
                if let Some((mut prefs, player)) = restored {
                    prefs.site = h.prefs.site;
                    h.prefs = prefs;
                    h.expanded = false;
                    h.form.revision += 1;
                    h.form.keyword_focus.reconcile(&player.keywords);
                    h.form.player = player;
                }
                h.notice = outcome.unwrap_or_else(|msg| Some(msg.to_string()));
                if matches!(h.page, Page::History | Page::Favorites) {
                    h.load(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
