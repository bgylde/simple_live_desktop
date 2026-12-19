use player_core::{
    Clock, Command, CommandError, DecoderMode, ErrorKind, EventKind, Session, Signal, Source,
    Stage, State, Stats, TimestampError, pts_micros, self_test,
};
use std::{
    cell::Cell,
    num::NonZeroUsize,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(3);

#[test]
fn refresh_once_and_bounded_line_replacement() {
    let mut s = Session::default();
    open(&mut s, Source::Live);
    for i in 0..=6 {
        let id = s.generation();
        s.report(
            id,
            Signal::Fault {
                stage: Stage::Open,
                kind: ErrorKind::Forbidden,
                native_code: Some(401),
            },
        )
        .unwrap();
        assert_eq!(
            s.drain_events()
                .filter(|e| e.kind == EventKind::SourceRefreshRequired)
                .count(),
            usize::from(i == 0)
        );
        assert_eq!(s.can_reopen_live(), i < 6);
        assert_eq!(s.reopen_live().is_ok(), i < 6);
        assert!(!s.can_reopen_live());
        assert!(!s.report(id, Signal::Presented).unwrap());
    }
    assert_eq!(s.state(), State::Failed);
}

#[test]
fn seeded_backoff_cannot_revive_after_stop() {
    let now = Cell::new(Duration::ZERO);
    let mut s = Session::new(|| now.get());
    s.enable_jitter(42);
    let id = open(&mut s, Source::Live);
    s.report(
        id,
        Signal::Fault {
            stage: Stage::Read,
            kind: ErrorKind::Network,
            native_code: Some(503),
        },
    )
    .unwrap();
    let delay = s.retry_delay().unwrap();
    assert!((500..=550).contains(&delay.as_millis()));
    now.set(delay - Duration::from_millis(1));
    s.tick().unwrap();
    assert_eq!(s.state(), State::Reconnecting);
    s.send(Command::Stop).unwrap();
    now.set(delay);
    s.tick().unwrap();
    assert_eq!((s.state(), s.generation()), (State::Idle, id));
}

fn open(s: &mut Session<impl Clock>, source: Source) -> u64 {
    s.send(Command::Open(source, DecoderMode::Auto)).unwrap();
    assert_eq!(s.state(), State::Opening);
    s.generation()
}

fn play(s: &mut Session<impl Clock>) {
    let id = s.generation();
    assert!(s.report(id, Signal::Tracks).unwrap());
    assert_eq!(s.state(), State::Buffering);
    assert!(s.report(id, Signal::Presented).unwrap());
    assert_eq!(s.state(), State::Playing);
}

#[test]
fn hidden_clock_can_drain_or_resume_before_first_presentation() {
    for restore in [false, true] {
        let now = Cell::new(Duration::ZERO);
        let mut s = Session::new(|| now.get());
        let id = open(&mut s, Source::Local);
        s.report(id, Signal::Tracks).unwrap();
        s.report(id, Signal::HiddenFrame).unwrap();
        assert_eq!(s.state(), State::Playing);
        now.set(Duration::from_millis(100));
        assert_eq!(s.position(), now.get());
        assert_eq!(s.stats_event().kind, EventKind::Stats(Stats::default()));
        assert!(
            s.drain_events()
                .all(|e| e.kind != EventKind::FirstPresented)
        );
        s.send(Command::Pause).unwrap();
        now.set(Duration::from_secs(5));
        assert!(!s.report(id, Signal::HiddenFrame).unwrap());
        assert_eq!(s.position(), Duration::from_millis(100));
        s.send(Command::Resume).unwrap();
        if restore {
            s.report(id, Signal::Presented).unwrap();
            s.report(id, Signal::Presented).unwrap();
        }
        assert_eq!(
            s.drain_events()
                .filter(|e| e.kind == EventKind::FirstPresented)
                .count(),
            usize::from(restore)
        );
        s.report(id, Signal::Drained).unwrap();
        assert_eq!(s.state(), State::Ended);
    }
}

#[test]
fn local_pause_retains_generation_until_drained() {
    let now = Cell::new(Duration::ZERO);
    let mut s = Session::new(|| now.get());
    let id = open(&mut s, Source::Local);
    play(&mut s);
    let token = s.cancellation().unwrap();
    now.set(Duration::from_millis(12));
    s.send(Command::Pause).unwrap();
    now.set(Duration::from_secs(10));
    assert_eq!(s.position(), Duration::from_millis(12));
    assert!(!s.report(id, Signal::Drained).unwrap());
    assert!(!token.is_cancelled());
    s.send(Command::Resume).unwrap();
    assert_eq!(s.generation(), id);
    now.set(Duration::from_millis(10_005));
    assert!(s.report(id, Signal::Drained).unwrap());
    assert_eq!(s.position(), Duration::from_millis(17));
    assert_eq!(s.state(), State::Ended);
    assert!(token.is_cancelled());
}

#[test]
fn stop_twice() {
    let mut s = Session::default();
    let id = open(&mut s, Source::Live);
    play(&mut s);
    let token = s.cancellation().unwrap();
    s.send(Command::Stop).unwrap();
    s.send(Command::Stop).unwrap();
    assert!(token.is_cancelled());
    assert!(s.cancellation().is_none());
    assert_eq!(s.state(), State::Idle);
    assert!(!s.report(id, Signal::Drained).unwrap());
    let events: Vec<_> = s.drain_events().map(|e| e.kind).collect();
    assert_eq!(
        events,
        [
            EventKind::StateChanged(State::Opening),
            EventKind::Tracks,
            EventKind::StateChanged(State::Buffering),
            EventKind::Buffering,
            EventKind::StateChanged(State::Playing),
            EventKind::FirstPresented,
            EventKind::StateChanged(State::Stopping),
            EventKind::StateChanged(State::Idle),
        ]
    );
}

#[test]
fn stale_generation() {
    let mut s = Session::default();
    let a = open(&mut s, Source::Live);
    let token = s.cancellation().unwrap();
    let queue = token.queue(NonZeroUsize::new(1).unwrap());
    let frame = Arc::new(42);
    let reference = Arc::downgrade(&frame);
    queue.push(frame).unwrap();
    s.send(Command::Switch(Source::Memory)).unwrap();
    let b = s.generation();
    assert!(b > a);
    assert!(token.is_cancelled());
    assert!(reference.upgrade().is_none());
    assert!(queue.pop().is_none());
    s.report(b, Signal::Tracks).unwrap();
    s.drain_events().for_each(drop);
    for late in [
        Signal::Presented,
        Signal::Fault {
            stage: Stage::Decode,
            kind: ErrorKind::Decode,
            native_code: Some(-4),
        },
        Signal::Drained,
    ] {
        assert!(!s.report(a, late).unwrap());
    }
    assert_eq!(s.state(), State::Buffering);
    assert!(s.drain_events().next().is_none());
    assert_eq!(s.stats_event().kind, EventKind::Stats(Stats::default()));
    assert!(s.report(b, Signal::Presented).unwrap());
}

#[test]
fn open_then_cancel() {
    let mut s = Session::default();
    let id = open(&mut s, Source::Live);
    let token = s.cancellation().unwrap();
    let queue = token.queue::<u8>(NonZeroUsize::MIN);
    let (tx, rx) = mpsc::channel();
    let workers: Vec<_> = (0..4)
        .map(|i| {
            let token = token.clone();
            let queue = queue.clone();
            let tx = tx.clone();
            thread::spawn(move || {
                tx.send(()).unwrap();
                if i % 2 == 0 {
                    token.wait();
                } else {
                    assert!(queue.pop().is_none());
                }
                tx.send(()).unwrap();
            })
        })
        .collect();
    for _ in &workers {
        rx.recv_timeout(LIMIT).unwrap();
    }
    assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));
    s.send(Command::Stop).unwrap();
    for worker in workers {
        rx.recv_timeout(LIMIT).unwrap();
        worker.join().unwrap();
    }
    assert_eq!(token.queue(NonZeroUsize::MIN).push(1), Err(1));
    assert!(!s.report(id, Signal::Tracks).unwrap());
    assert!(
        !s.drain_events()
            .any(|e| matches!(e.kind, EventKind::Error(_)))
    );
}

#[test]
fn pts_rescale() {
    assert_eq!(pts_micros(Some(90_000), 1, 90_000), Ok(Some(1_000_000)));
    assert_eq!(pts_micros(Some(-45_000), 1, 90_000), Ok(Some(-500_000)));
    assert_eq!(pts_micros(None, 1, 90_000), Ok(None));
    assert_eq!(pts_micros(Some(-1), 1, 2_000_000), Ok(Some(-1)));
    assert_eq!(pts_micros(Some(1), 1, 2_000_000), Ok(Some(1)));
    assert_eq!(pts_micros(Some(i64::MIN), 1, 1_000_000), Ok(Some(i64::MIN)));
    assert_eq!(
        pts_micros(Some(i64::MAX), u32::MAX, 1),
        Err(TimestampError::Overflow)
    );
    assert_eq!(
        pts_micros(Some(1), 1, 0),
        Err(TimestampError::InvalidTimeBase)
    );
    assert_eq!(
        pts_micros(Some(1), 0, 1),
        Err(TimestampError::InvalidTimeBase)
    );
}

#[test]
fn queue_bound() {
    let mut s = Session::default();
    open(&mut s, Source::Memory);
    let queue = s
        .cancellation()
        .unwrap()
        .queue(NonZeroUsize::new(3).unwrap());
    let frame = Arc::new(7_u8);
    let reference = Arc::downgrade(&frame);
    for _ in 0..3 {
        queue.push(frame.clone()).unwrap();
    }
    let (tx, rx) = mpsc::channel();
    let writer = queue.clone();
    let worker = thread::spawn(move || {
        tx.send(()).unwrap();
        assert_eq!(writer.push(frame), Err(Arc::new(7)));
        tx.send(()).unwrap();
    });
    rx.recv_timeout(LIMIT).unwrap();
    assert_eq!(
        rx.recv_timeout(Duration::from_millis(20)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    assert_eq!(queue.depth(), 3);
    s.send(Command::Stop).unwrap();
    rx.recv_timeout(LIMIT).unwrap();
    worker.join().unwrap();
    assert_eq!(queue.depth(), 0);
    assert!(reference.upgrade().is_none());
}

#[test]
fn queue_fifo_and_drop() {
    let mut s = Session::default();
    open(&mut s, Source::Memory);
    let token = s.cancellation().unwrap();
    let queue = token.queue(NonZeroUsize::new(2).unwrap());
    queue.push(1).unwrap();
    queue.push(2).unwrap();
    assert_eq!(queue.pop(), Some(1));
    queue.push(3).unwrap();
    assert_eq!(queue.pop(), Some(2));
    drop(s);
    assert!(token.is_cancelled());
    assert_eq!(queue.pop(), None);
}

#[test]
fn retry_budget() {
    let ms = Cell::new(0);
    let mut s = Session::new(|| Duration::from_millis(ms.get()));
    open(&mut s, Source::Live);
    for delay in [500, 1_000, 2_000] {
        play(&mut s);
        let id = s.generation();
        s.report(id, Signal::Drained).unwrap();
        assert_eq!(s.state(), State::Reconnecting);
        ms.set(ms.get() + delay - 1);
        s.tick().unwrap();
        assert_eq!(s.generation(), id);
        ms.set(ms.get() + 1);
        s.tick().unwrap();
        assert_eq!(s.generation(), id + 1);
        assert_eq!(s.state(), State::Opening);
        assert!(!s.report(id, Signal::Drained).unwrap());
    }
    play(&mut s);
    s.report(s.generation(), Signal::Drained).unwrap();
    ms.set(60_000);
    s.tick().unwrap();
    assert_eq!(s.state(), State::Failed);
    assert!(matches!(
        s.stats_event().kind,
        EventKind::Stats(Stats { reconnects: 3, .. })
    ));
    open(&mut s, Source::Live);
    s.report(s.generation(), Signal::Drained).unwrap();
    assert_eq!(s.state(), State::Reconnecting);
    s.send(Command::Stop).unwrap();
    ms.set(120_000);
    s.tick().unwrap();
    assert_eq!(s.state(), State::Idle);
}

#[test]
fn stable_playback_resets_local_but_not_total_budget() {
    let ms = Cell::new(0);
    let mut s = Session::new(|| Duration::from_millis(ms.get()));
    open(&mut s, Source::Live);
    for _ in 0..6 {
        play(&mut s);
        ms.set(ms.get() + 30_000);
        s.report(s.generation(), Signal::Drained).unwrap();
        ms.set(ms.get() + 500);
        s.tick().unwrap();
        assert_eq!(s.state(), State::Opening);
        s.drain_events().for_each(drop);
    }
    play(&mut s);
    ms.set(ms.get() + 30_000);
    s.report(s.generation(), Signal::Drained).unwrap();
    assert_eq!(s.state(), State::Failed);
}

#[test]
fn timeouts_and_live_pause() {
    let seconds = Cell::new(0);
    let mut s = Session::new(|| Duration::from_secs(seconds.get()));
    let id = open(&mut s, Source::Memory);
    seconds.set(8);
    s.tick().unwrap();
    assert_eq!(s.state(), State::Failed);
    assert!(s.drain_events().any(|e| matches!(e.kind, EventKind::Error(error)
        if error.generation == id && error.kind == ErrorKind::IoTimeout && error.stage == Stage::Open)));
    let id = open(&mut s, Source::Live);
    play(&mut s);
    let token = s.cancellation().unwrap();
    s.send(Command::Pause).unwrap();
    assert!(token.is_cancelled());
    seconds.set(20);
    s.tick().unwrap();
    assert_eq!(s.state(), State::Paused);
    assert!(!s.report(id, Signal::Drained).unwrap());
    s.send(Command::Resume).unwrap();
    assert_eq!(s.generation(), id + 1);
    assert_eq!(s.position(), Duration::ZERO);
    play(&mut s);
    seconds.set(24);
    s.report(s.generation(), Signal::Data).unwrap();
    seconds.set(28);
    s.tick().unwrap();
    assert_eq!(s.state(), State::Playing);
    seconds.set(29);
    s.tick().unwrap();
    assert_eq!(s.state(), State::Reconnecting);
}

#[test]
fn pause_and_rebuffer_preserve_position() {
    let ms = Cell::new(0);
    let mut s = Session::new(|| Duration::from_millis(ms.get()));
    let id = open(&mut s, Source::Pattern);
    play(&mut s);
    let token = s.cancellation().unwrap();
    ms.set(10);
    s.send(Command::Pause).unwrap();
    ms.set(90);
    assert_eq!(s.position(), Duration::from_millis(10));
    assert!(!token.is_cancelled());
    s.send(Command::Resume).unwrap();
    ms.set(100);
    s.report(id, Signal::Underflow).unwrap();
    ms.set(200);
    s.send(Command::Pause).unwrap();
    s.send(Command::Resume).unwrap();
    assert_eq!(s.state(), State::Buffering);
    s.report(id, Signal::Presented).unwrap();
    ms.set(210);
    assert_eq!(s.position(), Duration::from_millis(30));
    assert_eq!(
        s.drain_events()
            .filter(|e| e.kind == EventKind::FirstPresented)
            .count(),
        1
    );
    s.report(id, Signal::Drained).unwrap();
    assert_eq!(s.state(), State::Ended);
    assert!(token.is_cancelled());
    assert!(open(&mut s, Source::Pattern) > id);
    assert_eq!(s.position(), Duration::ZERO);
}

#[test]
fn paused_pattern_still_receives_device_errors() {
    let mut s = Session::default();
    let id = open(&mut s, Source::Pattern);
    play(&mut s);
    let token = s.cancellation().unwrap();
    s.send(Command::Pause).unwrap();
    assert!(!s.report(id, Signal::Presented).unwrap());
    let failure = Signal::Fault {
        stage: Stage::Render,
        kind: ErrorKind::DeviceLost,
        native_code: Some(-1),
    };
    assert!(s.report(id, failure).unwrap());
    assert_eq!(s.state(), State::Failed);
    assert!(token.is_cancelled());
}

#[test]
fn switch_supersedes_retry_and_cancellation_is_not_an_error() {
    let ms = Cell::new(0);
    let mut s = Session::new(|| Duration::from_millis(ms.get()));
    let id = open(&mut s, Source::Live);
    s.report(id, Signal::Drained).unwrap();
    assert_eq!(s.state(), State::Reconnecting);
    s.send(Command::Switch(Source::Memory)).unwrap();
    let next = s.generation();
    ms.set(501);
    s.tick().unwrap();
    assert_eq!(s.state(), State::Opening);
    assert_eq!(s.generation(), next);
    s.drain_events().for_each(drop);
    let cancelled = Signal::Fault {
        stage: Stage::Open,
        kind: ErrorKind::Cancelled,
        native_code: None,
    };
    assert!(s.report(next, cancelled).unwrap());
    assert_eq!(s.state(), State::Idle);
    assert!(
        !s.drain_events()
            .any(|e| matches!(e.kind, EventKind::Error(_)))
    );
}

#[test]
fn forbidden_requests_refresh_once_and_preserves_native_code() {
    let mut s = Session::default();
    let id = open(&mut s, Source::Live);
    let fault = Signal::Fault {
        stage: Stage::Open,
        kind: ErrorKind::Forbidden,
        native_code: Some(403),
    };
    assert!(s.report(id, fault).unwrap());
    assert!(!s.report(id, fault).unwrap());
    assert_eq!(s.state(), State::Failed);
    let events: Vec<_> = s.drain_events().map(|e| e.kind).collect();
    assert!(matches!(events[1], EventKind::Error(e) if !e.retryable && e.native_code == Some(403)));
    assert_eq!(events[2], EventKind::SourceRefreshRequired);
    assert_eq!(events.len(), 4);
}

#[test]
fn commands_and_volume_validation() {
    let mut s = Session::default();
    assert_eq!(s.send(Command::Pause), Err(CommandError::InvalidState));
    for volume in [0., 1., 0.5] {
        s.send(Command::SetVolume(volume)).unwrap();
        assert_eq!(s.volume(), volume);
    }
    for bad in [-0.1, 1.1, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(
            s.send(Command::SetVolume(bad)),
            Err(CommandError::InvalidVolume)
        );
    }
    s.send(Command::SetMuted(true)).unwrap();
    assert!(s.muted());
    assert_eq!(s.volume(), 0.5);
    let id = open(&mut s, Source::Pattern);
    assert_eq!(s.decoder_mode(), DecoderMode::Auto);
    assert_eq!(
        s.report(id, Signal::Presented),
        Err(CommandError::InvalidState)
    );
    s.report(id, Signal::DecoderChanged(DecoderMode::Software))
        .unwrap();
    assert!(
        s.drain_events()
            .any(|e| e.kind == EventKind::DecoderChanged(DecoderMode::Software))
    );
    assert_eq!(s.decoder_mode(), DecoderMode::Auto);
    s.send(Command::Shutdown).unwrap();
    s.send(Command::Stop).unwrap();
    s.send(Command::Shutdown).unwrap();
    assert_eq!(s.state(), State::Shutdown);
    assert_eq!(
        s.send(Command::Open(Source::Live, DecoderMode::Auto)),
        Err(CommandError::InvalidState)
    );
}

#[test]
fn event_backpressure_preserves_state_and_never_blocks_stop() {
    let mut s = Session::default();
    open(&mut s, Source::Live);
    let mut count = 1;
    while count < 100 && s.send(Command::Switch(Source::Memory)).is_ok() {
        count += 1;
    }
    assert_eq!(s.generation(), count);
    assert_eq!(
        s.send(Command::Switch(Source::Live)),
        Err(CommandError::DrainRequired)
    );
    assert_eq!(s.generation(), count);
    let token = s.cancellation().unwrap();
    s.send(Command::Stop).unwrap();
    s.send(Command::Shutdown).unwrap();
    assert!(token.is_cancelled());
    assert_eq!(s.drain_events().next().unwrap().generation, 1);
    assert_eq!(s.drain_events().count() as u64, count + 2);
}

#[test]
fn self_test_is_deterministic() {
    let events = self_test().unwrap();
    assert_eq!(events, self_test().unwrap());
    assert!(events.windows(2).all(|pair| pair[0].at <= pair[1].at));
    let firsts = events
        .iter()
        .filter(|e| e.kind == EventKind::FirstPresented)
        .map(|e| e.generation)
        .collect::<Vec<_>>();
    assert_eq!(firsts, [1, 2]);
    assert_eq!(
        events.last().unwrap().kind,
        EventKind::StateChanged(State::Shutdown)
    );
}
