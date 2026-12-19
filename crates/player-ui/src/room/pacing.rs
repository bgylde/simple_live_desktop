//! 桌面回调慢于源帧率时，在两次 GPUI 绘制间给独立 HWND 视频层有限的提交机会。
//! 到期判断始终由 Playback 按同一个音频时钟执行，定时器不前移 PTS。
use super::*;
use std::sync::Arc;
mod alarm;
use alarm::Alarm;

const MAX_GAP: Duration = Duration::from_millis(68);

#[derive(Debug, PartialEq)]
struct Plan {
    first: Instant,
    second: Option<Instant>,
    recovery: Option<Instant>,
    stride: Duration,
    limit: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wake {
    Scheduled,
    Resume,
    Recovery,
    GateRetry,
    GateFinal,
    WindowGate,
    Backlog,
}

impl Wake {
    fn is_retry(self) -> bool {
        matches!(self, Self::GateRetry | Self::GateFinal)
    }
}

impl Plan {
    // GPUI 检查到到期帧时，DXGI 配额可能被刚完成的直提占用。提前复查一次，
    // 无论成功或失败均保留原来的第一轮；已临近下一次检查则无需再设置计时器。
    fn initial(&self, now: Instant, blocked: bool, backlogged: bool) -> (Instant, Wake) {
        let normal = (self.first, Wake::Scheduled);
        let (ms, wake) = if blocked {
            (3, Wake::WindowGate)
        } else if backlogged {
            (4, Wake::Backlog)
        } else {
            return normal;
        };
        let check = now + Duration::from_millis(ms);
        if check + Duration::from_millis(2) < self.first.min(self.limit) {
            (check, wake)
        } else {
            normal
        }
    }

    // 慢刷新期间，若这次定时直提本身已落后接近一帧，下一帧可能在收包中。
    // 只在两个正常检查之间留一次严格 PTS 检查，不挤占已有的三分点或延长计划。
    fn backlog_check(&self, now: Instant, wake: Wake) -> Option<(Instant, Wake)> {
        if wake != Wake::Scheduled || self.second.is_some() {
            return None;
        }
        let check = now + Duration::from_millis(4);
        (check + Duration::from_millis(2) < self.recovery?.min(self.limit))
            .then_some((check, Wake::Backlog))
    }

    /// 复播仅给已到期的后继帧一次额外机会。保留常规检查和原始截止时间，
    /// 不在直提返回后立即抢占下一次 DXGI 配额。
    fn resume_check(
        &self,
        now: Instant,
        wake: Wake,
        until: &mut Option<Instant>,
        due: impl FnOnce() -> Result<bool>,
    ) -> Result<Option<(Instant, Wake)>> {
        let Some(end) = *until else {
            return Ok(None);
        };
        if wake != Wake::Scheduled {
            return Ok(None);
        }
        let check = now + Duration::from_millis(4);
        let next = self.second.or(self.recovery).unwrap_or(self.limit);
        if check > end || check + Duration::from_millis(2) >= next.min(self.limit) || !due()? {
            return Ok(None);
        }
        *until = None;
        Ok(Some((check, Wake::Resume)))
    }

    fn new(now: Instant, frame: Duration, period: Option<Duration>) -> Self {
        if let Some(period) = period {
            let thirds = period > frame * 17 / 8;
            let stride = period / if thirds { 3 } else { 2 };
            let limit = now + MAX_GAP.min(period * 2);
            return Self {
                first: now + stride,
                second: thirds.then_some(now + stride * 2),
                // 预计下次 GPUI 回调已经迟到才继续。正常回调会覆盖此期限。
                recovery: Some(now + period + frame / 4).filter(|t| *t < limit),
                stride,
                limit,
            };
        }
        // 启动期尚无刷新率样本。16ms 的标称时长也可能对应连续 12/16ms 的帧。
        let stride = frame * 2 / 3;
        Self {
            first: now + stride,
            second: Some(now + stride * 2),
            recovery: None,
            stride,
            limit: now + stride * 3,
        }
    }

    fn after(&mut self, now: Instant, wake: Wake, blocked: bool) -> Option<(Instant, Wake)> {
        if matches!(wake, Wake::WindowGate | Wake::Backlog) && now < self.first {
            return Some((self.first, Wake::Scheduled));
        }
        // 只在视频到期且没有 DXGI 配额时复查。保留原计划，不在 UI 线程等待。
        if blocked && wake == Wake::Scheduled {
            let retry = now + Duration::from_micros(1500);
            let next = self.second.or(self.recovery).unwrap_or(self.limit);
            if retry + Duration::from_millis(1) < next.min(self.limit) {
                return Some((retry, Wake::GateRetry));
            }
        }
        // 稳态下第一次复查仍未取得配额，距下次检查超过 8 ms 才加最后一次。
        // 不延长原截止时间，启动期、恢复唤醒和最后一次复查均不会继续派发。
        if blocked
            && wake == Wake::GateRetry
            && self.second.is_none()
            && self.recovery.is_some_and(|t| {
                t.min(self.limit).saturating_duration_since(now) > Duration::from_millis(8)
            })
        {
            return Some((now + Duration::from_millis(3), Wake::GateFinal));
        }
        self.next(now).map(|(due, recovery)| {
            (
                due,
                if recovery {
                    Wake::Recovery
                } else {
                    Wake::Scheduled
                },
            )
        })
    }

    fn next(&mut self, now: Instant) -> Option<(Instant, bool)> {
        if let Some(due) = self.second.take().filter(|t| *t > now) {
            return Some((due, false));
        }
        while let Some(due) = self.recovery.take() {
            self.recovery = Some(due + self.stride).filter(|t| *t < self.limit);
            if due > now {
                return Some((due, true));
            }
        }
        None
    }
}

#[derive(Default)]
pub(super) struct Pacing {
    last: Option<Instant>,
    previous: Option<Duration>,
    timer: Option<gpui::Task<()>>,
    waiter: Option<Arc<Alarm>>,
    last_plan: Option<Instant>,
    resume_until: Option<Instant>,
    disabled: bool,
}

impl Pacing {
    pub fn new() -> Self {
        Self {
            disabled: std::env::var_os("SIMPLE_LIVE_DESKTOP_DISABLE_VIDEO_ASSIST")
                .is_some_and(|v| v == "1"),
            ..Self::default()
        }
    }

    pub fn reset(&mut self) {
        self.last = None;
        self.previous = None;
        self.last_plan = None;
        self.resume_until = None;
        self.waiter = None;
        self.timer = None;
    }

    // 首帧和首次回调之间还没有刷新周期样本，高帧率源先按自身周期唤醒两次。
    // 此后须连续两次慢回调，排除偶发尖峰。不追补已错过的唤醒。
    fn deadlines(&mut self, now: Instant, frame: Duration) -> Option<Plan> {
        self.timer = None;
        if self.resume_until.is_some_and(|until| now >= until) {
            self.resume_until = None;
        }
        if self.disabled {
            return None;
        }
        let gap = self
            .last
            .replace(now)
            .map(|last| now.saturating_duration_since(last));
        let previous = std::mem::replace(&mut self.previous, gap);
        let (Some(gap), Some(previous)) = (gap, previous) else {
            return (Duration::from_millis(8)..=Duration::from_millis(19))
                .contains(&frame)
                .then(|| Plan::new(now, frame, None));
        };
        let floor = frame + frame / 4;
        if frame < Duration::from_millis(8)
            || gap.min(previous) < floor
            || gap.max(previous) > MAX_GAP
        {
            return None;
        }
        let period = gap.min(previous);
        Some(Plan::new(now, frame, Some(period)))
    }
}

impl Room {
    pub(super) fn arm_resume_assist(&mut self, w: &Window, cx: &Context<Self>) {
        // Timeline 重新采集三次间隔的短窗口。主动复播才开启，普通播放和隐藏恢复沿用原计划。
        self.pacing.resume_until = Some(Instant::now() + MAX_GAP * 3);
        self.arm_video_assist(w, cx);
    }

    pub(super) fn arm_video_assist(&mut self, w: &Window, cx: &Context<Self>) {
        self.arm_frame_assist(w, cx, false, false);
    }

    pub(super) fn arm_frame_assist(
        &mut self,
        w: &Window,
        cx: &Context<Self>,
        due: bool,
        blocked: bool,
    ) {
        if self.session.state() != State::Playing
            || !self.visible
            || self.closing
            || self.occluded()
        {
            self.pacing.reset();
            return;
        }
        let Some(local) = &self.local else {
            self.pacing.reset();
            return;
        };
        let start = Instant::now();
        let Some(mut plan) = self.pacing.deadlines(start, local.assist_interval()) else {
            // 刷新率在阈值附近抖动时，复用已经在内核等待的线程，空闲一秒后释放。
            if self
                .pacing
                .last_plan
                .is_some_and(|t| start.duration_since(t) >= Duration::from_secs(1))
            {
                self.pacing.waiter = None;
                self.pacing.last_plan = None;
            }
            return;
        };
        self.pacing.last_plan = Some(start);
        if self.pacing.waiter.is_none() {
            self.pacing.waiter = Alarm::start();
        }
        let Some(waiter) = self.pacing.waiter.clone() else {
            self.activity.timer_unavailable += 1;
            self.pacing.disabled = true;
            return;
        };
        let (mut deadline, mut wake) =
            plan.initial(Instant::now(), blocked, due && local.backlogged());
        // GPUI 的检查与后续定时直提共用一次追赶预算。
        let mut check_lag = wake == Wake::Scheduled;
        let Some(mut alarm) = waiter.schedule(deadline) else {
            self.activity.timer_unavailable += 1;
            return;
        };
        let generation = self.session.generation();
        self.pacing.timer = Some(cx.spawn_in(w, async move |view, cx| {
            while let Ok(fired) = alarm.await {
                let mut active = false;
                let mut blocked = false;
                let mut extra_check = None;
                let _ = cx.update(|window, cx| {
                    let _ = view.update(cx, |room, cx| {
                        if room.pacing.last != Some(start)
                            || room.session.generation() != generation
                            || room.closing
                            || room.session.state() != State::Playing
                            || !window.is_visible()
                            || room.occluded()
                            || room.capture_mode.is_some()
                            || room.dragging
                        {
                            return;
                        }
                        let Some(layout) = room.last_layout.filter(|l| *l == room.layout(window))
                        else {
                            return;
                        };
                        active = true;
                        let a = &mut room.activity;
                        a.timer_recovery += u64::from(wake == Wake::Recovery);
                        a.timer_gate_retries += u64::from(wake.is_retry());
                        a.wake_gate_checks += u64::from(wake == Wake::WindowGate);
                        a.backlog_checks += u64::from(wake == Wake::Backlog);
                        a.timer_wake_max = a
                            .timer_wake_max
                            .max(fired.saturating_duration_since(deadline));
                        a.timer_dispatch_max = a.timer_dispatch_max.max(fired.elapsed());
                        let before = room.submitted;
                        match room.assist_video(layout, window, cx, wake) {
                            Ok(deferred) => blocked = deferred,
                            Err(error) => {
                                active = false;
                                room.fail(error, window, cx);
                            }
                        }
                        if wake.is_retry() {
                            room.activity.timer_gate_submitted +=
                                room.submitted.saturating_sub(before);
                        }
                        if wake == Wake::WindowGate {
                            room.activity.wake_gate_submitted +=
                                room.submitted.saturating_sub(before);
                        }
                        if wake == Wake::Backlog {
                            room.activity.backlog_submitted +=
                                room.submitted.saturating_sub(before);
                        }
                        if active
                            && room.submitted > before
                            && let Some(local) = &mut room.local
                        {
                            if check_lag && local.backlogged() {
                                extra_check = plan.backlog_check(Instant::now(), wake);
                                check_lag = extra_check.is_none();
                            } else if room.pacing.resume_until.is_some() {
                                match plan.resume_check(
                                    Instant::now(),
                                    wake,
                                    &mut room.pacing.resume_until,
                                    || local.resume_successor_due(room.session.position()),
                                ) {
                                    Ok(check) => extra_check = check,
                                    Err(error) => {
                                        active = false;
                                        room.fail(error, window, cx);
                                    }
                                }
                            }
                        }
                    });
                });
                if !active {
                    break;
                }
                let Some((when, next_wake)) =
                    extra_check.or_else(|| plan.after(Instant::now(), wake, blocked))
                else {
                    break;
                };
                let Some(rx) = waiter.schedule(when) else {
                    let _ = view.update(cx, |room, _| room.activity.timer_unavailable += 1);
                    break;
                };
                deadline = when;
                wake = next_wake;
                alarm = rx;
            }
        }));
    }

    /// 仅当视频已到期且交换链暂时无法接收时返回 true。
    fn assist_video(
        &mut self,
        layout: Layout,
        window: &Window,
        cx: &mut Context<Self>,
        wake: Wake,
    ) -> Result<bool> {
        let Some(local) = &mut self.local else {
            return Ok(false);
        };
        self.activity.timer_wakes += 1;
        let strict = matches!(wake, Wake::Resume | Wake::Backlog);
        let due = if strict {
            local.successor_due(self.session.position())?
        } else {
            local.assist_due(self.session.position())?
        };
        if !due {
            return Ok(false);
        }
        if !self.renderer.as_mut().is_some_and(Renderer::frame_ready) {
            self.activity.timer_deferred += 1;
            return Ok(true);
        }
        if strict {
            local.require_due_once();
        }
        let before = self.submitted;
        self.submit_video_layer(layout, window, cx)?;
        self.activity.timer_submitted += self.submitted.saturating_sub(before);
        if self.session.state() != State::Playing {
            cx.notify();
        }
        Ok(false)
    }

    pub(super) fn submit_video_layer(
        &mut self,
        layout: Layout,
        window: &Window,
        cx: &Context<Self>,
    ) -> Result<()> {
        let mut clock = perf::VideoClock::direct(self.metrics.is_some().then(Instant::now));
        let before = self.submitted;
        let result = self.present_local(layout, false, window, cx, &mut clock);
        self.watch_after_present(window, cx);
        self.activity.direct_submitted += self.submitted.saturating_sub(before);
        if self.metrics.is_some() {
            self.perf.video_only(clock.finish());
        }
        result
    }
}

#[cfg(test)]
mod tests;
