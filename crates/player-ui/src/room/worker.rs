//! 每个代号使用独立的音频控制和帧接收端。重开前在后台回收上一代。
use crate::decoder::{Backend, Video};
use anyhow::{Result, anyhow};
use player_ffmpeg::{DecodeStats, HardwareLeases, MediaError};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
};

pub(super) enum Message {
    Video(Video),
    End(Result<DecodeStats, MediaError>),
}

#[derive(Default)]
pub(super) struct Totals {
    pub hardware: AtomicU64,
    pub software: AtomicU64,
    pub replayed: AtomicU64,
    pub peak_leases: AtomicU64,
    // 每个直播代号单独创建 Totals。首帧之前可能已经取消，此时没有已交付的租约。
    leases: OnceLock<HardwareLeases>,
}

impl Totals {
    pub fn hardware_leases(&self) -> usize {
        self.leases.get().map_or(0, HardwareLeases::current)
    }
}

#[derive(Default)]
struct Jobs {
    decoders: Vec<JoinHandle<()>>,
    audio: Option<JoinHandle<()>>,
}

impl Jobs {
    fn join(self) -> Result<()> {
        let mut result = Ok(());
        if let Some(audio) = self.audio {
            if audio.join().is_err() {
                result = Err(anyhow!("音频线程异常退出"));
            } else {
                println!("audio joined");
            }
        }
        for join in self.decoders {
            if join.join().is_err() {
                result = Err(anyhow!("输入或解码线程异常退出"));
            } else {
                println!("decoder joined");
            }
        }
        result
    }
}

#[derive(Default, Clone)]
pub(super) struct Workers {
    jobs: Rc<RefCell<Jobs>>,
    cleanup: Rc<RefCell<Option<JoinHandle<()>>>>,
    failed: Arc<AtomicBool>,
}

pub(super) enum Feed {
    Local(PathBuf),
    Live(player_ffmpeg::live::Video),
}

impl Workers {
    pub fn audio(&self, handle: JoinHandle<()>) {
        self.jobs.borrow_mut().audio = Some(handle);
    }
    #[cfg(any(test, feature = "client"))]
    pub fn is_finished(&self) -> bool {
        self.jobs
            .borrow()
            .decoders
            .iter()
            .all(JoinHandle::is_finished)
            && self
                .jobs
                .borrow()
                .audio
                .as_ref()
                .is_none_or(JoinHandle::is_finished)
    }

    pub fn join(&self) -> Result<()> {
        let result = self.jobs.take().join();
        if let Some(join) = self.cleanup.take() {
            join.join().map_err(|_| anyhow!("回收线程异常退出"))?;
        }
        self.cleaned()?;
        result
    }

    pub fn cleaned(&self) -> Result<bool> {
        if self
            .cleanup
            .borrow()
            .as_ref()
            .is_some_and(|h| !h.is_finished())
        {
            return Ok(false);
        }
        anyhow::ensure!(!self.failed.load(Relaxed), "上一代工作线程未正常退出");
        Ok(true)
    }

    /// 只有上一代全部退出后才能启动下一代。线程创建失败时 jobs 仍归退出路径所有。
    pub fn retire(&self) -> Result<()> {
        anyhow::ensure!(self.cleaned()?, "仍在回收上一代");
        let (tx, rx) = mpsc::sync_channel::<Jobs>(1);
        let failed = self.failed.clone();
        failed.store(true, Relaxed);
        let cleanup = thread::Builder::new()
            .name("live-retire".into())
            .spawn(move || {
                if rx.recv().is_ok_and(|jobs| jobs.join().is_ok()) {
                    failed.store(false, Relaxed);
                }
            })?;
        self.cleanup.replace(Some(cleanup));
        if let Err(e) = tx.send(self.jobs.take()) {
            self.jobs.replace(e.0);
            return Err(anyhow!("回收线程提前退出"));
        }
        Ok(())
    }

    pub fn demux(
        &self,
        input: player_ffmpeg::live::Demux,
    ) -> Result<Receiver<Result<(), MediaError>>> {
        let (tx, rx) = mpsc::sync_channel(1);
        let join = thread::Builder::new()
            .name("live-input".into())
            .spawn(move || {
                let _ = tx.send(input.run());
            })?;
        self.jobs.borrow_mut().decoders.push(join);
        Ok(rx)
    }

    pub fn start(
        &self,
        path: &Path,
        backend: Backend,
        totals: Arc<Totals>,
        skip: u64,
    ) -> Result<Stream> {
        self.video(
            Feed::Local(path.to_owned()),
            backend,
            totals,
            skip,
            Arc::default(),
        )
    }

    pub fn video(
        &self,
        feed: Feed,
        backend: Backend,
        totals: Arc<Totals>,
        mut skip: u64,
        stop: Arc<AtomicBool>,
    ) -> Result<Stream> {
        let cancelled = stop.clone();
        // 三个名额含解码回调、队列、已取出但未提交的 pending。EOF 仍走同一 FIFO。
        let (tx, rx) = mpsc::sync_channel(MAX_WAITING);
        let (slots, decoder) = frame_slots();
        let join = thread::Builder::new()
            .name("video-decode".into())
            .spawn(move || {
                let mut output = |frame| {
                    match &frame {
                        Video::Gpu(frame) => {
                            totals.leases.get_or_init(|| frame.leases().clone());
                            totals.hardware.fetch_add(1, Relaxed);
                            totals
                                .peak_leases
                                .fetch_max(frame.leases_at_delivery() as u64, Relaxed);
                        }
                        Video::Cpu(_) => {
                            totals.software.fetch_add(1, Relaxed);
                        }
                    }
                    // 从文件起点重开，按展示序号跳过已处理帧，保留解码所需参考包。
                    if skip > 0 {
                        skip -= 1;
                        totals.replayed.fetch_add(1, Relaxed);
                        return !cancelled.load(Relaxed);
                    }
                    !cancelled.load(Relaxed)
                        && tx.send(Message::Video(frame)).is_ok()
                        && decoder.recv().is_ok()
                        && !cancelled.load(Relaxed)
                };
                let result = match feed {
                    Feed::Local(path) => backend.decode(&path, &cancelled, output),
                    Feed::Live(video) => match backend {
                        Backend::Software => {
                            video.decode(&cancelled, |frame| output(Video::Cpu(frame)))
                        }
                        Backend::Hardware(Ok(device)) => {
                            video.decode_hardware(&device, &cancelled, |frame| {
                                output(Video::Gpu(frame))
                            })
                        }
                        Backend::Hardware(Err(e)) => Err(e),
                    },
                };
                let _ = tx.send(Message::End(result));
            })?;
        self.jobs.borrow_mut().decoders.push(join);
        Ok(Stream {
            stop,
            rx,
            slots,
            ahead: None,
        })
    }
}

const MAX_WAITING: usize = 3;

// 第一个名额在解码线程启动时已经占用。后续名额在交付帧之后、解码下一帧之前获取。
// 保证低刷新窗口可一次取出多帧，无需等待生产者抢回 CPU。接收端销毁会唤醒等待者。
fn frame_slots() -> (SyncSender<()>, Receiver<()>) {
    let (slots, decoder) = mpsc::sync_channel(MAX_WAITING);
    for _ in 1..MAX_WAITING {
        slots.try_send(()).expect("初始名额与通道容量不符");
    }
    (slots, decoder)
}

pub(super) struct Stream {
    stop: Arc<AtomicBool>,
    rx: Receiver<Message>,
    ahead: Option<Video>,
    slots: SyncSender<()>,
}

impl Stream {
    // 只预看 FIFO 的队首，沿用其解码名额。取出不发还名额，不能越过帧提前读取 EOF。
    pub fn try_recv_if(
        &mut self,
        accept: impl FnOnce(Option<i64>) -> bool,
    ) -> Result<Message, mpsc::TryRecvError> {
        let frame = match self.ahead.take() {
            Some(frame) => frame,
            None => match self.rx.try_recv()? {
                Message::Video(frame) => frame,
                end => return Ok(end),
            },
        };
        if accept(frame.pts_us()) {
            Ok(Message::Video(frame))
        } else {
            self.ahead = Some(frame);
            Err(mpsc::TryRecvError::Empty)
        }
    }

    pub fn holding_future_frame(&self) -> bool {
        self.ahead.is_some()
    }

    // UI 线程不能阻塞。解码结束或取消后不再需要归还名额。
    pub fn consumed(&self) {
        let result = self.slots.try_send(());
        debug_assert!(!matches!(result, Err(mpsc::TrySendError::Full(()))));
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_frames_and_current_frame_share_three_slots() {
        let (slots, decoder) = frame_slots();
        // 第一个名额给初始帧，接下来两帧无需等待 UI。取走 pending 本身不能释放名额。
        for _ in 1..3 {
            assert_eq!(decoder.try_recv(), Ok(()));
        }
        assert_eq!(decoder.try_recv(), Err(mpsc::TryRecvError::Empty));
        for _ in 0..3 {
            slots.try_send(()).unwrap();
        }
        for _ in 0..3 {
            assert_eq!(decoder.try_recv(), Ok(()));
        }
        assert_eq!(decoder.try_recv(), Err(mpsc::TryRecvError::Empty));
        drop(slots);
        assert!(decoder.recv().is_err());
    }
}
