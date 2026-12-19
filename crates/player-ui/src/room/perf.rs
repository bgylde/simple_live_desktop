//! UI 线程仅更新固定长度直方图。每秒导出近似上界，既不排队逐帧事件也不阻塞 GPU。
//! 从 Room::render 进入到最后一个画布 paint，含视频 Present、排版和场景构建。
//! GPUI 后续平台提交、DWM 合成与物理显示延迟不在此范围内。
use gpui::{Canvas, Styled, canvas, px};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

use super::danmaku::{Monitor, Paint};
pub(super) mod lateness;

/// 同一帧的多个刷新请求会合并。优先标记到期视频，其次为弹幕、操作和指针。
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Cause {
    #[default]
    Other,
    Pointer,
    Action,
    Overlay,
    Video,
}

impl Cause {
    pub fn label(self) -> &'static str {
        match self {
            Self::Other => "other",
            Self::Pointer => "pointer",
            Self::Action => "action",
            Self::Overlay => "overlay_due",
            Self::Video => "video_due",
        }
    }
}

// 所有分项取同一次最慢首帧，不能把多个会话各自的峰值相加。
#[derive(Clone, Copy)]
pub(super) struct FirstSubmit {
    pub setup: Duration,
    pub assist: Duration,
    pub power_ns: u64,
    pub output_ns: u64,
}

fn nanos(span: Duration) -> u64 {
    span.as_nanos().min(u64::MAX as u128) as u64
}

impl FirstSubmit {
    pub fn events(self) -> Duration {
        Duration::from_nanos(self.power_ns.saturating_add(self.output_ns))
    }
}

// 在 x64 上四个单次耗时各节省 8 B，为四个唤醒计数器留出空间。
// 纳秒上限超过 584 年，导出时仍按 Duration 转换单位。
#[derive(Default, Clone, Copy)]
pub(super) struct PeakDuration(u64);

impl PeakDuration {
    pub fn max(self, candidate: Duration) -> Self {
        Self(self.0.max(nanos(candidate)))
    }

    pub fn duration(self) -> Duration {
        Duration::from_nanos(self.0)
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Activity {
    pub pending: Cause,
    pub moves: u64,
    pub exits: u64,
    pub hovered_renders: u64,
    pub direct_submitted: u64,
    pub idle_overlay_submitted: u64,
    pub timer_wakes: u64,
    pub timer_deferred: u64,
    pub timer_gate_retries: u64,
    pub timer_gate_submitted: u64,
    pub wake_gate_checks: u64,
    pub wake_gate_submitted: u64,
    pub backlog_checks: u64,
    pub backlog_submitted: u64,
    pub timer_submitted: u64,
    pub timer_recovery: u64,
    pub timer_unavailable: u64,
    pub timer_wake_max: PeakDuration,
    pub timer_dispatch_max: PeakDuration,
    pub local_max: PeakDuration,
    pub state_max: PeakDuration,
    pub first_submit: Option<FirstSubmit>,
    pub redraws: u64,
    pub paid_snapshot: Option<&'static str>,
    pub mute_changes: u64,
    pub mute_source: Option<&'static str>,
}

impl Activity {
    pub fn record_first(
        &mut self,
        begin: Instant,
        setup: Instant,
        armed: Instant,
        events_start: Instant,
        done: Instant,
    ) {
        if self
            .first_submit
            .is_none_or(|p| done - begin > p.setup + p.assist + p.events())
        {
            self.first_submit = Some(FirstSubmit {
                setup: setup - begin,
                assist: armed - setup,
                power_ns: nanos(events_start - armed),
                output_ns: nanos(done - events_start),
            });
        }
    }

    pub fn request(&mut self, cause: Cause) {
        self.pending = self.pending.max(cause);
    }

    pub fn motion(&mut self, reveal: bool, moved_splitter: bool) -> bool {
        self.moves += 1;
        if reveal || moved_splitter {
            self.redraws += 1;
            self.request(Cause::Pointer);
            true
        } else {
            false
        }
    }
}

/// 单次完整合成中的视频部分，或单次静态覆盖层直提。阶段互斥。
/// api 是 Renderer::present* 调用耗时，包含驱动调用，不能当作纯 GPU 时间。
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct VideoTimes {
    pub total: Duration,
    pub prepare: Duration,
    pub api: Duration,
    // 两个纳秒数共用原先一个 Duration 的空间，未测量时不扩大逐帧时钟。
    pub local_state_ns: u64,
    pub session_state_ns: u64,
    pub path: Option<&'static str>,
}

impl VideoTimes {
    pub fn state(self) -> Duration {
        Duration::from_nanos(self.local_state_ns.saturating_add(self.session_state_ns))
    }

    pub fn state_parts_ms(self) -> Option<[f64; 2]> {
        // 图案没有本地视频会话的交接点，保留原状态合计但不推断分项。
        match self.path {
            None | Some("pattern") => None,
            Some(_) => Some([self.local_state_ns, self.session_state_ns].map(|ns| ns as f64 / 1e6)),
        }
    }

    pub fn other(self) -> Duration {
        self.total
            .saturating_sub(self.prepare + self.api + self.state())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Other,
    Prepare,
    Api,
    State,
    Session,
}

/// 每次提交独立创建，未启用采样时不读时钟。前一阶段的终点就是下一阶段的起点。
pub(super) struct VideoClock {
    last: Option<Instant>,
    direct: bool,
    phase: Phase,
    times: VideoTimes,
}

impl VideoClock {
    pub fn new(start: Option<Instant>) -> Self {
        Self {
            last: start,
            direct: false,
            phase: Phase::Other,
            times: VideoTimes::default(),
        }
    }

    pub fn direct(start: Option<Instant>) -> Self {
        Self {
            direct: true,
            ..Self::new(start)
        }
    }

    pub fn is_direct(&self) -> bool {
        self.direct
    }

    fn mark(&mut self, next: Phase) {
        if self.last.is_some() {
            self.advance(next, Instant::now());
        }
    }

    fn advance(&mut self, next: Phase, now: Instant) {
        if let Some(previous) = self.last.replace(now) {
            let span = now.saturating_duration_since(previous);
            self.times.total += span;
            match self.phase {
                Phase::Prepare => self.times.prepare += span,
                Phase::Api => self.times.api += span,
                Phase::State | Phase::Session => {
                    let part = if self.phase == Phase::State {
                        &mut self.times.local_state_ns
                    } else {
                        &mut self.times.session_state_ns
                    };
                    *part = part.saturating_add(nanos(span));
                }
                Phase::Other => {}
            }
        }
        self.phase = next;
    }

    pub fn prepare(&mut self) {
        self.mark(Phase::Prepare);
    }

    pub fn api<T>(&mut self, path: &'static str, submit: impl FnOnce() -> T) -> T {
        if self.last.is_none() {
            return submit();
        }
        self.times.path = Some(path);
        self.mark(Phase::Api);
        let result = submit();
        // 包括未被接受和出错的调用，先结束计时再交由调用者处理结果。
        self.mark(Phase::State);
        result
    }

    pub fn end_prepare(&mut self) {
        // local.present_timed 已返回。没有调用 API 时保持原有等待路径分类。
        match self.phase {
            Phase::Prepare => self.other(),
            Phase::State => self.mark(Phase::Session),
            _ => {}
        }
    }

    pub fn other(&mut self) {
        self.mark(Phase::Other);
    }

    pub fn finish(mut self) -> VideoTimes {
        self.other();
        self.times
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Attribution {
    pub video: u64,
    pub overlay: u64,
    pub pointer: u64,
    pub action: u64,
    pub other: u64,
    pub peak_frame: u64,
    pub peak_cause: Cause,
    pub peak_video: VideoTimes,
    pub peak_ui: Duration,
    pub peak_comments: Option<Paint>,
    pub direct_peak_frame: u64,
    pub direct_peak: VideoTimes,
}

const BIN_US: u64 = 50;
const BINS: usize = 2001;

#[derive(Clone, Copy, Default)]
pub(super) struct Times {
    pub attribution: Attribution,
    pub frames: u64,
    pub p50: Option<f64>,
    pub p95: Option<f64>,
    pub p99: Option<f64>,
    pub max: Option<f64>,
    pub steady_frames: u64,
    pub steady_p95: Option<f64>,
    pub steady_p99: Option<f64>,
    pub over_budget: u64,
    pub video_max_ms: Option<f64>,
    pub ui_max_ms: Option<f64>,
    pub video_spikes: u64,
    pub ui_spikes: u64,
    pub video_only_frames: u64,
    pub video_only_p95_ms: Option<f64>,
    pub video_only_p99_ms: Option<f64>,
    pub video_only_max_ms: Option<f64>,
    pub video_only_over_budget: u64,
}

struct Distribution {
    bins: Box<[u64]>,
    count: u64,
    maximum: u64,
    over_budget: u64,
}

impl Default for Distribution {
    fn default() -> Self {
        Self {
            bins: vec![0; BINS].into_boxed_slice(),
            count: 0,
            maximum: 0,
            over_budget: 0,
        }
    }
}

impl Distribution {
    fn record(&mut self, elapsed: Duration) {
        // 向上取整，耗时超过 100ms 的尾部不以 100ms 截断冒充达标。
        let us = elapsed.as_nanos().div_ceil(1000).min(u64::MAX as u128) as u64;
        let bin = us.div_ceil(BIN_US).min((BINS - 1) as u64) as usize;
        self.bins[bin] += 1;
        self.count += 1;
        self.maximum = self.maximum.max(us);
        self.over_budget += u64::from(us > 16_700);
    }

    fn quantile(&self, percentile: u64) -> Option<f64> {
        if self.count == 0 {
            return None;
        }
        let mut remaining = (self.count * percentile).div_ceil(100);
        for (i, &n) in self.bins.iter().enumerate() {
            if n >= remaining {
                let upper = if i + 1 == BINS {
                    self.maximum
                } else {
                    (i as u64 * BIN_US).min(self.maximum)
                };
                return Some(upper as f64 / 1000.);
            }
            remaining -= n;
        }
        None
    }
}

#[derive(Default)]
struct State {
    late: lateness::Batch,
    attribution: Attribution,
    all: Distribution,
    steady: Distribution,
    video_only: Distribution,
    video_max: Duration,
    ui_max: Duration,
    video_spikes: u64,
    ui_spikes: u64,
}

impl State {
    fn record(
        &mut self,
        work: Duration,
        elapsed: Duration,
        video: VideoTimes,
        cause: Cause,
        comments: Option<Paint>,
    ) {
        let a = &mut self.attribution;
        match cause {
            Cause::Video => a.video += 1,
            Cause::Overlay => a.overlay += 1,
            Cause::Pointer => a.pointer += 1,
            Cause::Action => a.action += 1,
            Cause::Other => a.other += 1,
        }
        if a.peak_frame == 0 || work > a.peak_video.total + a.peak_ui {
            a.peak_frame = self.all.count + 1;
            a.peak_video = video;
            a.peak_ui = work.saturating_sub(video.total);
            a.peak_cause = cause;
            a.peak_comments = comments;
        }
        self.all.record(work);
        if elapsed >= Duration::from_secs(60) {
            self.steady.record(work);
        }
        let video = video.total;
        let ui = work.saturating_sub(video);
        self.video_max = self.video_max.max(video);
        self.ui_max = self.ui_max.max(ui);
        if work > Duration::from_micros(16_700) {
            if video >= ui {
                self.video_spikes += 1;
            } else {
                self.ui_spikes += 1;
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct Composition(Option<Rc<RefCell<State>>>);

impl Default for Composition {
    fn default() -> Self {
        Self::new(true)
    }
}

impl Composition {
    // 不采样时连三组直方图都不创建。采样时仍在首帧之前一次性分配。
    pub fn new(enabled: bool) -> Self {
        Self(enabled.then(Rc::default))
    }

    pub fn take_lateness(&self) -> lateness::Batch {
        self.0
            .as_ref()
            .map(|data| std::mem::take(&mut data.borrow_mut().late))
            .unwrap_or_default()
    }

    pub fn finish(
        &self,
        start: Instant,
        elapsed: Duration,
        video: VideoTimes,
        cause: Cause,
        comments: Monitor,
    ) -> Canvas<()> {
        let data = self.0.clone();
        canvas(
            |_, _, _| (),
            move |_, (), _, _| {
                let Some(data) = &data else { return };
                let work = start.elapsed();
                let mut d = data.borrow_mut();
                d.record(work, elapsed, video, cause, comments.measured());
                if d.all.count == 1 {
                    // 仅 --metrics 下发出一次。启动探针另行检查窗口能否响应消息。
                    use std::io::Write;
                    let mut out = std::io::stdout().lock();
                    let _ = writeln!(out, "gpui_first_paint").and_then(|_| out.flush());
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size(px(1.))
    }

    pub fn video_only(&self, video: VideoTimes) {
        let Some(data) = &self.0 else { return };
        let mut d = data.borrow_mut();
        d.video_only.record(video.total);
        if d.video_only.count == 1 || video.total > d.attribution.direct_peak.total {
            d.attribution.direct_peak_frame = d.video_only.count;
            d.attribution.direct_peak = video;
        }
    }

    pub fn snapshot(&self) -> Times {
        let Some(data) = &self.0 else {
            return Times::default();
        };
        let d = data.borrow();
        Times {
            attribution: d.attribution,
            frames: d.all.count,
            p50: d.all.quantile(50),
            p95: d.all.quantile(95),
            p99: d.all.quantile(99),
            max: (d.all.count > 0).then_some(d.all.maximum as f64 / 1000.),
            steady_frames: d.steady.count,
            steady_p95: d.steady.quantile(95),
            steady_p99: d.steady.quantile(99),
            over_budget: d.all.over_budget,
            video_max_ms: (d.all.count > 0).then_some(d.video_max.as_secs_f64() * 1000.),
            ui_max_ms: (d.all.count > 0).then_some(d.ui_max.as_secs_f64() * 1000.),
            video_spikes: d.video_spikes,
            ui_spikes: d.ui_spikes,
            video_only_frames: d.video_only.count,
            video_only_p95_ms: d.video_only.quantile(95),
            video_only_p99_ms: d.video_only.quantile(99),
            video_only_max_ms: d.video_only.quantile(100),
            video_only_over_budget: d.video_only.over_budget,
        }
    }
}

#[cfg(test)]
mod tests;
