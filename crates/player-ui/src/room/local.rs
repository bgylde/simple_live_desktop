//! 文件与直播共用视频调度、帧队列和 GPU 呈现。重连由会话处理。
use super::{
    perf::{
        Composition, VideoClock,
        lateness::{Expired, Trace},
    },
    sound::{Input, Sound, VideoChange},
    worker::{Feed, Message, Stream, Totals, Workers},
};
use crate::{
    cli::Simulation,
    decoder::{Backend, Video, can_fallback, hardware_error, surface},
};
use anyhow::{Result, bail, ensure};
use player_core::DecoderMode;
use player_ffmpeg::{DecodeStats, HardwareFrame, MediaError};
use player_renderer::{GpuStats, Renderer};
use std::{
    path::PathBuf,
    sync::{Arc, atomic::Ordering::Relaxed, mpsc::TryRecvError},
    time::{Duration, Instant},
};

#[derive(Default, Clone, Copy)]
pub(super) struct Counts {
    pub requested: DecoderMode,
    pub simulation: Option<Simulation>,
    pub hardware: u64,
    pub software: u64,
    pub replayed: u64,
    pub discarded: u64,
    pub peak_leases: u64,
    pub pool_size: Option<u32>,
    pub surface: Option<&'static str>,
    pub gpu: GpuStats,
    pub fallback: Option<&'static str>,
    pub fallback_native_code: Option<i32>,
    pub rebuilt: bool,
    pub error_kind: Option<&'static str>,
    pub native_code: Option<i32>,
    pub decoded: u64,
    pub presented: u64,
    pub uploads: u64,
    pub late: u64,
    pub future_holds: u64,
    pub hidden: u64,
    /// hidden 中仅因交换链被遮挡而跳过的帧，不重复计入 consumed。
    pub occluded: u64,
    pub first: Option<i64>,
    pub last: Option<i64>,
    pub first_presented: Option<i64>,
    pub last_presented: Option<i64>,
    pub tail: [Option<i64>; 3],
    pub format: Option<&'static str>,
    pub visible_size: Option<[u32; 2]>,
    pub presented_codec: Option<&'static str>,
    pub drained: Option<u64>,
    pub missing: u64,
    pub backwards: u64,
    pub reanchors: u64,
    pub partial: Option<bool>,
}

impl Counts {
    pub fn consumed(&self) -> u64 {
        self.presented + self.late + self.hidden
    }

    pub fn actual(&self) -> Option<DecoderMode> {
        self.format.map(|f| {
            if f == "d3d11" {
                DecoderMode::Hardware
            } else {
                DecoderMode::Software
            }
        })
    }
}

#[derive(Default, Clone)]
struct Timeline {
    previous: Option<i64>,
    // 记录近期小幅回退（如 FLV CTS=0 B 帧重排）前的高水位 PTS 与已虚加时长，
    // 避免下一帧越过高水位时将回退差值二次累加导致 0.5x 慢放。
    reorder_anchor: Option<(i64, i64)>,
    estimated: bool,
    due: i64,
    duration: i64,
    reanchors: u64,
    last_wake: Option<Duration>,
    slow_wakes: u8,
    recent_step: Option<i64>,
    pair_us: Option<i64>,
}

impl Timeline {
    // 只采样真正的 GPUI 唤醒。连续三次间隔超过一个半帧周期才认为窗口跟不上视频。
    // 单次尖峰、暂停恢复或换源不应改变常规容差。播放计时不包含暂停时长。
    fn wake(&mut self, position: Duration) {
        let gap = self
            .last_wake
            .replace(position)
            .map_or(0, |prev| position.saturating_sub(prev).as_micros());
        if self.duration > 0 && gap <= 250_000 && gap * 2 >= 3 * self.duration as u128 {
            self.slow_wakes = self.slow_wakes.saturating_add(1).min(3);
        } else {
            self.slow_wakes = 0;
        }
    }

    // FLV 的标称帧时长与相邻 PTS 不一定相等。预看与推进必须应用相同的重锚规则。
    fn step(&self, pts: Option<i64>) -> Option<i64> {
        match (self.previous, pts) {
            (Some(old), Some(new)) => {
                if let Some((high, added)) = self.reorder_anchor
                    && new >= high
                {
                    let delta = new.saturating_sub(high);
                    if delta <= 500_000 {
                        return Some(delta.saturating_sub(added).max(0));
                    }
                }
                let delta = new.saturating_sub(old);
                (0..=1_000_000).contains(&delta).then_some(delta)
            }
            _ => Some(self.duration),
        }
    }

    fn successor_due(&self, pts: Option<i64>) -> i64 {
        self.due
            .saturating_add(self.step(pts).unwrap_or(self.duration))
    }

    fn change(&self, pts: Option<i64>) -> Option<VideoChange> {
        let (old, start) = (self.previous?, pts?);
        // 近一秒的接缝可能分居音、视频重锚阈值两侧。缺少任一原始 PTS 时不猜。
        if self.estimated || (0..960_000).contains(&start.saturating_sub(old)) {
            return None;
        }
        Some(VideoChange {
            end: old.saturating_add(self.duration),
            start,
            compressed: self.step(pts).is_none(),
        })
    }

    fn preview_boundary(
        &self,
        first: Option<i64>,
        duration: i64,
        second: Option<i64>,
    ) -> Option<VideoChange> {
        self.change(first).or_else(|| {
            let mut next = self.clone();
            next.advance(first, duration);
            next.change(second)
        })
    }

    /// 原始有符号 PTS 留给诊断，调度从首帧零点起算。缺失时用上帧时长，
    /// 时间戳倒退或大幅间断时重锚，避免损坏的输入让播放无限等待。
    fn advance(&mut self, pts: Option<i64>, duration: i64) {
        let step = self.step(pts);
        self.reanchors += u64::from(step.is_none());
        let delta = step.unwrap_or(self.duration);
        match (self.previous, pts) {
            (Some(old), Some(new)) if new < old => {
                let back = old.saturating_sub(new);
                if back <= 500_000 {
                    let (high, added) = self.reorder_anchor.unwrap_or((old, 0));
                    self.reorder_anchor = Some((high.max(old), added.saturating_add(delta)));
                } else {
                    self.reorder_anchor = None;
                }
            }
            (_, Some(new)) => {
                if let Some((high, added)) = self.reorder_anchor {
                    if new >= high {
                        self.reorder_anchor = None;
                    } else if high.saturating_sub(new) <= 500_000 {
                        self.reorder_anchor = Some((high, added.saturating_add(delta)));
                    } else {
                        self.reorder_anchor = None;
                    }
                }
            }
            _ => {
                self.reorder_anchor = None;
            }
        }
        // 短时间内帧率可高于标称值。只让连续、有效的 PTS 影响额外检查次数。
        let sample = step
            .filter(|d| pts.is_some() && self.previous.is_some() && (8_000..=40_000).contains(d));
        self.pair_us = self.recent_step.zip(sample).map(|(a, b)| a + b);
        self.recent_step = sample;
        self.due = self.due.saturating_add(delta);
        self.previous = pts.or_else(|| self.previous.map(|p| p.saturating_add(delta)));
        self.estimated = pts.is_none();
        self.duration = match duration {
            1..=1_000_000 => duration,
            _ if self.duration > 0 => self.duration,
            _ => 33_333,
        };
    }

    fn ready(&self, now: i64) -> bool {
        now >= self.due - self.duration / 2
    }

    fn late(&self, now: i64) -> bool {
        now.saturating_sub(self.due) > self.late_limit()
    }

    fn backlogged(&self, now: i64) -> bool {
        self.slow_wakes == 3
            && (8_000..=19_000).contains(&self.duration)
            && now.saturating_sub(self.due) >= self.duration * 3 / 4
    }

    fn late_limit(&self) -> i64 {
        if self.slow_wakes == 3 {
            // 下一帧已到期才替换当前帧。没有替代帧时仍保留队尾。
            self.duration
        } else {
            (self.duration * 2).max(50_000)
        }
    }
}

pub(super) enum Presented {
    Wait,
    Redraw,
    Video,
    Finished { partial: bool },
}

pub(super) struct Playback {
    pub sound: Option<Sound>,
    path: Option<PathBuf>,
    workers: Workers,
    pub(super) totals: Arc<Totals>,
    stream: Option<Stream>,
    pending: Option<Video>,
    // 仅在音频接缝处把原队首暂存于此。它仍占用解码名额，第三帧仍由 Stream 保管。
    boundary_next: Option<Video>,
    deferred_end: Option<Result<DecodeStats, MediaError>>,
    // 暂停和尺寸变化时重画。AVFrame 本身保留解码池的租约，直到更新画面。
    displayed: Option<HardwareFrame>,
    yuv_uploaded: bool,
    strict_due: bool,
    backlogged: bool,
    clock: Timeline,
    trace: Option<Box<Trace>>,
    counts: Counts,
    end: Option<DecodeStats>,
    switch_at: Option<u64>,
}

impl Playback {
    pub(super) fn actual_decoder(&self) -> Option<DecoderMode> {
        self.counts.actual()
    }

    pub(super) fn trace_lateness(
        &mut self,
        perf: &Composition,
        first: Instant,
        generation: u64,
        renderer: Option<&Renderer>,
    ) {
        if self.trace.is_none()
            && let Some(sound) = &mut self.sound
        {
            sound.enable_sync_metrics();
        }
        let trace = self
            .trace
            .get_or_insert_with(|| Box::new(Trace::new(perf, first, generation)));
        trace.update(
            generation,
            renderer.map_or(0, |r| r.gpu_stats().latency_deferrals),
        );
    }

    pub fn start(
        path: PathBuf,
        requested: DecoderMode,
        simulation: Option<Simulation>,
        backend: Backend,
        workers: Workers,
    ) -> Result<Self> {
        let totals = Arc::new(Totals::default());
        let stream = workers.start(&path, backend, totals.clone(), 0)?;
        Ok(Self::new(
            Some(path),
            requested,
            simulation,
            workers,
            totals,
            stream,
        ))
    }

    fn new(
        path: Option<PathBuf>,
        requested: DecoderMode,
        simulation: Option<Simulation>,
        workers: Workers,
        totals: Arc<Totals>,
        stream: Stream,
    ) -> Self {
        Self {
            sound: None,
            path,
            workers,
            totals,
            stream: Some(stream),
            pending: None,
            boundary_next: None,
            deferred_end: None,
            displayed: None,
            yuv_uploaded: false,
            strict_due: false,
            backlogged: false,
            clock: Timeline::default(),
            trace: None,
            counts: Counts {
                requested,
                simulation,
                ..Default::default()
            },
            end: None,
            switch_at: None,
        }
    }

    pub fn live(
        video: player_ffmpeg::live::Video,
        stop: Arc<std::sync::atomic::AtomicBool>,
        requested: DecoderMode,
        simulation: Option<Simulation>,
        backend: Backend,
        workers: Workers,
    ) -> Result<Self> {
        let totals = Arc::new(Totals::default());
        let stream = workers.video(Feed::Live(video), backend, totals.clone(), 0, stop)?;
        Ok(Self::new(
            None, requested, simulation, workers, totals, stream,
        ))
    }

    pub fn retire(mut self) -> (Arc<Totals>, Option<HardwareFrame>, Option<Video>) {
        self.stream.take();
        self.sound.take();
        (self.totals, self.displayed, self.pending)
    }

    pub fn enable_audio(&mut self, volume: f32, muted: bool) -> Result<()> {
        let Some(path) = self.path.clone() else {
            bail!("缺少本地音轨路径")
        };
        self.sound = Some(Sound::start(
            Input::Local(player_ffmpeg::LocalAudio::new(path)),
            &self.workers,
            volume,
            muted,
        )?);
        Ok(())
    }

    fn elapsed(&mut self, wall: Duration) -> Option<i64> {
        match &mut self.sound {
            Some(sound) => sound.elapsed(wall),
            None => Some(wall.as_micros().min(i64::MAX as u128) as i64),
        }
    }

    pub fn presented(&self) -> u64 {
        self.counts.presented
    }

    pub fn snapshot(&self) -> Counts {
        let hardware = self.totals.hardware.load(Relaxed);
        let replayed = self.totals.replayed.load(Relaxed);
        let software = self.totals.software.load(Relaxed);
        let discarded = self
            .switch_at
            .map_or(0, |n| hardware.saturating_sub(n) + replayed);
        Counts {
            hardware,
            software,
            decoded: hardware + software,
            replayed,
            discarded,
            peak_leases: self.totals.peak_leases.load(Relaxed),
            reanchors: self.counts.reanchors + self.clock.reanchors,
            ..self.counts
        }
    }

    pub fn error(&mut self, err: &MediaError) {
        self.counts.error_kind = Some(err.kind);
        self.counts.native_code = err.native_code;
    }

    pub fn fallback(&mut self, renderer: &mut Renderer, err: &MediaError) -> Result<bool> {
        let Some(path) = &self.path else {
            return Ok(false);
        };
        if !can_fallback(self.counts.requested, self.switch_at.is_some(), err) {
            return Ok(false);
        }
        let consumed = self.counts.consumed();
        if let Some(sound) = &mut self.sound {
            sound.switch_video();
        }
        self.switch_at = Some(consumed);
        self.counts.fallback = Some(err.kind);
        self.counts.fallback_native_code = err.native_code;
        self.stream.take();
        self.pending.take();
        self.boundary_next.take();
        self.deferred_end.take();
        self.displayed.take();
        self.end = None;
        self.counts.drained = None;
        self.counts.partial = None;
        self.counts.reanchors += self.clock.reanchors;
        self.clock = Timeline::default();
        self.yuv_uploaded = false;
        self.counts.last = self.counts.last_presented;
        if err.kind == "device_lost" {
            renderer.recover()?;
            self.counts.rebuilt = true;
        }
        self.stream =
            Some(
                self.workers
                    .start(path, Backend::Software, self.totals.clone(), consumed)?,
            );
        eprintln!(
            "fallback={} native_code={:?} resume_after={} device_rebuild={}",
            err.kind, err.native_code, consumed, self.counts.rebuilt
        );
        Ok(true)
    }

    // 三个在途帧可能有两个仍在旧段。音频先跨段时先检查它们之间的两个接缝，
    // 不能把尚未到视频帧的音频跳变当作迟到量。预看不归还名额，也不越过帧提交 EOF。
    fn preview_media(&mut self, now: i64) -> Result<i64> {
        let (Some(pts), Some(sound)) = (self.clock.previous, &self.sound) else {
            return Ok(now);
        };
        let end = pts.saturating_add(self.clock.duration);
        if self.pending.is_none()
            || self.end.is_some()
            || !(sound.near_change(end)
                || sound.near_change(end.saturating_add(self.clock.duration)))
        {
            return Ok(now);
        }
        if let Some(change) = self.peek_boundary()?
            && let Some(sound) = &self.sound
        {
            return Ok(now.saturating_sub(sound.preview_change(change)));
        }
        Ok(now)
    }

    fn peek_boundary(&mut self) -> Result<Option<VideoChange>> {
        let Some(stream) = &mut self.stream else {
            bail!("解码通道已关闭")
        };
        if self.boundary_next.is_none() && self.deferred_end.is_none() {
            match stream.try_recv_if(|_| true) {
                Ok(Message::Video(frame)) => self.boundary_next = Some(frame),
                Ok(Message::End(end)) => self.deferred_end = Some(end),
                Err(TryRecvError::Empty) => (),
                Err(TryRecvError::Disconnected) => bail!("解码线程在排空前退出"),
            }
        }
        let Some(first) = &self.boundary_next else {
            return Ok(None);
        };
        let mut second = None;
        if self.deferred_end.is_none() && self.clock.change(first.pts_us()).is_none() {
            match stream.try_recv_if(|pts| {
                second = pts;
                false
            }) {
                Ok(Message::End(end)) => self.deferred_end = Some(end),
                Err(TryRecvError::Empty) => (),
                Err(TryRecvError::Disconnected) => bail!("解码线程在排空前退出"),
                Ok(Message::Video(_)) => unreachable!("第三帧只预看，不出队"),
            }
        }
        Ok(self
            .clock
            .preview_boundary(first.pts_us(), first.duration_us(), second))
    }

    fn receive(&mut self, replacing_at: Option<i64>) -> Result<bool> {
        if self.end.is_some() {
            return Ok(false);
        }
        let Some(stream) = &mut self.stream else {
            bail!("解码通道已关闭")
        };
        let held = stream.holding_future_frame() || self.boundary_next.is_some();
        let accept = |pts| replacing_at.is_none_or(|now| self.clock.successor_due(pts) <= now);
        let item = if let Some(frame) = self.boundary_next.take() {
            if !accept(frame.pts_us()) {
                self.boundary_next = Some(frame);
                return Ok(false);
            }
            Ok(Message::Video(frame))
        } else if let Some(end) = self.deferred_end.take() {
            Ok(Message::End(end))
        } else {
            stream.try_recv_if(accept)
        };
        match item {
            Ok(Message::Video(frame)) => {
                self.counts.format = Some(frame.format());
                if let Video::Gpu(f) = &frame {
                    if self.counts.pool_size.is_none() {
                        println!(
                            "D3D11VA format={} pool={} size={:?} crop={:?} sar={:?} matrix={:?} full_range={}",
                            f.surface_format(),
                            f.pool_size(),
                            f.size(),
                            f.crop_origin(),
                            f.sar(),
                            f.matrix(),
                            f.full_range()
                        );
                    }
                    self.counts.pool_size = Some(f.pool_size());
                    self.counts.surface = Some(f.surface_format());
                }
                let pts = frame.pts_us();
                if let Some(sound) = &mut self.sound {
                    sound.arm(pts);
                    sound.video_frame(pts, self.clock.change(pts));
                }
                self.clock.advance(pts, frame.duration_us());
                if let Some(pts) = pts {
                    self.counts.first.get_or_insert(pts);
                    self.counts.backwards += u64::from(self.counts.last.is_some_and(|v| v > pts));
                    self.counts.last = Some(pts);
                } else {
                    self.counts.missing += 1;
                }
                if self.pending.replace(frame).is_some() {
                    stream.consumed();
                    self.counts.late += 1;
                }
                self.yuv_uploaded = false;
                return Ok(true);
            }
            Ok(Message::End(result)) => {
                let stats = result?;
                ensure!(!stats.cancelled, "解码意外取消");
                self.counts.drained = Some(stats.drained);
                self.counts.partial = Some(stats.partial);
                self.end = Some(stats);
            }
            Err(TryRecvError::Empty) => {
                if replacing_at.is_some() && !held && stream.holding_future_frame() {
                    self.counts.future_holds += 1;
                }
            }
            Err(TryRecvError::Disconnected) => bail!("解码线程在排空前退出"),
        }
        Ok(false)
    }

    // 隐藏不等于暂停。仍按主时钟归还解码帧，避免视频背压阻塞同一连接里的音频。
    // 每次限制处理量，即使输入 PTS 异常也不会独占 UI 线程。
    pub fn advance_hidden(&mut self, position: Duration, occluded: bool) -> Result<bool> {
        let mut advanced = false;
        for _ in 0..4 {
            if self.pending.is_none() {
                self.receive(None)?;
            }
            let Some(now) = self.elapsed(position) else {
                break;
            };
            let now = self.preview_media(now)?;
            if self.pending.is_none() || !self.clock.ready(now) {
                break;
            }
            self.pending.take();
            if let Some(stream) = &self.stream {
                stream.consumed();
            }
            self.yuv_uploaded = false;
            self.counts.hidden += 1;
            self.counts.occluded += u64::from(occluded);
            advanced = true;
        }
        Ok(advanced)
    }

    pub fn finished(&mut self, position: Duration) -> Result<Option<bool>> {
        if self.end.is_none() {
            return Ok(None);
        }
        if let Some(now) = self.elapsed(position)
            && let Some(stats) = &self.end
            && self.pending.is_none()
            && self.sound.as_ref().is_none_or(Sound::drained)
            && now >= self.clock.due.saturating_add(self.clock.duration)
        {
            ensure!(stats.frames == self.counts.consumed(), "解码与呈现帧数不符");
            return Ok(Some(stats.partial));
        }
        Ok(None)
    }

    // 每次至多接收两次替代帧。通道为空或 EOF 时继续保留最后一帧。
    // 纹理已经上传只影响软件重试，不应阻止重新检查 PTS。
    fn prepare(&mut self, position: Duration, phase: &'static str) -> Result<Option<i64>> {
        let enter = self.trace.as_deref().map(Trace::enter);
        if self.pending.is_none() {
            self.receive(None)?;
        }
        let (media, audio) = if enter.is_some() {
            let audio = self.sound.as_ref().map(|s| s.control.snapshot());
            let media = match (&mut self.sound, &audio) {
                (Some(sound), Some(clock)) => sound.elapsed_at(position, clock),
                _ => Some(position.as_micros().min(i64::MAX as u128) as i64),
            };
            (media, audio)
        } else {
            (self.elapsed(position), None)
        };
        let now = media.map(|n| self.preview_media(n)).transpose()?;
        if let (Some(trace), Some(enter)) = (&mut self.trace, enter) {
            trace.check(
                phase,
                enter,
                position,
                now,
                audio.as_ref(),
                self.pending.is_some(),
            );
        }
        let Some(mut now) = now else {
            return Ok(None);
        };
        for _ in 0..6 {
            if self.pending.is_none() || !self.clock.late(now) {
                break;
            }
            let old = self.trace.as_ref().map(|_| Expired {
                frame: self.counts.consumed() + 1,
                pts: self.pending.as_ref().and_then(Video::pts_us),
                due: self.clock.due,
                duration: self.clock.duration,
                limit: self.clock.late_limit(),
                slow_wakes: self.clock.slow_wakes,
            });
            if !self.receive(Some(now))? {
                break;
            }
            if let (Some(trace), Some(old)) = (&self.trace, old) {
                trace.replaced(
                    old,
                    self.pending.as_ref().and_then(Video::pts_us),
                    self.clock.due,
                );
            }
            // 第一帧被真实迟到替换后，解码端可能刚交付下一接缝。已修正的同一份
            // 时钟即使推进到新段也必须继续沿用，不能因再次预看而重复扣减。
            if Some(now) == media && self.sound.is_some() {
                now = self.preview_media(now)?;
            }
        }
        Ok(Some(now))
    }

    /// 暂停和隐藏期间没有有效刷新间隔。恢复时重新采集，丢弃之前的慢回调判定。
    pub(super) fn resume_wakes(&mut self) {
        self.clock.last_wake = None;
        self.clock.slow_wakes = 0;
    }

    /// 先看下一帧的 PTS，真正绘制前再次检查最新主时钟。
    pub fn ready(&mut self, position: Duration) -> Result<bool> {
        self.clock.wake(position);
        self.backlogged = false;
        self.due(position, "wake")
    }

    pub(super) fn assist_interval(&self) -> Duration {
        let nominal = self.clock.duration.max(0);
        let period = self
            .clock
            .pair_us
            .map_or(nominal, |pair| nominal.min(pair / 2));
        Duration::from_micros(period as u64)
    }

    // 独立视频定时器不计入 GPUI 的唤醒间隔。
    pub(super) fn assist_due(&mut self, position: Duration) -> Result<bool> {
        self.due(position, "timer")
    }

    /// 复播时一次定时直提刚成功，帧队首可能已经到期。只将一帧移入原有
    /// pending 槽，既不归还解码名额，也不替换尚未提交的画面。
    pub(super) fn resume_successor_due(&mut self, position: Duration) -> Result<bool> {
        if self.pending.is_some() || self.end.is_some() {
            return Ok(false);
        }
        let Some(now) = self.elapsed(position) else {
            return Ok(false);
        };
        if now.saturating_sub(self.clock.due) < self.clock.duration / 2 {
            return Ok(false);
        }
        Ok(self.receive(None)? && now >= self.clock.due)
    }

    pub(super) fn backlogged(&self) -> bool {
        self.backlogged
    }

    /// 复播或直提落后时，只提交确实到期的后继帧。若刚才队列为空，允许取刚到的帧。
    pub(super) fn successor_due(&mut self, position: Duration) -> Result<bool> {
        Ok(self
            .prepare(position, "timer")?
            .is_some_and(|now| self.pending.is_some() && now >= self.clock.due))
    }

    /// DXGI 有配额后调用。即使其间收到第一批新的音频样本，提交前仍要核对完整 PTS。
    pub(super) fn require_due_once(&mut self) {
        self.strict_due = true;
    }

    fn due(&mut self, position: Duration, phase: &'static str) -> Result<bool> {
        let Some(now) = self.prepare(position, phase)? else {
            return Ok(false);
        };
        Ok(if self.pending.is_some() {
            self.backlogged = self.clock.backlogged(now);
            self.clock.ready(now)
        } else {
            self.end.is_some() && now >= self.clock.due.saturating_add(self.clock.duration)
        })
    }

    #[cfg(test)]
    pub fn present(
        &mut self,
        renderer: &mut Renderer,
        area: [u32; 4],
        changed: bool,
        paused: bool,
        position: Duration,
    ) -> Result<Presented> {
        self.present_timed(
            renderer,
            area,
            changed,
            paused,
            position,
            &mut VideoClock::new(None),
        )
    }

    pub fn present_timed(
        &mut self,
        renderer: &mut Renderer,
        area: [u32; 4],
        changed: bool,
        paused: bool,
        position: Duration,
        clock: &mut VideoClock,
    ) -> Result<Presented> {
        // 这里只归入本次提交内的帧准备，调度回调中较早的 ready 不属于本帧合成。
        clock.prepare();
        let strict = std::mem::take(&mut self.strict_due);
        if !paused {
            let phase = if clock.is_direct() {
                "direct"
            } else {
                "compose"
            };
            let Some(now) = self.prepare(position, phase)? else {
                return Ok(Presented::Wait);
            };
            if let Some(frame) = &self.pending
                && self.clock.ready(now)
                && (!strict || now >= self.clock.due)
            {
                if self.counts.simulation == Some(Simulation::DeviceLost)
                    && self.switch_at.is_none()
                    && self.counts.presented >= 30
                {
                    return Err(MediaError {
                        stage: "hardware",
                        kind: "device_lost",
                        native_code: Some(
                            windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED.0,
                        ),
                        description: "模拟 D3D11 设备丢失",
                    }
                    .into());
                }
                let (accepted, size) = match frame {
                    Video::Cpu(cpu) => {
                        let view = (!self.yuv_uploaded || !renderer.has_yuv()).then(|| cpu.view());
                        let result = clock.api("yuv", || renderer.present_yuv(area, view.as_ref()));
                        if let Some(trace) = &mut self.trace {
                            trace.submitted(clock, &result);
                        }
                        self.counts.uploads = renderer.uploads();
                        self.yuv_uploaded = renderer.has_yuv();
                        let v = view.unwrap_or_else(|| cpu.view());
                        (result?, [v.width, v.height])
                    }
                    Video::Gpu(gpu) => {
                        let surface = surface(gpu);
                        let result =
                            clock.api("d3d11", || renderer.present_hardware(area, &surface));
                        if let Some(trace) = &mut self.trace {
                            trace.submitted(clock, &result);
                        }
                        self.counts.gpu = renderer.gpu_stats();
                        (
                            result.map_err(|e| hardware_error(e, "hardware_present"))?,
                            gpu.size(),
                        )
                    }
                };
                if !accepted {
                    return Ok(Presented::Wait);
                }
                self.backlogged = self.clock.backlogged(now);
                self.counts.visible_size = Some(size);
                self.counts.presented_codec = Some(frame.codec_name());
                let pts = frame.pts_us();
                if let Some(pts) = pts {
                    if let Some(sound) = &mut self.sound {
                        sound.submitted(pts);
                    }
                    self.counts.first_presented.get_or_insert(pts);
                    self.counts.last_presented = Some(pts);
                }
                self.counts.tail.rotate_left(1);
                self.counts.tail[2] = pts;
                self.counts.presented += 1;
                self.displayed = match self.pending.take() {
                    Some(Video::Gpu(frame)) => Some(frame),
                    _ => None,
                };
                if let Some(stream) = &self.stream {
                    stream.consumed();
                }
                self.yuv_uploaded = false;
                return Ok(Presented::Video);
            }
            if let Some(partial) = self.finished(position)? {
                return Ok(Presented::Finished { partial });
            }
        }
        if changed {
            if let Some(gpu) = &self.displayed {
                let surface = surface(gpu);
                let result =
                    clock.api("d3d11_redraw", || renderer.present_hardware(area, &surface));
                if let Some(trace) = &mut self.trace {
                    trace.submitted(clock, &result);
                }
                self.counts.gpu = renderer.gpu_stats();
                if result.map_err(|e| hardware_error(e, "hardware_present"))? {
                    return Ok(Presented::Redraw);
                }
            } else if self.counts.presented > 0 && !self.yuv_uploaded && renderer.has_yuv() {
                let result = clock.api("yuv_redraw", || renderer.present_yuv(area, None));
                if let Some(trace) = &mut self.trace {
                    trace.submitted(clock, &result);
                }
                if result? {
                    return Ok(Presented::Redraw);
                }
            }
        }
        Ok(Presented::Wait)
    }
}

#[cfg(test)]
mod tests;
