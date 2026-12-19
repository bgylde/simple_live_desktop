use super::*;

fn video(us: u64) -> VideoTimes {
    VideoTimes {
        total: Duration::from_micros(us),
        ..Default::default()
    }
}

#[test]
fn compact_peaks_keep_nanoseconds_and_leave_room_for_wake_counters() {
    assert!(size_of::<PeakDuration>() + size_of::<u64>() <= size_of::<Duration>());
    let span = Duration::from_nanos(17_680_400);
    let peak = PeakDuration::default()
        .max(span)
        .max(Duration::from_millis(17));
    assert_eq!(peak.duration(), span);
    assert_eq!(
        peak.max(Duration::MAX).duration(),
        Duration::from_nanos(u64::MAX)
    );
}

#[test]
fn first_submit_breakdown_stays_on_the_same_slowest_first_frame() {
    let start = Instant::now();
    let mut a = Activity::default();
    for spans in [[1, 2, 4, 9], [4, 5, 6, 8], [1, 2, 8, 9]] {
        let [setup, armed, output, done] = spans.map(|us| start + Duration::from_micros(us));
        a.record_first(start, setup, armed, output, done);
    }
    let first = a.first_submit.unwrap();
    assert_eq!((first.power_ns, first.output_ns), (2000, 5000));
    assert_eq!(first.events(), Duration::from_micros(7));
    assert_eq!(
        first.setup + first.assist + first.events(),
        Duration::from_micros(9)
    );
}

#[test]
fn disabled_clock_runs_the_operation_once_without_recording() {
    let mut clock = VideoClock::new(None);
    clock.prepare();
    let mut calls = 0;
    let result = clock.api("yuv", || {
        calls += 1;
        Err::<(), _>("busy")
    });
    clock.end_prepare();
    assert_eq!(calls, 1);
    assert_eq!(result, Err("busy"));
    assert_eq!(clock.finish(), VideoTimes::default());
}

#[test]
fn phases_partition_a_single_attempt_including_failure_handling() {
    let start = Instant::now();
    let mut clock = VideoClock::new(Some(start));
    for (us, next) in [
        (2, Phase::Prepare),
        (5, Phase::Api),
        (12, Phase::State),
        (17, Phase::Session),
        (23, Phase::Other),
        (36, Phase::Other),
    ] {
        clock.advance(next, start + Duration::from_micros(us));
    }
    let t = clock.times;
    assert_eq!(
        [t.total, t.prepare, t.api, t.state(), t.other()].map(|d| d.as_micros()),
        [36, 3, 7, 11, 15]
    );
    assert_eq!((t.local_state_ns, t.session_state_ns), (5000, 6000));
}

#[test]
fn early_returns_close_the_correct_phase() {
    let mut waiting = VideoClock::new(Some(Instant::now()));
    waiting.prepare();
    waiting.end_prepare();
    assert!(waiting.phase == Phase::Other);
    let t = waiting.finish();
    assert_eq!(
        (t.path, t.api, t.state()),
        (None, Duration::ZERO, Duration::ZERO)
    );
    for result in [Ok(false), Ok(true), Err("lost")] {
        let mut redraw = VideoClock::new(Some(Instant::now()));
        redraw.prepare();
        assert_eq!(redraw.api("d3d11_redraw", || result), result);
        redraw.end_prepare();
        assert!(redraw.phase == Phase::Session);
        let t = redraw.finish();
        assert_eq!(t.path, Some("d3d11_redraw"));
        assert_eq!(t.total, t.prepare + t.api + t.state() + t.other());
    }
}

#[test]
fn unmeasured_playback_skips_all_composition_histograms() {
    let off = Composition::new(false);
    off.video_only(video(24_000));
    assert!(off.0.is_none());
    assert_eq!(off.snapshot().video_only_frames, 0);
    let t = off.snapshot();
    assert_eq!(
        (t.p99, t.steady_p99, t.video_only_p99_ms),
        (None, None, None)
    );
    let on = Composition::new(true);
    let d = on.0.as_ref().unwrap().borrow();
    for distribution in [&d.all, &d.steady, &d.video_only] {
        assert_eq!(distribution.bins.len(), BINS);
    }
}

#[test]
fn video_only_calls_are_not_counted_as_compositions() {
    let perf = Composition::new(true);
    perf.video_only(video(18_000));
    let t = perf.snapshot();
    assert_eq!((t.video_only_frames, t.video_only_over_budget), (1, 1));
    assert_eq!(t.video_only_max_ms, Some(18.));
    assert_eq!((t.frames, t.p95), (0, None));
}

#[test]
fn direct_peak_keeps_the_first_tie_and_its_own_stages() {
    let perf = Composition::new(true);
    let direct = VideoTimes {
        path: Some("d3d11"),
        api: Duration::from_micros(1300),
        local_state_ns: 500_000,
        session_state_ns: 2_000_000,
        ..video(4300)
    };
    perf.video_only(VideoTimes {
        path: Some("yuv"),
        api: Duration::from_micros(4000),
        ..video(4200)
    });
    perf.video_only(direct);
    perf.video_only(video(4300));
    let t = perf.snapshot();
    assert_eq!(
        (t.video_only_frames, t.attribution.direct_peak_frame),
        (3, 2)
    );
    assert_eq!(t.attribution.direct_peak, direct);
    assert_eq!(t.attribution.peak_video, VideoTimes::default());
}

#[test]
fn each_spike_is_attributed_to_one_dominant_stage() {
    let mut state = State::default();
    for (total, us) in [(16_700, 600), (16_701, 12_000), (93_804, 500)] {
        state.record(
            Duration::from_micros(total),
            Duration::ZERO,
            video(us),
            Cause::Video,
            None,
        );
    }
    assert_eq!(state.all.over_budget, 2);
    assert_eq!((state.video_spikes, state.ui_spikes), (1, 1));
    assert_eq!(state.ui_max, Duration::from_micros(93_304));
}

#[test]
fn pointer_motion_only_reveals_or_resizes_and_causes_coalesce() {
    let mut activity = Activity::default();
    for _ in 0..100 {
        assert!(!activity.motion(false, false));
    }
    assert!(activity.motion(true, false));
    activity.request(Cause::Video);
    assert!(activity.motion(false, true));
    assert_eq!((activity.moves, activity.redraws), (102, 2));
    assert_eq!(std::mem::take(&mut activity.pending), Cause::Video);
    assert_eq!(activity.pending, Cause::Other);
}

#[test]
fn slowest_composition_contains_only_its_own_stage_timings() {
    let mut state = State::default();
    for (total, video_us, cause, us) in [
        (9500, 8000, Cause::Video, Some(950)),
        (10300, 1800, Cause::Action, Some(450)),
        (2900, 2700, Cause::Other, None),
    ] {
        state.record(
            Duration::from_micros(total),
            Duration::ZERO,
            VideoTimes {
                api: Duration::from_micros(video_us / 2),
                prepare: Duration::from_micros(video_us / 4),
                path: Some("d3d11"),
                ..video(video_us)
            },
            cause,
            us.map(|us| Paint {
                us,
                ..Default::default()
            }),
        );
    }
    let a = state.attribution;
    assert_eq!((a.video, a.action, a.other, a.peak_frame), (1, 1, 1, 2));
    assert_eq!(a.peak_cause, Cause::Action);
    assert_eq!(
        (a.peak_video.total.as_micros(), a.peak_ui.as_micros()),
        (1800, 8500)
    );
    assert_eq!(a.peak_video.api.as_micros(), 900);
    assert_eq!(a.peak_video.prepare.as_micros(), 450);
    assert_eq!(a.peak_video.other().as_micros(), 450);
    assert_eq!(a.peak_comments.unwrap().us, 450);
}

#[test]
fn p99_uses_each_population_and_keeps_the_budget_and_p95() {
    let perf = Composition::new(true);
    {
        let mut d = perf.0.as_ref().unwrap().borrow_mut();
        for (count, elapsed, us) in [
            (100, 59, 1000),
            (98, 60, 2000),
            (1, 60, 5001),
            (1, 61, 110123),
        ] {
            for _ in 0..count {
                d.record(
                    Duration::from_micros(us),
                    Duration::from_secs(elapsed),
                    video(us),
                    Cause::Video,
                    None,
                );
            }
        }
    }
    for _ in 0..98 {
        perf.video_only(video(100));
    }
    perf.video_only(video(16001));
    perf.video_only(video(16701));
    let t = perf.snapshot();
    assert_eq!(
        (t.frames, t.steady_frames, t.video_only_frames),
        (200, 100, 100)
    );
    assert_eq!((t.p95, t.p99), (Some(2.), Some(2.)));
    assert_eq!((t.steady_p95, t.steady_p99), (Some(2.), Some(5.05)));
    assert_eq!(
        (t.video_only_p95_ms, t.video_only_p99_ms),
        (Some(0.1), Some(16.05))
    );
    assert_eq!((t.max, t.video_only_max_ms), (Some(110.123), Some(16.701)));
    assert_eq!((t.over_budget, t.video_only_over_budget), (1, 1));
}

#[test]
fn whole_run_quantiles_keep_the_first_slow_frame() {
    let mut d = Distribution::default();
    assert_eq!(d.quantile(95), None);
    d.record(Duration::from_millis(111));
    assert_eq!(d.quantile(95), Some(111.));
    assert_eq!(d.quantile(99), Some(111.));
    for _ in 0..19 {
        d.record(Duration::from_micros(16699));
    }
    assert_eq!(d.quantile(95), Some(16.7));
    d.record(Duration::from_micros(16701));
    assert_eq!(d.quantile(95), Some(16.75));
    assert_eq!(d.over_budget, 2);
    assert_eq!(d.maximum, 111000);
}
