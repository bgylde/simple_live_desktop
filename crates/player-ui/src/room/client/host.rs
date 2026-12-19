//! 一个进程共享偏好写入顺序。每个窗口单独持有解码、截图、错误和回收状态。
use super::*;
use std::{
    path::Path,
    sync::{atomic::AtomicUsize, mpsc},
};

type Database = Arc<Mutex<Store>>;
type Write = (Database, Preferences, Preferences);

struct Writer {
    sender: SyncSender<Write>,
    pending: Arc<AtomicUsize>,
    thread: Recorder,
}

impl Writer {
    fn start(warning: Arc<AtomicBool>) -> Result<Self> {
        let (sender, receiver) = mpsc::sync_channel::<Write>(16);
        let pending = Arc::<AtomicUsize>::default();
        let count = pending.clone();
        let thread = std::thread::Builder::new()
            .name("save-player-preferences".into())
            .spawn(move || {
                let mut status = Ok(());
                for (db, prefs, original) in receiver {
                    let result = db
                        .lock()
                        .map_err(|_| anyhow!("数据库不可用"))
                        .and_then(|db| prefs.save(&db, &original));
                    match result {
                        Ok(simple_live_store::PlayerSave::Saved) => {}
                        Ok(simple_live_store::PlayerSave::KeywordConflict) => {
                            warning.store(true, Ordering::Release);
                        }
                        Err(error) => status = status.and(Err(error)),
                    }
                    count.fetch_sub(1, Ordering::Release);
                }
                status
            })?;
        Ok(Self {
            sender,
            pending,
            thread,
        })
    }

    fn send(&self, job: Write) -> Result<()> {
        self.pending.fetch_add(1, Ordering::AcqRel);
        self.sender.try_send(job).map_err(|_| {
            self.pending.fetch_sub(1, Ordering::Release);
            anyhow!("无法排入播放偏好写入任务")
        })
    }

    fn finish(self) -> Result<()> {
        drop(self.sender);
        self.thread
            .join()
            .map_err(|_| anyhow!("偏好保存线程异常退出"))?
    }
}

pub(super) struct SessionSlot {
    pub serial: u64,
    pub workers: Workers,
    pub capture: screenshot::Capture,
    pub failure: Failure,
    pub metrics: Cell<Option<SyncSender<metrics::Sample>>>,
    recorder: RefCell<Option<Recorder>>,
    busy: Cell<bool>,
}

pub(super) struct Lease(pub Rc<SessionSlot>);

impl Drop for Lease {
    fn drop(&mut self) {
        self.0.busy.set(false);
    }
}

impl SessionSlot {
    fn ready(&self) -> bool {
        !self.busy.get()
            && self
                .recorder
                .borrow()
                .as_ref()
                .is_none_or(Recorder::is_finished)
            && self.capture.ready()
            && self.workers.is_finished()
            && matches!(self.workers.cleaned(), Ok(true))
    }

    fn finish(&self) -> Result<()> {
        let workers = self.workers.join();
        let capture = self.capture.finish();
        self.metrics.take();
        if let Some(writer) = self.recorder.take() {
            writer.join().map_err(|_| anyhow!("指标线程异常退出"))??;
        }
        workers?;
        capture?;
        self.failure.take().map_or(Ok(()), Err)
    }
}

#[derive(Clone, Default)]
pub struct PlayerHost {
    sessions: Rc<RefCell<Vec<Rc<SessionSlot>>>>,
    serial: Rc<Cell<u64>>,
    opening: Failure,
    writer: Rc<RefCell<Option<Writer>>>,
    preference_warning: Arc<AtomicBool>,
}

impl PlayerHost {
    /// 词表交换必须等全部房间和按退出次序写入的偏好任务完成。
    pub fn ready(&self) -> bool {
        self.sessions.borrow().iter().all(|s| s.ready()) && !self.preferences_pending()
    }

    pub fn preferences_pending(&self) -> bool {
        self.writer
            .borrow()
            .as_ref()
            .is_some_and(|w| w.pending.load(Ordering::Acquire) != 0)
    }

    /// 多个窗口同时冲突只提示一次。后台写入的真实失败仍由 finish 返回。
    pub fn take_preference_warning(&self) -> bool {
        self.preference_warning.swap(false, Ordering::AcqRel)
    }

    pub(super) fn open_error(&self) -> Failure {
        self.opening.clone()
    }

    pub fn take_error(&self) -> bool {
        self.opening.take().is_some()
            || self
                .sessions
                .borrow()
                .iter()
                .any(|s| s.failure.take().is_some())
    }

    pub(super) fn save(
        &self,
        db: Database,
        prefs: Preferences,
        original: Preferences,
    ) -> Result<()> {
        let mut writer = self.writer.borrow_mut();
        if writer.is_none() {
            *writer = Some(Writer::start(self.preference_warning.clone())?);
        }
        writer.as_ref().unwrap().send((db, prefs, original))
    }

    pub(super) fn allocate(&self, path: Option<&Path>) -> Result<Rc<SessionSlot>> {
        let mut sessions = self.sessions.borrow_mut();
        // 只回收已退出且所有后台工作均完成的会话，不等待其他窗口。
        for old in sessions.extract_if(.., |s| s.ready()) {
            old.finish()?;
        }
        if sessions.is_empty() {
            anyhow::ensure!(
                player_ffmpeg::live_hardware_frames() == 0,
                "上个窗口尚未完成清理"
            );
        }
        let (metrics, recorder) = match path {
            Some(path) => {
                let (tx, job) = metrics::start(path)?;
                (Some(tx), Some(job))
            }
            None => (None, None),
        };
        let serial = self.serial.get().wrapping_add(1);
        self.serial.set(serial);
        let slot = Rc::new(SessionSlot {
            serial,
            workers: Default::default(),
            capture: Default::default(),
            failure: Default::default(),
            metrics: Cell::new(metrics),
            recorder: RefCell::new(recorder),
            busy: Cell::new(true),
        });
        sessions.push(slot.clone());
        Ok(slot)
    }

    /// 仅在 GPUI 已退出后调用。即使某个会话失败，其他窗口也必须全部回收。
    pub fn finish(&self) -> Result<()> {
        let mut status = self.opening.take().map_or(Ok(()), Err);
        for session in self.sessions.take() {
            status = status.and(session.finish());
        }
        if let Some(writer) = self.writer.take() {
            status = status.and(writer.finish());
        }
        let frames = player_ffmpeg::live_hardware_frames();
        println!("live_hardware_frames={frames}");
        anyhow::ensure!(frames == 0, "关闭后仍有硬件视频帧");
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyword_conflict_warns_once_and_real_write_errors_still_fail() -> Result<()> {
        use simple_live_store::{PREFERENCE_BYTES, PREFERENCES};
        let dir = std::env::temp_dir().join(format!(
            "simple_live_host-prefs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        std::fs::create_dir(&dir)?;
        let path = dir.join("client.db");
        let db = Arc::new(Mutex::new(Store::open(&path)?));
        let host = PlayerHost::default();
        {
            let guard = db.lock().unwrap();
            let initial = Preferences::load(&guard);
            guard.set_setting(PREFERENCES, r#"{"keywords":["a"],"volume":34}"#)?;
            let edited = Preferences::load(&guard);
            guard.set_setting(PREFERENCES, r#"{"keywords":["b"]}"#)?;
            host.save(db.clone(), edited, initial)?;
            // 写线程仍在等锁，查询状态不能访问 SQLite。
            assert!(host.preferences_pending());
            assert!(!host.take_preference_warning());
        }
        host.finish()?;
        assert!(!host.preferences_pending());
        assert!(host.clone().take_preference_warning());
        assert!(!host.take_preference_warning());
        {
            let guard = db.lock().unwrap();
            assert_eq!(guard.player_defaults()?.keywords, ["b"]);
            let row = guard.setting(PREFERENCES)?.unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&row)?["volume"],
                34
            );
            let large = serde_json::json!({"extra":"a".repeat(PREFERENCE_BYTES - 16)});
            guard.set_setting(PREFERENCES, &large.to_string())?;
            host.save(db.clone(), Preferences::default(), Preferences::default())?;
        }
        assert!(host.finish().is_err());
        assert!(!host.take_preference_warning());
        drop(db);
        std::fs::remove_file(path)?;
        std::fs::remove_dir(dir)?;
        Ok(())
    }

    #[test]
    fn releases_are_scoped_and_a_failed_window_does_not_poison_the_next() -> Result<()> {
        let host = PlayerHost::default();
        let left = Lease(host.allocate(None)?);
        let right = Lease(host.allocate(None)?);
        assert_ne!(left.0.serial, right.0.serial);
        left.0.failure.replace(Some(anyhow!("synthetic")));
        drop(left);
        assert!(host.take_error());
        let next = Lease(host.allocate(None)?);
        assert_eq!(host.sessions.borrow().len(), 2);
        assert!(next.0.failure.borrow().is_none());
        drop(right);
        assert!(!host.ready());
        drop(next);
        assert!(host.ready());
        host.finish()
    }
}
