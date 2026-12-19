//! 只对实际替换的帧保存事件。采样期间的记录由窗口持有，切换播放代号不会丢失。
use super::{Composition, VideoClock};
use player_audio::Snapshot;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const LIMIT: usize = 128;

fn us(span: Duration) -> u64 {
    span.as_micros().min(u64::MAX as u128) as u64
}

#[derive(Clone, Copy)]
struct Audio {
    state: &'static str,
    sample: Option<i64>,
    position: u64,
    switches: u32,
    underruns: u64,
}

impl From<&Snapshot> for Audio {
    fn from(s: &Snapshot) -> Self {
        Self {
            state: s.state.name(),
            sample: s.us,
            position: s.position,
            switches: s.switches,
            underruns: s.underruns,
        }
    }
}

#[derive(Clone, Copy)]
struct Check {
    phase: &'static str,
    enter: u64,
    at: u64,
    wall: u64,
    media: Option<i64>,
    audio: Option<Audio>,
    deferrals: u64,
    pending: bool,
}

impl Check {
    fn json(self) -> Value {
        json!({
            "phase": self.phase, "enter_us": self.enter, "at_us": self.at,
            "wall_us":self.wall, "media_us":self.media, "pending":self.pending,
            "gate_deferrals": self.deferrals,
            "audio":self.audio.map(|a| json!({
                "state":a.state, "sample_us":a.sample, "position":a.position,
                "switches":a.switches, "underruns":a.underruns,
            })),
        })
    }
}

#[derive(Clone, Copy)]
struct Submit {
    path: &'static str,
    direct: bool,
    end: u64,
    api: u64,
    accepted: Option<bool>,
    deferrals: u64,
}

impl Submit {
    fn json(self) -> Value {
        json!({
            "path": self.path, "direct":self.direct, "end_us": self.end,
            "api_us": self.api, "accepted":self.accepted, "gate_deferrals":self.deferrals,
        })
    }
}

pub struct Expired {
    pub frame: u64,
    pub pts: Option<i64>,
    pub due: i64,
    pub duration: i64,
    pub limit: i64,
    pub slow_wakes: u8,
}

struct Event {
    generation: u64,
    old: Expired,
    replacement: Option<i64>,
    next_due: i64,
    check: Check,
    previous: Option<Check>,
    wake: Option<Check>,
    prior_wake: Option<Check>,
    submit: Option<Submit>,
}

impl Event {
    fn json(&self) -> Value {
        json!({
            "generation": self.generation,
            "frame": self.old.frame, "pts_us": self.old.pts,
            "due_us":self.old.due, "duration_us":self.old.duration, "limit_us":self.old.limit,
            "slow_wakes":self.old.slow_wakes, "next_pts_us":self.replacement, "next_due_us":self.next_due,
            "check": self.check.json(), "previous": self.previous.map(Check::json),
            "wake": self.wake.map(Check::json), "prior_wake":self.prior_wake.map(Check::json),
            "previous_api": self.submit.map(Submit::json),
        })
    }
}

#[derive(Default)]
pub struct Batch {
    records: Vec<Event>,
    pub overflow: u64,
}

impl Batch {
    // 只由指标写线程调用。超出限额仍按次计入 dropped_late，另报诊断缺口。
    pub fn json(&self) -> Value {
        Value::Array(self.records.iter().map(Event::json).collect())
    }
}

/// 每次播放仅创建一次。常规帧不操作事件队列，不保留 AVFrame 或音频缓冲。
pub struct Trace {
    perf: Composition,
    first: Instant,
    generation: u64,
    deferrals: u64,
    current: Option<Check>,
    previous: Option<Check>,
    wake: Option<Check>,
    prior_wake: Option<Check>,
    submit: Option<Submit>,
}

impl Trace {
    pub fn new(perf: &Composition, first: Instant, generation: u64) -> Self {
        Self {
            perf: perf.clone(),
            first,
            generation,
            deferrals: 0,
            current: None,
            previous: None,
            wake: None,
            prior_wake: None,
            submit: None,
        }
    }

    pub fn update(&mut self, generation: u64, deferrals: u64) {
        if self.generation != generation {
            *self = Self::new(&self.perf, self.first, generation);
        }
        self.deferrals = deferrals;
    }

    pub fn enter(&self) -> u64 {
        us(self.first.elapsed())
    }

    pub fn check(
        &mut self,
        phase: &'static str,
        enter: u64,
        wall: Duration,
        media: Option<i64>,
        audio: Option<&Snapshot>,
        pending: bool,
    ) {
        let check = Check {
            phase,
            enter,
            at: self.enter(),
            wall: us(wall),
            media,
            audio: audio.map(Audio::from),
            deferrals: self.deferrals,
            pending,
        };
        self.previous = self.current.replace(check);
        if phase == "wake" {
            self.prior_wake = self.wake.replace(check);
        }
    }

    pub fn submitted(&mut self, clock: &VideoClock, result: &anyhow::Result<bool>) {
        if let (Some(end), Some(path)) = (clock.last, clock.times.path) {
            self.submit = Some(Submit {
                end: us(end.saturating_duration_since(self.first)),
                path,
                direct: clock.direct,
                api: us(clock.times.api),
                accepted: result.as_ref().ok().copied(),
                deferrals: self.deferrals,
            });
        }
    }

    pub fn replaced(&self, old: Expired, replacement: Option<i64>, next_due: i64) {
        let Some(data) = &self.perf.0 else { return };
        let mut state = data.borrow_mut();
        let batch = &mut state.late;
        let Some(check) = self.current.filter(|_| batch.records.len() < LIMIT) else {
            batch.overflow += 1;
            return;
        };
        batch.records.push(Event {
            generation: self.generation,
            old,
            replacement,
            next_due,
            check,
            previous: self.previous,
            wake: self.wake,
            prior_wake: self.prior_wake,
            submit: self.submit,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expired(frame: u64) -> Expired {
        Expired {
            frame,
            pts: Some(-42),
            due: 0,
            duration: 16_667,
            limit: 50_000,
            slow_wakes: 0,
        }
    }

    #[test]
    fn late_trace_follows_the_actual_attempt_across_wakes_and_generation_changes() {
        let perf = Composition::new(true);
        let first = Instant::now() - Duration::from_millis(80);
        let mut trace = Trace::new(&perf, first, 3);
        let mut audio = Snapshot::default();
        audio.state = player_audio::State::Playing;
        audio.us = Some(155);
        trace.check("wake", 1, Duration::ZERO, Some(100), Some(&audio), true);
        let mut clock = VideoClock::direct(Some(Instant::now()));
        let result = clock.api("d3d11", || Ok(false));
        trace.submitted(&clock, &result);
        trace.update(3, 4);
        trace.check(
            "timer",
            31000,
            Duration::from_millis(31),
            Some(31_100),
            None,
            true,
        );
        audio.us = Some(62_155);
        trace.check(
            "wake",
            62_000,
            Duration::from_millis(62),
            Some(62_100),
            Some(&audio),
            true,
        );
        trace.replaced(expired(1), Some(16_625), 16_667);
        trace.update(4, 4);
        trace.check(
            "compose",
            77_000,
            Duration::from_millis(77),
            Some(77_000),
            None,
            true,
        );
        trace.replaced(expired(1), None, 16_667);
        drop(trace);
        let events = perf.take_lateness().json();
        assert_eq!(events[0]["generation"], 3);
        assert_eq!(events[0]["previous_api"]["accepted"], false);
        assert_eq!(events[0]["previous_api"]["direct"], true);
        assert_eq!(events[0]["previous_api"]["path"], "d3d11");
        assert_eq!(events[0]["wake"]["gate_deferrals"], 4);
        assert_eq!(events[0]["previous"]["phase"], "timer");
        assert_eq!(events[0]["prior_wake"]["audio"]["sample_us"], 155);
        assert_eq!(events[0]["check"]["audio"]["sample_us"], 62_155);
        assert_eq!(events[1]["generation"], 4);
        for key in ["previous_api", "previous", "wake", "prior_wake"] {
            assert!(events[1][key].is_null());
        }
        assert_eq!(perf.take_lateness().json(), json!([]));
    }

    #[test]
    fn late_diagnostics_are_bounded_and_overflow_is_explicit() {
        let perf = Composition::new(true);
        let mut trace = Trace::new(&perf, Instant::now(), 1);
        trace.check("wake", 0, Duration::ZERO, Some(100_000), None, true);
        for frame in 1..=LIMIT + 2 {
            trace.replaced(expired(frame as u64), None, 16_667);
        }
        let batch = perf.take_lateness();
        assert_eq!(batch.records.len(), LIMIT);
        assert_eq!(batch.overflow, 2);
        assert_eq!(perf.take_lateness().overflow, 0);
    }
}
