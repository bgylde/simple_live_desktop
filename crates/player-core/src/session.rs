use std::{collections::VecDeque, sync::Arc, time::Duration};

use crate::{
    Cancellation, Clock, Command, CommandError, DecoderMode, ErrorKind, Event, EventKind,
    MonotonicClock, PlayerError, Signal, Source, Stage, State, Stats,
};

const EVENT_LIMIT: usize = 64;
const BACKOFF: [Duration; 3] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
];

pub struct Session<C = MonotonicClock> {
    clock: C,
    state: State,
    state_since: Duration,
    position_at_entry: Duration,
    last_data: Duration,
    source: Source,
    decoder: DecoderMode,
    generation: u64,
    cancellation: Option<Arc<Cancellation>>,
    events: VecDeque<Event>,
    stats: Stats,
    retries: usize,
    jitter: Option<u64>,
    delay: Duration,
    refresh_sent: bool,
    seen_frame: bool,
    paused_buffering: bool,
    muted: bool,
    volume: f32,
}

impl Default for Session<MonotonicClock> {
    fn default() -> Self {
        Self::new(MonotonicClock::default())
    }
}

impl<C> Session<C> {
    fn cancel(&mut self) {
        if let Some(token) = self.cancellation.take() {
            token.cancel();
        }
    }
}

impl<C> Drop for Session<C> {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl<C: Clock> Session<C> {
    pub fn new(clock: C) -> Self {
        Self {
            clock,
            state: State::Idle,
            state_since: Duration::ZERO,
            position_at_entry: Duration::ZERO,
            last_data: Duration::ZERO,
            source: Source::Memory,
            decoder: DecoderMode::Auto,
            generation: 0,
            cancellation: None,
            events: VecDeque::new(),
            stats: Stats::default(),
            retries: 0,
            jitter: None,
            delay: Duration::ZERO,
            refresh_sent: false,
            seen_frame: false,
            paused_buffering: false,
            muted: false,
            volume: 1.0,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// 仅网络会话启用。种子可注入，默认不抖动以支持精确的虚拟时钟测试。
    pub fn enable_jitter(&mut self, seed: u64) {
        self.jitter = Some(seed);
    }

    pub fn retry_delay(&self) -> Option<Duration> {
        (self.state == State::Reconnecting).then_some(self.delay)
    }

    /// 避免线路重开预算耗尽后仍向站点请求新的地址。
    pub fn can_reopen_live(&self) -> bool {
        self.state == State::Failed && self.source == Source::Live && self.stats.reconnects < 6
    }

    /// 房间控制器提供刷新后的地址或下一条线路。硬解回退也消耗全局重开预算。
    pub fn reopen_live(&mut self) -> Result<(), CommandError> {
        if !self.can_reopen_live() {
            return Err(CommandError::InvalidState);
        }
        self.open(Source::Live, false, self.clock.now())?;
        self.retries = 0;
        self.stats.reconnects += 1;
        Ok(())
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn cancellation(&self) -> Option<Arc<Cancellation>> {
        self.cancellation.clone()
    }

    pub fn decoder_mode(&self) -> DecoderMode {
        self.decoder
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn position(&self) -> Duration {
        self.position_at(self.clock.now())
    }

    fn position_at(&self, now: Duration) -> Duration {
        if self.state == State::Playing {
            self.position_at_entry
                .saturating_add(now.saturating_sub(self.state_since))
        } else {
            self.position_at_entry
        }
    }

    /// 单订阅者。提前停止迭代时，剩余事件仍保留在队列中。
    pub fn drain_events(&mut self) -> impl Iterator<Item = Event> + '_ {
        std::iter::from_fn(|| self.events.pop_front())
    }

    /// 统计按需读取，不与可靠事件竞争队列空间。
    pub fn stats_event(&self) -> Event {
        Event {
            generation: self.generation,
            at: self.clock.now(),
            kind: EventKind::Stats(self.stats),
        }
    }

    fn reserve_events(&self) -> Result<(), CommandError> {
        // 单次普通操作至多产生 3 条。额外永远为 Stop → Idle → Shutdown 保留 3 条。
        if self.events.len() + 6 > EVENT_LIMIT {
            return Err(CommandError::DrainRequired);
        }
        Ok(())
    }

    fn emit(&mut self, at: Duration, kind: EventKind) {
        debug_assert!(self.events.len() < EVENT_LIMIT);
        self.events.push_back(Event {
            generation: self.generation,
            at,
            kind,
        });
    }

    fn enter(&mut self, state: State, now: Duration) {
        self.position_at_entry = self.position_at(now);
        self.state_since = now;
        self.state = state;
        self.emit(now, EventKind::StateChanged(state));
    }

    fn open(
        &mut self,
        source: Source,
        new_intent: bool,
        now: Duration,
    ) -> Result<(), CommandError> {
        self.reserve_events()?;
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(CommandError::GenerationExhausted)?;
        self.cancel();
        self.cancellation = Some(Arc::new(Cancellation::new()));
        self.source = source;
        self.last_data = now;
        self.seen_frame = false;
        if new_intent {
            self.retries = 0;
            self.refresh_sent = false;
            self.stats = Stats::default();
        }
        self.enter(State::Opening, now);
        self.position_at_entry = Duration::ZERO;
        Ok(())
    }

    fn stop(&mut self, shutdown: bool, now: Duration) {
        if self.state == State::Shutdown {
            return;
        }
        if self.state != State::Idle {
            self.cancel();
            self.enter(State::Stopping, now);
            self.position_at_entry = Duration::ZERO;
            self.enter(
                if shutdown {
                    State::Shutdown
                } else {
                    State::Idle
                },
                now,
            );
        } else if shutdown {
            self.enter(State::Shutdown, now);
        }
    }

    pub fn send(&mut self, command: Command) -> Result<(), CommandError> {
        use State::*;
        let now = self.clock.now();
        match (self.state, command) {
            (_, Command::Stop) => self.stop(false, now),
            (_, Command::Shutdown) => self.stop(true, now),
            (Shutdown, _) => return Err(CommandError::InvalidState),
            (_, Command::SetMuted(muted)) => self.muted = muted,
            (_, Command::SetVolume(volume)) => {
                if !(0.0..=1.0).contains(&volume) {
                    return Err(CommandError::InvalidVolume);
                }
                self.volume = volume;
            }
            (Idle | Ended | Failed, Command::Open(source, mode)) => {
                self.open(source, true, now)?;
                self.decoder = mode;
            }
            (Opening | Buffering | Playing | Paused | Reconnecting, Command::Switch(source)) => {
                self.open(source, true, now)?;
            }
            (Playing | Buffering, Command::Pause) => {
                self.reserve_events()?;
                self.reset_if_stable(now);
                self.paused_buffering = self.state == Buffering;
                if self.source == Source::Live {
                    self.cancel();
                }
                self.enter(Paused, now);
            }
            (Paused, Command::Resume) if self.source == Source::Live => {
                self.open(self.source, false, now)?;
            }
            (Paused, Command::Resume) => {
                self.reserve_events()?;
                self.last_data = now;
                self.enter(
                    if self.paused_buffering {
                        Buffering
                    } else {
                        Playing
                    },
                    now,
                );
            }
            _ => return Err(CommandError::InvalidState),
        }
        Ok(())
    }

    /// false 表示信号不再适用。文件暂停时冻结呈现，仍接收未释放设备的错误。
    pub fn report(&mut self, generation: u64, signal: Signal) -> Result<bool, CommandError> {
        if self.generation != generation
            || self.cancellation.is_none()
            || (self.state == State::Paused && !matches!(signal, Signal::Fault { .. }))
        {
            return Ok(false);
        }
        let now = self.clock.now();
        match (self.state, signal) {
            (State::Opening, Signal::Tracks) => {
                self.reserve_events()?;
                self.last_data = now;
                self.emit(now, EventKind::Tracks);
                self.enter(State::Buffering, now);
                self.emit(now, EventKind::Buffering);
            }
            (_, Signal::DecoderChanged(mode)) => {
                self.reserve_events()?;
                self.emit(now, EventKind::DecoderChanged(mode));
            }
            (_, Signal::Data) => self.last_data = now,
            (State::Buffering | State::Playing, Signal::Presented | Signal::HiddenFrame) => {
                let first = signal == Signal::Presented && !self.seen_frame;
                if self.state == State::Buffering || first {
                    self.reserve_events()?;
                }
                if self.state == State::Buffering {
                    self.enter(State::Playing, now);
                }
                if first {
                    self.seen_frame = true;
                    self.emit(now, EventKind::FirstPresented);
                }
                self.stats.presented += u64::from(signal == Signal::Presented);
            }
            (State::Playing, Signal::Underflow) => {
                self.reserve_events()?;
                self.reset_if_stable(now);
                self.stats.underflows += 1;
                self.enter(State::Buffering, now);
                self.emit(now, EventKind::Buffering);
            }
            (_, Signal::Drained) if self.source == Source::Live => {
                self.fail(Stage::Read, ErrorKind::UnexpectedEof, None, now)?;
            }
            (State::Playing | State::Buffering, Signal::Drained) => {
                self.reserve_events()?;
                self.cancel();
                self.enter(State::Ended, now);
                self.emit(now, EventKind::Ended);
            }
            (
                _,
                Signal::Fault {
                    kind: ErrorKind::Cancelled,
                    ..
                },
            ) => self.stop(false, now),
            (
                _,
                Signal::Fault {
                    stage,
                    kind,
                    native_code,
                },
            ) => {
                self.fail(stage, kind, native_code, now)?;
            }
            _ => return Err(CommandError::InvalidState),
        }
        Ok(true)
    }

    fn reset_if_stable(&mut self, now: Duration) {
        if self.state == State::Playing
            && now.saturating_sub(self.state_since) >= Duration::from_secs(30)
        {
            self.retries = 0;
        }
    }

    fn fail(
        &mut self,
        stage: Stage,
        kind: ErrorKind,
        native_code: Option<i32>,
        now: Duration,
    ) -> Result<(), CommandError> {
        self.reserve_events()?;
        self.cancel();
        self.reset_if_stable(now);
        let retryable = self.source == Source::Live
            && matches!(
                kind,
                ErrorKind::IoTimeout | ErrorKind::UnexpectedEof | ErrorKind::Network
            )
            && self.retries < BACKOFF.len()
            && self.stats.reconnects < 6;
        if retryable {
            let jitter = self.jitter.as_mut().map_or(0, |seed| {
                *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                (*seed >> 32) % 51
            });
            self.delay = BACKOFF[self.retries] + Duration::from_millis(jitter);
        }
        self.emit(
            now,
            EventKind::Error(PlayerError {
                stage,
                kind,
                retryable,
                native_code,
                generation: self.generation,
                description: kind.description(),
            }),
        );
        if self.source == Source::Live && kind == ErrorKind::Forbidden && !self.refresh_sent {
            self.refresh_sent = true;
            self.emit(now, EventKind::SourceRefreshRequired);
        }
        self.enter(
            if retryable {
                State::Reconnecting
            } else {
                State::Failed
            },
            now,
        );
        Ok(())
    }

    /// 由会话控制器驱动，退避期间可随时切换或停止。
    pub fn tick(&mut self) -> Result<(), CommandError> {
        let now = self.clock.now();
        let elapsed = now.saturating_sub(self.state_since);
        match self.state {
            State::Reconnecting if elapsed >= self.delay => {
                self.open(self.source, false, now)?;
                self.retries += 1;
                self.stats.reconnects += 1;
            }
            State::Opening if elapsed >= Duration::from_secs(8) => {
                self.fail(Stage::Open, ErrorKind::IoTimeout, None, now)?;
            }
            State::Buffering | State::Playing
                if self.source == Source::Live
                    && now.saturating_sub(self.last_data) >= Duration::from_secs(5) =>
            {
                self.fail(Stage::Read, ErrorKind::IoTimeout, None, now)?;
            }
            _ => {}
        }
        Ok(())
    }
}
