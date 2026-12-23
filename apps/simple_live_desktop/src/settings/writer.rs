//! 设置与站点选择串行写入。没有用户操作时不启动线程，退出 GPUI 后排空。
use super::*;
use std::{cell::RefCell, rc::Rc, sync::mpsc, thread};
use tokio::sync::oneshot;

enum Job {
    Read,
    Change(PlayerDefaults, PlayerDefaults),
    Setting(&'static str, &'static str),
}

type Response = anyhow::Result<Option<PlayerDefaults>>;
type Work = (Job, oneshot::Sender<Response>);

impl Job {
    fn execute(self, db: &Database) -> Response {
        let store = db.lock().map_err(|_| anyhow::anyhow!("数据库不可用"))?;
        match self {
            Self::Read => store.player_defaults().map(Some),
            Self::Change(before, after) => store.edit_player_defaults(&before, &after).map(Some),
            Self::Setting(key, value) => store.set_setting(key, value).map(|_| None),
        }
    }
}

struct Worker {
    tx: mpsc::SyncSender<Work>,
    join: thread::JoinHandle<()>,
}

#[derive(Clone, Default)]
pub(crate) struct Writer(Rc<RefCell<Option<Worker>>>);

impl Writer {
    fn queue(&self, db: &Database, job: Job) -> anyhow::Result<oneshot::Receiver<Response>> {
        let mut worker = self.0.borrow_mut();
        if worker.is_none() {
            let (tx, rx) = mpsc::sync_channel::<Work>(32);
            let db = db.clone();
            let join = thread::Builder::new()
                .name("desktop-settings".into())
                .spawn(move || {
                    for (job, reply) in rx {
                        let result = job.execute(&db);
                        if let Err(Err(_)) = reply.send(result) {
                            eprintln!("设置读写失败");
                        }
                    }
                })?;
            *worker = Some(Worker { tx, join });
        }
        let (reply, rx) = oneshot::channel();
        worker
            .as_ref()
            .unwrap()
            .tx
            .try_send((job, reply))
            .map_err(|_| anyhow::anyhow!("设置队列不可用"))?;
        Ok(rx)
    }

    pub(crate) fn before_import(
        &self,
        db: &Database,
    ) -> anyhow::Result<oneshot::Receiver<Response>> {
        self.queue(db, Job::Read)
    }

    pub(crate) fn finish(&self) -> anyhow::Result<()> {
        if let Some(Worker { tx, join }) = self.0.take() {
            drop(tx);
            join.join()
                .map_err(|_| anyhow::anyhow!("设置线程异常退出"))?;
        }
        Ok(())
    }
}

impl Home {
    // 释放播放视图和偏好入队可能晚于窗口关闭消息，延后一帧再检查。
    // 仅在关闭窗口后有待写入的任务时重试，空闲无轮询。
    pub(crate) fn after_room_close(&mut self, cx: &mut Context<Self>) {
        if self.form.waiting_for_save {
            return;
        }
        self.schedule_auto_sync(cx);
        self.form.waiting_for_save = true;
        cx.spawn(async move |this, cx| {
            for delay in [40, 80, 160, 320, 640, 1280, 2560] {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(delay))
                    .await;
                if !this
                    .update(cx, |h, cx| {
                        if h.host.preferences_pending() && delay < 2560 {
                            return true;
                        }
                        h.form.waiting_for_save = false;
                        #[cfg(windows)]
                        if h.host.take_preference_warning() {
                            h.form.record("保留其他窗口已保存的屏蔽词");
                            h.notice = Some("其他窗口已更新屏蔽词，已保留其词表".into());
                            cx.notify();
                        }
                        if h.page == Page::Settings && !h.form.editing() {
                            h.read_settings(cx);
                        }
                        false
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn save_setting(
        &mut self,
        key: &'static str,
        value: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.queue_settings(Job::Setting(key, value), cx);
    }

    pub(crate) fn read_settings(&mut self, cx: &mut Context<Self>) {
        self.queue_settings(Job::Read, cx);
    }

    pub(super) fn edit_defaults(&mut self, after: PlayerDefaults, cx: &mut Context<Self>) {
        if self.form.player == after {
            return;
        }
        let before = self.form.player.clone();
        if self.queue_settings(Job::Change(before.clone(), after.clone()), cx) {
            if before.keywords != after.keywords {
                self.schedule_auto_sync(cx);
            }
            self.form.player = after;
        }
        cx.notify();
    }

    fn queue_settings(&mut self, job: Job, cx: &mut Context<Self>) -> bool {
        let app = matches!(job, Job::Setting(..));
        let edit = matches!(job, Job::Change(..));
        let Ok(result) = self.form.writer.queue(&self.db, job) else {
            self.notice = Some("设置队列繁忙，请重试".into());
            cx.notify();
            return false;
        };
        if !app {
            self.form.revision += 1;
        }
        let version = self.form.revision;
        cx.spawn(async move |this, cx| {
            let saved = result.await;
            let _ = this.update(cx, |h, cx| match saved {
                Ok(Ok(Some(value))) if h.form.revision == version => {
                    h.form.keyword_focus.reconcile(&value.keywords);
                    h.form.player = value;
                    cx.notify();
                }
                Ok(Ok(_)) => {}
                _ => {
                    h.notice = Some(
                        if edit {
                            "播放设置未保存，请核对最新设置"
                        } else {
                            "设置读写失败"
                        }
                        .into(),
                    );
                    if edit && h.form.revision == version {
                        h.read_settings(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exit_drains_ordered_changes_even_after_the_view_is_gone() -> anyhow::Result<()> {
        let folder = std::env::temp_dir().join(format!(
            "simple_live_settings-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        std::fs::create_dir(&folder)?;
        let path = folder.join("prefs.db");
        let db = Arc::new(Mutex::new(simple_live_store::Store::open(&path)?));
        let writer = Writer::default();
        assert!(writer.0.borrow().is_none());
        let mut before = PlayerDefaults::default();
        for font_size in 15..=25 {
            let after = PlayerDefaults {
                font_size,
                ..before.clone()
            };
            drop(writer.queue(&db, Job::Change(before, after.clone()))?);
            before = after;
        }
        drop(writer.queue(&db, Job::Setting("site", "huya"))?);
        writer.finish()?;
        drop(db);
        let reopened = simple_live_store::Store::open(&path)?;
        assert_eq!(reopened.player_defaults()?, before);
        assert_eq!(reopened.setting("site")?.as_deref(), Some("huya"));
        drop(reopened);
        std::fs::remove_file(path)?;
        std::fs::remove_dir(folder)?;
        Ok(())
    }
}
