use super::*;
use std::cell::Cell;

fn missing() -> Result<String> {
    Err(WindowsError::from_hresult(HRESULT::from_win32(ERROR_NOT_FOUND.0)).into())
}

#[test]
fn lost_default_reopens_with_the_same_owner_after_a_short_gap() {
    let start = Instant::now();
    let elapsed = Cell::new(Duration::ZERO);
    let mut calls = 0;
    let next = reopen_endpoint(
        &AtomicBool::new(false),
        Some(start),
        || {
            calls += 1;
            if calls < 3 {
                missing()
            } else {
                Ok("returned".into())
            }
        },
        || start + elapsed.get(),
        |time| elapsed.set(elapsed.get() + time),
    )
    .unwrap();
    assert_eq!(next.as_deref(), Some("returned"));
    assert_eq!(elapsed.get(), REOPEN_STEP * 2);
    assert_eq!(calls, 3);
}

#[test]
fn initial_unavailability_and_non_device_errors_do_not_wait() {
    let quit = AtomicBool::new(false);
    let start = Instant::now();
    assert!(reopen_endpoint(&quit, None, missing, || unreachable!(), |_| unreachable!()).is_err());
    assert!(
        reopen_endpoint(
            &quit,
            Some(start),
            || anyhow::bail!("other"),
            || unreachable!(),
            |_| unreachable!()
        )
        .is_err()
    );
}

#[test]
fn retry_budget_includes_late_dispatch_and_rejects_delayed_wakes() {
    let start = Instant::now();
    let quit = AtomicBool::new(false);
    let elapsed = Cell::new(Duration::ZERO);
    let mut probes = 0;
    assert!(
        reopen_endpoint(
            &quit,
            Some(start),
            || {
                probes += 1;
                missing()
            },
            || start + elapsed.get(),
            |time| elapsed.set(elapsed.get() + time)
        )
        .is_err()
    );
    assert_eq!(probes, REOPEN_RETRIES + 1);
    assert!(elapsed.get() < Duration::from_secs(1));
    elapsed.set(REOPEN_LIMIT - REOPEN_STEP);
    assert!(
        reopen_endpoint(
            &quit,
            Some(start),
            missing,
            || start + elapsed.get(),
            |_| unreachable!()
        )
        .is_err()
    );
    elapsed.set(Duration::ZERO);
    probes = 0;
    assert!(
        reopen_endpoint(
            &quit,
            Some(start),
            || {
                probes += 1;
                missing()
            },
            || start + elapsed.get(),
            |_| elapsed.set(REOPEN_LIMIT)
        )
        .is_err()
    );
    assert_eq!(probes, 1);
    elapsed.set(Duration::ZERO);
    assert!(
        reopen_endpoint(
            &quit,
            Some(start),
            || {
                if elapsed.get().is_zero() {
                    missing()
                } else {
                    elapsed.set(REOPEN_LIMIT);
                    Ok("late".into())
                }
            },
            || start + elapsed.get(),
            |time| elapsed.set(time)
        )
        .is_err()
    );
}

#[test]
fn stop_and_manual_switch_interrupt_default_recovery() {
    let start = Instant::now();
    let quit = AtomicBool::new(false);
    let mut probes = 0;
    let stopped = reopen_endpoint(
        &quit,
        Some(start),
        || {
            probes += 1;
            missing()
        },
        || start,
        |_| quit.store(true, Release),
    )
    .unwrap();
    assert_eq!(stopped, None);
    assert_eq!(probes, 1);
    let output = OutputPreference::default();
    quit.store(false, Release);
    let next = reopen_endpoint(
        &quit,
        Some(start),
        || {
            output.select(Some("first"), missing, || {
                Ok(vec!["first".into(), "second".into()])
            })
        },
        || start,
        |_| output.request(true),
    )
    .unwrap();
    assert_eq!(next.as_deref(), Some("second"));
    // 已手动指定的输出丢失时不能擅自转回系统默认。
    let pinned = reopen_endpoint(
        &quit,
        Some(start),
        || output.select(Some("second"), || unreachable!(), || unreachable!()),
        || start,
        |_| unreachable!(),
    )
    .unwrap();
    assert_eq!(pinned.as_deref(), Some("second"));
    output.request(false);
    assert_eq!(selected(&output, Some("second"), "first"), "first");
}

fn selected(output: &OutputPreference, current: Option<&str>, default: &str) -> String {
    output
        .select(
            current,
            || Ok(default.to_owned()),
            || Ok(vec!["first".into(), "second".into()]),
        )
        .unwrap()
}

#[test]
fn manual_output_survives_new_generation_until_reset() {
    let output = OutputPreference::default();
    assert_eq!(selected(&output, None, "first"), "first");
    output.request(true);
    assert_eq!(selected(&output, Some("first"), "first"), "second");
    assert_eq!(selected(&output, Some("second"), "third"), "second");
    assert_eq!(selected(&output, None, "third"), "second");

    output.request(false);
    assert_eq!(selected(&output, Some("second"), "third"), "third");
    assert_eq!(selected(&output, Some("third"), "first"), "first");
    assert_eq!(selected(&output, None, "third"), "third");
}

#[test]
fn pending_output_request_crosses_retirement_and_fallback_clears_selection() {
    let output = OutputPreference::default();
    output.request(true);
    assert_eq!(selected(&output, None, "first"), "second");
    // 即使系统默认端点暂时缺失，也先尝试手选端点。
    let selected_again = output
        .select(None, || anyhow::bail!("missing"), || unreachable!())
        .unwrap();
    assert_eq!(selected_again, "second");
    output.follow_default();
    assert_eq!(selected(&output, None, "third"), "third");
}

#[test]
fn duplicate_commands_keep_the_original_request_time_and_shutdown_wakes_pause() {
    let commands = Arc::new(Commands::new().unwrap());
    commands.request(true);
    let pause = commands.pause_request().unwrap();
    assert!(commands.event.wait(0).unwrap());
    commands.request(true);
    assert_eq!(commands.pause_request(), Some(pause));
    assert!(!commands.event.wait(0).unwrap());
    commands.request(false);
    commands.request(true);
    assert!(commands.pause_request().unwrap() >= pause);
    assert!(commands.event.wait(0).unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let task = std::thread::spawn({
        let commands = commands.clone();
        let stop = stop.clone();
        move || commands.wait_running(&stop).unwrap()
    });
    stop.store(true, Release);
    commands.event.signal();
    assert_eq!(task.join().unwrap(), None);
}

#[test]
fn measured_pause_keeps_raw_clock_and_clears_previous_resume() {
    let t = Instant::now();
    let mut report = Snapshot {
        resume_latency_us: Some(999),
        ..Default::default()
    };
    report.paused_at(
        t,
        t + Duration::from_micros(32),
        t + Duration::from_micros(301),
        (60_680, 100_000),
        35_280,
        60_680,
    );
    assert_eq!(report.pause_count, 1);
    assert_eq!(report.pause_position, Some(35_280));
    assert_eq!(report.pause_before_us, Some(60_680));
    assert_eq!(report.pause_advance_us, Some(39_320));
    assert_eq!(report.pause_wake_us, Some(32));
    assert_eq!(report.pause_latency_us, Some(301));
    assert_eq!(report.resume_latency_us, None);
    assert_eq!(report.media_us(), Some(60_680));
    report.state = State::Playing;
    report.at = t - Duration::from_millis(80);
    report.end = 120_000;
    report.restart_ceiling = Some(100_000);
    assert_eq!(report.media_us(), Some(100_000));
}

#[test]
#[ignore = "需要 WASAPI 默认输出，仅写入数字静音，暂停后关闭"]
fn silent_pause_command_roundtrip() {
    let (control, join) = spawn(|sink, _| {
        let f = sink.format();
        let frames = vec![0.; f.rate as usize * f.channels as usize * 2];
        sink.push(0, &frames);
        Ok(true)
    })
    .unwrap();
    control.video_ready(0);
    let wait = |state: State, min_us: i64| {
        let limit = Instant::now() + Duration::from_millis(1500);
        loop {
            let s = control.snapshot();
            if s.state == state && s.us.is_some_and(|t| t >= min_us) {
                return s;
            }
            assert!(
                Instant::now() < limit,
                "音频状态未到达 {state:?}，当前 {:?}",
                s.state
            );
            thread::sleep(Duration::from_millis(2));
        }
    };
    let mut playing = wait(State::Playing, 80_000);
    for n in 1..=2 {
        control.pause(true);
        control.pause(true);
        let paused = wait(State::Paused, playing.us.unwrap());
        assert_eq!(paused.pause_count, n);
        assert_eq!(paused.pause_position, Some(paused.position));
        assert_eq!(paused.pause_us, paused.us);
        assert!(
            paused.pause_us.unwrap()
                <= paused.pause_before_us.unwrap() + paused.pause_advance_us.unwrap()
        );
        println!(
            "before={}us advance={}us previous_sample_padding={} after_padding={} capacity={} rate={}",
            paused.pause_before_us.unwrap(),
            paused.pause_advance_us.unwrap(),
            playing.padding,
            paused.padding,
            paused.capacity,
            paused.format.unwrap().rate
        );
        assert!(paused.pause_latency_us.unwrap() >= paused.pause_wake_us.unwrap());
        assert_eq!(paused.resume_latency_us, None);
        thread::sleep(Duration::from_millis(32));
        let held = control.snapshot();
        assert_eq!(held.media_us(), paused.us);
        assert_eq!(held.position, paused.position);
        println!(
            "pause={n} frozen={} ticks={} wake={}us latency={}us",
            paused.us.unwrap(),
            paused.position,
            paused.pause_wake_us.unwrap(),
            paused.pause_latency_us.unwrap()
        );
        if n == 1 {
            control.pause(false);
            playing = wait(State::Playing, paused.us.unwrap() + 60_000);
            assert_eq!(playing.pause_us, paused.us);
            assert_eq!(playing.pause_position, paused.pause_position);
            println!("resume={}us", playing.resume_latency_us.unwrap());
        }
    }
    drop(control);
    join.join().unwrap();
}

#[test]
#[ignore = "需要 WASAPI 默认输出，仅写入数字静音"]
fn rebuffer_does_not_advance_over_starvation() {
    // 让设备确实耗尽第一段，再提供下一段时间连续的 PCM。
    let (control, join) = spawn(|sink, cancel| {
        let f = sink.format();
        let n = (f.rate / 10) as usize;
        let frames = vec![0.; n * f.channels as usize];
        sink.push(12_000, &frames);
        thread::sleep(Duration::from_millis(320));
        if !cancel.load(Acquire) {
            sink.push(112_000, &frames);
        }
        Ok(true)
    })
    .unwrap();
    control.video_ready(33_000);
    let until = Instant::now() + Duration::from_secs(5);
    let mut starved = false;
    let last = loop {
        let s = control.snapshot();
        if s.state == State::Ended {
            break s;
        }
        if s.underruns > 0 && s.state == State::Starting {
            assert_eq!(s.media_us(), Some(112_000));
            starved = true;
        }
        assert!(Instant::now() < until, "audio timeout {s:?}");
        thread::sleep(Duration::from_millis(5));
    };
    drop(control);
    join.join().unwrap();
    println!("WASAPI starvation: {last:?}");
    assert!(starved && last.padded_frames > 0);
    assert_eq!(last.underruns, 1);
    assert_eq!(last.us, Some(212_000));
    assert_eq!(last.padding, 0);
    assert!(
        last.position >= last.frequency / 10,
        "最后一段 PCM 尚未实际排空"
    );
}

#[test]
fn paused_position_is_fixed_and_padding_is_not_subtracted_twice() {
    let mut s = Snapshot {
        us: Some(100),
        state: State::Paused,
        end: 5100,
        padding: 240,
        at: Instant::now() - Duration::from_millis(100),
        ..Default::default()
    };
    assert_eq!(s.media_us(), Some(100));
    s.state = State::Playing;
    assert_eq!(s.media_us(), Some(5100));
    s.state = State::Rebuilding;
    assert_eq!(s.media_us(), Some(100));
}
