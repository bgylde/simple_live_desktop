//! 解码线程拥有 FFmpeg 和音频输出，主线程只取已经到时的最新一帧。
use super::{
    audio::Output,
    video::{self, Picture},
};
use anyhow::{Result, ensure};
use player_core::DecoderMode;
use player_ffmpeg::{AudioBlock, AudioFormat, Frame, live};
use player_net::LiveStream;
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(super) enum Source {
    Local(PathBuf),
    Live(LiveStream),
}

#[derive(Default)]
pub(super) struct Playback {
    pub picture: Option<Picture>,
    pub finished: Option<Result<()>>,
    pub silent: bool,
    pub video: Option<VideoFormat>,
    pub skipped: u64,
}

/// 只复制已交付画面的元数据，信息面板不持有解码帧或像素缓冲区。
#[derive(Clone, Copy)]
pub(super) struct VideoFormat {
    pub codec: &'static str,
    pub width: u32,
    pub height: u32,
    pub source_fps: Option<f64>,
    pub duration_us: i64,
    pub hardware: Option<&'static str>,
}

pub(super) const OUTPUT: AudioFormat = AudioFormat {
    rate: 48_000,
    channels: 2,
    mask: 0,
};

#[derive(Default)]
pub(super) struct Session {
    pub stop: Arc<AtomicBool>,
    pub paused: AtomicBool,
    #[cfg(target_os = "linux")]
    pub display_width: std::sync::atomic::AtomicU32,
    #[cfg(target_os = "linux")]
    pub paint_failed: AtomicBool,
    pub volume: AtomicU8,
    pub decoded: AtomicU64,
    pub hardware_frames: AtomicU64,
    pub backend: OnceLock<&'static str>,
    pub samples: AtomicU64,
    pub playback: Mutex<Playback>,
    pub metrics: OnceLock<live::Metrics>,
    pub meter: Mutex<super::info::Meter>,
    audio_clock: Mutex<Option<(i64, Instant)>>,
}

// 仅主线程持有句柄。切台与返回时发出取消，避免在 GPUI 回调中等待解码或网络。
#[derive(Clone, Default)]
pub struct PlayerHost {
    jobs: Rc<RefCell<Vec<Job>>>,
    #[cfg(feature = "client")]
    saves: Rc<RefCell<Option<JoinHandle<Result<()>>>>>,
}

struct Job {
    state: Arc<Session>,
    thread: JoinHandle<()>,
}

impl PlayerHost {
    fn reap(&self, all: bool) -> Result<()> {
        let mut jobs = self.jobs.borrow_mut();
        let mut failed = false;
        for i in (0..jobs.len()).rev() {
            if all || jobs[i].thread.is_finished() {
                let job = jobs.swap_remove(i);
                job.state.cancel();
                failed |= job.thread.join().is_err();
            }
        }
        #[cfg(feature = "client")]
        {
            let mut saves = self.saves.borrow_mut();
            if (all || saves.as_ref().is_some_and(JoinHandle::is_finished))
                && let Some(save) = saves.take()
            {
                save.join()
                    .map_err(|_| anyhow::anyhow!("设置写入线程异常退出"))??;
            }
        }
        ensure!(!failed, "播放线程异常退出");
        Ok(())
    }

    #[cfg(feature = "client")]
    pub(super) fn save_preferences(
        &self,
        job: impl FnOnce() -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let mut pending = self.saves.borrow_mut();
        let previous = pending.take();
        // 退出或关闭多个窗口时按提交顺序合并修改。前一个失败也要执行后续写入。
        *pending = Some(
            thread::Builder::new()
                .name("simple_live_save".into())
                .spawn(move || {
                    let prior = previous.map_or(Ok(()), |worker| {
                        worker
                            .join()
                            .unwrap_or_else(|_| Err(anyhow::anyhow!("设置写入线程异常退出")))
                    });
                    prior.and(job())
                })?,
        );
        Ok(())
    }

    #[cfg(feature = "client")]
    pub fn preferences_pending(&self) -> bool {
        self.saves
            .borrow()
            .as_ref()
            .is_some_and(|job| !job.is_finished())
    }

    pub fn finish(&self) -> Result<()> {
        self.reap(true)
    }

    #[cfg(feature = "client")]
    pub fn ready(&self) -> bool {
        self.jobs.borrow().iter().all(|j| j.thread.is_finished())
    }

    #[cfg(feature = "client")]
    pub fn take_error(&self) -> bool {
        self.reap(false).is_err()
    }

    pub(super) fn start(
        &self,
        source: Source,
        volume: u8,
        sound: bool,
        mode: DecoderMode,
    ) -> Result<Arc<Session>> {
        self.reap(false)?;
        let state = Arc::new(Session {
            volume: AtomicU8::new(volume),
            ..Default::default()
        });
        let worker = state.clone();
        let thread = thread::Builder::new()
            .name("simple_live_video".into())
            .spawn(move || {
                let result = worker.play(source, sound, mode);
                worker.playback.lock().unwrap().finished = Some(result);
            })?;
        self.jobs.borrow_mut().push(Job {
            state: state.clone(),
            thread,
        });
        Ok(state)
    }
}

enum Sound<'a> {
    File(&'a Path),
    Live(live::Audio),
}

impl Session {
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn play(&self, source: Source, sound: bool, mode: DecoderMode) -> Result<()> {
        thread::scope(|scope| {
            let mut clock = Clock::default();
            let mut failure = None;
            let mut present = |frame: Frame| {
                if let Err(error) = self.present(frame, &mut clock) {
                    failure = Some(error);
                    return false;
                }
                !self.stopped()
            };
            let result = match &source {
                Source::Local(path) => {
                    if sound {
                        scope.spawn(move || self.audio(Sound::File(path)));
                    }
                    player_ffmpeg::decode_with_mode(path, mode, &self.stop, &mut present)
                }
                Source::Live(stream) => {
                    let (input, video, audio, metrics) =
                        live::channel(stream.clone(), self.stop.clone());
                    let _ = self.metrics.set(metrics);
                    scope.spawn(move || input.run());
                    if sound {
                        scope.spawn(move || self.audio(Sound::Live(audio)));
                    } else {
                        drop(audio);
                    }
                    video.decode_with_mode(mode, &self.stop, &mut present)
                }
            };
            // 给最后一个本地画面及已提交的尾部 PCM 留出最后一个帧间隔。
            if matches!(source, Source::Local(_)) && result.is_ok() && !self.stopped() {
                thread::sleep(clock.last_frame);
            }
            self.cancel();
            if let Some(error) = failure {
                return Err(error);
            }
            let stats = result?;
            ensure!(stats.frames > 0, "没有可播放的视频帧");
            Ok(())
        })
    }

    fn audio(&self, source: Sound<'_>) {
        if self.stream_audio(source).is_err() && !self.stopped() {
            self.playback.lock().unwrap().silent = true;
        }
    }

    fn stream_audio(&self, source: Sound<'_>) -> Result<()> {
        #[cfg(target_os = "macos")]
        let mut output = Output::new()?;
        #[cfg(target_os = "linux")]
        let mut output = Output::new(&self.stop)?;
        let format = OUTPUT;
        let mut pcm = Vec::with_capacity(960);
        let mut failure = None;
        let mut decoded = 0;
        #[cfg(target_os = "linux")]
        let mut recovering = false;
        let mut sink = |block: AudioBlock<'_>| {
            if self.paused.load(Ordering::Acquire) {
                while self.paused.load(Ordering::Acquire) && !self.stopped() {
                    thread::sleep(Duration::from_millis(8));
                }
                #[cfg(target_os = "linux")]
                output.resume();
            }
            let gain = f32::from(self.volume.load(Ordering::Relaxed)) / 100.;
            pcm.clear();
            pcm.extend(block.samples.iter().map(|x| (x * gain).clamp(-1., 1.)));
            if let Err(error) = output.write(&pcm, &self.stop) {
                #[cfg(target_os = "linux")]
                if !self.stopped() {
                    eprintln!("音频输出中断，{error}");
                }
                failure = Some(error);
                return false;
            }
            if self.stopped() {
                return false;
            }
            // 设备重连时丢弃的旧样本仍占媒体时间，诊断数据只统计送入设备的样本。
            let before = decoded;
            decoded += (pcm.len() / usize::from(format.channels)) as u64;
            #[cfg(target_os = "macos")]
            self.samples.store(decoded, Ordering::Relaxed);
            #[cfg(target_os = "linux")]
            {
                self.samples
                    .store(output.submitted_frames(), Ordering::Relaxed);
                if recovering != output.is_recovering() {
                    recovering = output.is_recovering();
                    self.playback.lock().unwrap().silent = recovering;
                }
            }
            if let Some(played) = output.played_frames() {
                let ahead = before as i64 - played as i64;
                let pts = block
                    .pts_us
                    .saturating_sub(ahead.saturating_mul(1_000_000) / i64::from(format.rate));
                *self.audio_clock.lock().unwrap() = Some((pts, Instant::now()));
            }
            true
        };
        let file = matches!(source, Sound::File(_));
        match source {
            Sound::File(path) => player_ffmpeg::decode_audio(path, format, &self.stop, &mut sink)?,
            Sound::Live(audio) => audio.decode(format, &self.stop, &mut sink)?,
        };
        if let Some(error) = failure {
            return Err(error);
        }
        if file {
            let started = Instant::now();
            while !self.stopped()
                && started.elapsed() < Duration::from_millis(120)
                && output.played_frames().unwrap_or(0) < decoded
            {
                thread::sleep(Duration::from_millis(3));
            }
        }
        Ok(())
    }

    fn present(&self, frame: Frame, clock: &mut Clock) -> Result<()> {
        self.decoded.fetch_add(1, Ordering::Relaxed);
        if let Some(name) = frame.hardware_name() {
            let _ = self.backend.set(name);
            self.hardware_frames.fetch_add(1, Ordering::Relaxed);
        }
        let pts = clock.advance(frame.pts_us(), frame.duration_us());
        #[cfg(target_os = "linux")]
        let mut prepared = None;
        while !self.stopped() {
            if self.paused.load(Ordering::Acquire) {
                clock.base = None;
                thread::sleep(Duration::from_millis(8));
                continue;
            }
            let audio = *self.audio_clock.lock().unwrap();
            let delay = clock.delay(pts, audio, Instant::now());
            if delay < -100_000 {
                self.playback.lock().unwrap().skipped += 1;
                return Ok(());
            }
            // 利用等待展示的时间完成颜色转换。至多预备一帧，转换后重新检查暂停、
            // 取消和音频时钟，不让 swscale 的耗时叠加到每帧的提交延迟上。
            #[cfg(target_os = "linux")]
            if delay <= 30_000 && prepared.is_none() {
                let width = self.display_width.load(Ordering::Relaxed);
                prepared = Some(video::convert(frame.view(), width)?);
                continue;
            }
            if delay <= 1_000 {
                let view = frame.view();
                #[cfg(target_os = "macos")]
                let image = video::convert(view)?;
                #[cfg(target_os = "linux")]
                let image = prepared.take().expect("到期画面已完成颜色转换");
                let mut playback = self.playback.lock().unwrap();
                playback.video = Some(VideoFormat {
                    codec: frame.codec_name(),
                    width: view.width,
                    height: view.height,
                    source_fps: frame.source_fps(),
                    duration_us: frame.duration_us(),
                    hardware: frame.hardware_name(),
                });
                // 尚未被界面取走就被下一帧替换，也计入本次播放的跳帧数。
                if playback.picture.replace(image).is_some() {
                    playback.skipped += 1;
                }
                break;
            }
            thread::sleep(Duration::from_micros(delay.min(8_000) as u64));
        }
        Ok(())
    }
}

#[derive(Default)]
struct Clock {
    next: i64,
    base: Option<(i64, Instant)>,
    last_frame: Duration,
}

impl Clock {
    fn advance(&mut self, pts: Option<i64>, duration: i64) -> i64 {
        let pts = pts.unwrap_or(self.next);
        if pts.abs_diff(self.next) > 1_000_000 {
            self.base = None;
        }
        let duration = if duration > 0 { duration } else { 33_333 };
        self.last_frame = Duration::from_micros(duration.min(100_000) as u64);
        self.next = pts.saturating_add(duration);
        pts
    }

    // 音频暂时欠载或时间戳突变时回退到单调时钟，不永久等待错误时间戳。
    fn delay(&mut self, pts: i64, audio: Option<(i64, Instant)>, now: Instant) -> i64 {
        if let Some((position, at)) = audio
            && now.duration_since(at) < Duration::from_millis(200)
            && position.abs_diff(pts) < 1_000_000
        {
            self.base = Some((position, at));
        }
        let (base, at) = *self.base.get_or_insert((pts, now));
        let delay = pts
            .saturating_sub(base)
            .saturating_sub(now.duration_since(at).as_micros() as i64);
        if delay.unsigned_abs() > 1_000_000 {
            self.base = Some((pts, now));
            return 0;
        }
        delay
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pacing_follows_sound_and_reanchors_after_discontinuity() {
        let now = Instant::now();
        let mut clock = Clock::default();
        assert_eq!(clock.advance(Some(2_000_000), 40_000), 2_000_000);
        assert_eq!(clock.delay(2_000_000, None, now), 0);
        assert_eq!(clock.advance(None, 40_000), 2_040_000);
        assert_eq!(clock.delay(2_040_000, Some((2_030_000, now)), now), 10_000);
        assert_eq!(
            clock.delay(2_040_000, None, now + Duration::from_millis(15)),
            -5_000
        );
        let jump = clock.advance(Some(i64::MAX), 0);
        assert_eq!(clock.delay(jump, None, now), 0);
    }
}
