//! 桥接 AAC 与 WASAPI。音频以原始媒体微秒为基准，视频调度用相对于首帧的时间。
use super::worker::Workers;
use anyhow::Result;
use player_audio::{Control, SegmentChange, Snapshot, State};
use player_ffmpeg::{AudioFormat, LocalAudio};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub(super) enum Input {
    Local(LocalAudio),
    Live(player_ffmpeg::live::Audio),
}

pub(super) struct Sound {
    pub control: Control,
    origin: Option<Origin>,
    tail: Option<SilentClock>,
    live: bool,
    skew: Skew,
}

#[derive(Clone, Copy)]
pub(super) struct VideoChange {
    pub end: i64,
    pub start: i64,
    pub compressed: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Origin {
    video: i64,
    at_arm: i64,
    correction: i64,
    used: u64,
    pending: Option<VideoChange>,
    observed: SegmentChange,
}

impl Origin {
    pub(super) fn new(video: i64, clock: &Snapshot) -> Self {
        Self {
            video,
            at_arm: clock.discontinuity_us,
            correction: 0,
            used: clock.last_change.serial,
            pending: None,
            observed: clock.last_change,
        }
    }

    pub(super) fn video_frame(&mut self, pts: Option<i64>, change: Option<VideoChange>) {
        if change.is_some()
            || self
                .pending
                .is_some_and(|v| pts.is_none_or(|p| p.abs_diff(v.start) > 50_000))
        {
            self.pending = change;
        }
    }

    // 仅用输入 PTS 和已实际 Start 的音频段确认，不根据当前迟到量拟合。
    // 两侧各给一个 30fps 视频帧或常见 AAC 帧的交错余量。音频独自乱序、
    // 反向、短促抖动和旧代记录都不得挪动视频基准。
    fn adjustment(&self, v: VideoChange) -> Option<i64> {
        let a = self.observed;
        let video = v.start.saturating_sub(v.end);
        let audio = a.start_us.saturating_sub(a.end_us);
        if a.serial <= self.used
            || video.signum() != audio.signum()
            || audio.unsigned_abs() < 50_000
            || video.unsigned_abs() < 50_000
            || a.start_us.abs_diff(v.start) > 40_000
            || a.end_us.abs_diff(v.end) > 40_000
            || video.abs_diff(audio) > 40_000
        {
            return None;
        }
        let skipped = if v.compressed { video } else { 0 };
        Some(skipped.saturating_sub(a.accounted_us()))
    }

    pub(super) fn align(&mut self, clock: &Snapshot) -> i64 {
        self.observed = clock.last_change;
        if let Some(v) = self.pending
            && let Some(delta) = self.adjustment(v)
        {
            self.correction = self.correction.saturating_add(delta);
            self.used = self.observed.serial;
            self.pending = None;
        }
        self.at(clock)
    }

    // 视频调度按连续段推进。移动原点使设备原始读数和无声回写游标始终
    // 保留各自的媒体时间。视频回退重开前的间断已经包含在新的首帧 PTS 中。
    pub(super) fn at(&self, clock: &Snapshot) -> i64 {
        self.video
            .saturating_add(clock.discontinuity_us.saturating_sub(self.at_arm))
            .saturating_add(self.correction)
    }
}

// 播放位置在 Buffering 不推进。直播暂停会退役当前代，故无声直播按独立单调时间走。
// 本地暂停保留当前音轨，仍使用可暂停的会话位置。
struct SilentClock {
    outages: u32,
    origin: i64,
    anchor: i64,
    wall: Duration,
    since: Instant,
}

impl SilentClock {
    fn advance(
        tail: &mut Option<Self>,
        live: bool,
        origin: i64,
        wall: Duration,
        clock: &Snapshot,
        now: Instant,
    ) -> i64 {
        if tail
            .as_ref()
            .is_some_and(|v| v.outages != clock.outages || v.origin != origin)
        {
            *tail = None;
        }
        let entry = tail.get_or_insert_with(|| Self {
            outages: clock.outages,
            origin,
            anchor: clock
                .us
                .map_or_else(|| micros(wall), |us| us.saturating_sub(origin).max(0)),
            wall,
            since: now,
        });
        let delta = if live {
            now.saturating_duration_since(entry.since)
        } else {
            wall.saturating_sub(entry.wall)
        };
        entry.anchor.saturating_add(micros(delta))
    }
}

fn micros(t: Duration) -> i64 {
    t.as_micros().min(i64::MAX as u128) as i64
}

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct SyncStats {
    pub samples: u64,
    pub last: i64,
    pub p50: Option<i64>,
    pub p95: Option<i64>,
    pub max: i64,
    pub drift: i64,
}

// 100 µs 一档，上界 1 s。溢出仍记录最大值，不在热路径分配或逐帧写日志。
#[derive(Default)]
struct Skew {
    bins: Vec<u32>,
    first: i64,
    stats: SyncStats,
}

impl Skew {
    fn enable(&mut self) {
        if self.bins.is_empty() {
            self.bins = vec![0; 10002];
        }
    }

    // 只有指标输出需要提交后再读取一次声卡时钟。播放调度仍独立读取主时钟。
    fn submitted(&mut self, video: i64, snapshot: impl FnOnce() -> Snapshot) {
        if self.bins.is_empty() {
            return;
        }
        let audio = snapshot();
        if audio.state == State::Playing
            && let Some(at) = audio.media_us()
        {
            self.record(video.saturating_sub(at));
        }
    }

    fn record(&mut self, delta: i64) {
        let abs = delta.saturating_abs();
        if self.stats.samples == 0 {
            self.first = delta;
        }
        self.stats.samples += 1;
        self.stats.last = delta;
        self.stats.max = self.stats.max.max(abs);
        self.stats.drift = delta.saturating_sub(self.first);
        let bin = (abs.saturating_add(99) / 100).min(10001) as usize;
        self.bins[bin] = self.bins[bin].saturating_add(1);
    }
    fn snapshot(&self) -> SyncStats {
        let mut stats = self.stats;
        if stats.samples == 0 {
            return stats;
        }
        let mut count = 0u64;
        for (i, &n) in self.bins.iter().take(10001).enumerate() {
            count += u64::from(n);
            let us = (i * 100) as i64;
            if count * 2 >= stats.samples {
                stats.p50.get_or_insert(us);
            }
            if count * 100 >= stats.samples * 95 {
                stats.p95 = Some(us);
                break;
            }
        }
        stats
    }
}

impl Sound {
    pub(super) fn near_change(&self, end: i64) -> bool {
        self.origin.as_ref().is_some_and(|o| {
            o.observed.serial > o.used && o.observed.end_us.abs_diff(end) <= 40_000
        })
    }

    pub(super) fn video_frame(&mut self, pts: Option<i64>, change: Option<VideoChange>) {
        if let Some(origin) = self.origin.as_mut() {
            origin.video_frame(pts, change);
        }
    }

    pub(super) fn preview_change(&self, change: VideoChange) -> i64 {
        self.origin
            .as_ref()
            .and_then(|origin| origin.adjustment(change))
            .unwrap_or(0)
    }

    pub(super) fn start(input: Input, workers: &Workers, volume: f32, muted: bool) -> Result<Self> {
        Self::start_with_output(input, workers, volume, muted, Arc::default())
    }

    pub(super) fn start_with_output(
        input: Input,
        workers: &Workers,
        volume: f32,
        muted: bool,
        output: Arc<player_audio::OutputPreference>,
    ) -> Result<Self> {
        let live = matches!(input, Input::Live(_));
        let input = Arc::new(input);
        let idle = input.clone();
        let (control, handle) = player_audio::spawn_recoverable(
            output,
            move || {
                if let Input::Live(audio) = idle.as_ref() {
                    audio.suspend()?;
                }
                Ok(())
            },
            move |sink, stop| {
                let f = sink.format();
                let format = AudioFormat {
                    rate: f.rate,
                    channels: f.channels,
                    mask: f.mask,
                };
                let decoded = match input.as_ref() {
                    Input::Local(audio) => {
                        let at = sink.take_resume_us();
                        audio.decode(format, at, stop, |block| {
                            sink.push(block.pts_us, block.samples)
                        })
                    }
                    Input::Live(audio) => audio.decode(format, stop, |block| {
                        sink.push_live(block.pts_us, block.samples)
                    }),
                };
                match decoded {
                    Ok(stats) => {
                        println!("audio_decode={stats:?}");
                        Ok(true)
                    }
                    Err(e) if e.kind == "no_audio" => Ok(false),
                    Err(e) => Err(e.into()),
                }
            },
        )?;
        workers.audio(handle);
        control.volume(volume, muted);
        Ok(Self {
            control,
            origin: None,
            tail: None,
            live,
            skew: Skew::default(),
        })
    }

    pub fn snapshot(&self) -> (Snapshot, SyncStats) {
        (self.control.snapshot(), self.skew.snapshot())
    }

    pub fn switch_video(&mut self) {
        self.control.pause(true);
        self.origin = None;
        self.tail = None;
    }

    pub fn arm(&mut self, first: Option<i64>) {
        if self.origin.is_none() {
            let pts = first.unwrap_or(0);
            self.origin = Some(Origin::new(pts, &self.control.snapshot()));
            self.control.video_ready(pts);
            self.control.pause(false);
        }
    }

    pub fn enable_sync_metrics(&mut self) {
        self.skew.enable();
    }

    pub fn submitted(&mut self, video: i64) {
        self.skew.submitted(video, || self.control.snapshot());
    }

    // 设备重建冻结的是音频时钟。此时没有新画面不能据此推断直播网络欠载。
    pub fn can_underflow(&self) -> bool {
        self.control.snapshot().state == State::Playing
    }

    pub fn drained(&self) -> bool {
        matches!(
            self.control.snapshot().state,
            State::Ended | State::NoTrack | State::Unavailable | State::Failed
        )
    }

    /// 音轨先结束时，从最后一个有效样本无缝转为可暂停的单调时钟。
    pub fn elapsed(&mut self, wall: Duration) -> Option<i64> {
        self.origin?;
        let clock = self.control.snapshot();
        self.elapsed_at(wall, &clock)
    }

    // 调度和迟到诊断必须读取同一次设备快照。这里不能再取一次音频锁。
    pub(super) fn elapsed_at(&mut self, wall: Duration, clock: &Snapshot) -> Option<i64> {
        let origin = self.origin.as_mut()?.align(clock);
        let follow_video = self.live && clock.waiting_first_pcm();
        match clock.state {
            State::Starting | State::Paused => None,
            State::Rebuilding if !follow_video => None,
            State::Playing => {
                self.tail = None;
                clock.media_us().map(|us| us.saturating_sub(origin))
            }
            _ => {
                let elapsed = SilentClock::advance(
                    &mut self.tail,
                    self.live,
                    origin,
                    wall,
                    clock,
                    Instant::now(),
                );
                if clock.waiting_endpoint || follow_video {
                    self.control.silent_position(origin.saturating_add(elapsed));
                }
                Some(elapsed)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unmeasured_video_does_not_lock_the_audio_snapshot_after_present() {
        let mut skew = Skew::default();
        skew.submitted(7, || panic!("未启用指标时不应二次读时钟"));
        assert_eq!(skew.bins.capacity(), 0);
        assert_eq!(skew.snapshot().samples, 0);
        skew.enable();
        let mut reads = 0;
        skew.submitted(8, || {
            reads += 1;
            Snapshot::default()
        });
        assert_eq!(reads, 1);
        assert_eq!(skew.snapshot().samples, 0);
        skew.record(540);
        skew.enable();
        assert_eq!(skew.snapshot().p95, Some(600));
    }

    #[test]
    fn live_without_a_device_escapes_buffering_even_before_the_next_video_frame() {
        use player_core::{Command, DecoderMode, Session, Signal, Source, State as Phase};
        for signal in [Signal::Presented, Signal::HiddenFrame] {
            let mut session = Session::default();
            session
                .send(Command::Open(Source::Live, DecoderMode::Auto))
                .unwrap();
            let generation = session.generation();
            session.report(generation, Signal::Tracks).unwrap();
            session.report(generation, signal).unwrap();
            session.report(generation, Signal::Underflow).unwrap();
            let wall = session.position();
            let start = Instant::now();
            let mut tail = None;
            let mut clock = Snapshot::default();
            clock.us = Some(1_060_680);
            clock.state = State::Unavailable;
            clock.outages = 1;
            let mut sample = |ms| {
                SilentClock::advance(
                    &mut tail,
                    true,
                    1_000_000,
                    session.position(),
                    &clock,
                    start + Duration::from_millis(ms),
                )
            };
            assert_eq!(sample(0), 60_680);
            assert_eq!(sample(16), 76_680);
            assert_eq!(session.state(), Phase::Buffering);
            assert_eq!(session.position(), wall);
            session.report(generation, signal).unwrap();
            assert_eq!(session.state(), Phase::Playing);
            let player_core::EventKind::Stats(stats) = session.stats_event().kind else {
                unreachable!()
            };
            assert_eq!(
                stats.presented,
                if signal == Signal::Presented { 2 } else { 0 }
            );
        }
    }

    #[test]
    fn silent_local_pause_and_repeated_outages_do_not_use_stale_anchors() {
        let mut clock = Snapshot::default();
        clock.state = State::Unavailable;
        clock.outages = 1;
        let mut tail = None;
        let now = Instant::now();
        let wall = Duration::from_millis(120);
        let later = now + Duration::from_secs(2);
        assert_eq!(
            SilentClock::advance(&mut tail, false, 0, wall, &clock, now),
            120_000
        );
        assert_eq!(
            SilentClock::advance(&mut tail, false, 0, wall, &clock, later),
            120_000
        );
        assert_eq!(
            SilentClock::advance(
                &mut tail,
                false,
                0,
                wall + Duration::from_millis(8),
                &clock,
                later
            ),
            128_000
        );
        clock.us = Some(600_200);
        clock.outages = 2;
        assert_eq!(
            SilentClock::advance(&mut tail, false, 200, wall, &clock, later),
            600_000
        );
    }

    #[test]
    fn isolated_reorders_old_markers_and_far_apart_boundaries_never_move_the_origin() {
        let mut audio = Snapshot::default();
        let mut origin = Origin::new(0, &audio);
        let change = VideoChange {
            end: 4_000_000,
            start: 3_600_000,
            compressed: true,
        };
        for (end_us, start_us) in [
            (4_000_000, 3_980_000),
            (4_000_000, 4_400_000),
            (3_900_000, 3_500_000),
        ] {
            audio.last_change = SegmentChange {
                serial: audio.last_change.serial + 1,
                end_us,
                start_us,
            };
            origin.video_frame(Some(change.start), Some(change));
            assert_eq!(origin.align(&audio), 0);
        }
        origin.video_frame(Some(3_680_000), None);
        audio.last_change = SegmentChange {
            serial: 4,
            end_us: change.end,
            start_us: change.start,
        };
        assert_eq!(origin.align(&audio), 0);
        let mut fallback = Origin::new(3_600_000, &audio);
        fallback.video_frame(Some(change.start), Some(change));
        assert_eq!(fallback.align(&audio), 3_600_000);
        assert_eq!(origin.adjustment(change), Some(-400_000));
        origin.video_frame(Some(change.start), Some(change));
        assert_eq!(origin.align(&audio), -400_000);
        assert_eq!(origin.adjustment(change), None);
    }

    #[test]
    fn silent_cursor_after_backward_jump_remains_in_raw_time_during_pause_and_reopen() {
        let mut audio = Snapshot::default();
        let origin = Origin::new(3_000_000, &audio);
        let mut tail = None;
        let now = Instant::now();
        audio.state = State::Unavailable;
        audio.us = Some(10_000);
        audio.discontinuity_us = -5_000_000;
        let base = origin.at(&audio);
        let wall = Duration::from_secs(3);
        let mut sample =
            |advance| SilentClock::advance(&mut tail, false, base, wall + advance, &audio, now);
        assert_eq!(sample(Duration::ZERO), 2_010_000);
        assert_eq!(base + sample(Duration::ZERO), 10_000);
        assert_eq!(base + sample(Duration::from_millis(10)), 20_000);
    }

    #[test]
    fn signed_drift_absolute_percentiles_and_outlier() {
        let mut s = Skew {
            bins: vec![0; 10002],
            ..Default::default()
        };
        assert_eq!(s.snapshot().p95, None);
        for _ in 0..95 {
            s.record(-213);
        }
        for _ in 0..4 {
            s.record(4000);
        }
        s.record(1_111_999);
        let v = s.snapshot();
        assert_eq!(
            (v.samples, v.p50, v.p95, v.max, v.drift),
            (100, Some(300), Some(300), 1_111_999, 1_112_212)
        );
    }
}
