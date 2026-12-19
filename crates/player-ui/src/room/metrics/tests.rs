use super::*;

fn sample() -> Sample {
    Sample {
        live: None,
        generation: 1,
        elapsed: Duration::from_secs(3),
        submits: 17,
        inactive_submits: 0,
        local: None,
        sound: None,
        volume: 1.,
        muted: false,
        adapter: None,
        visible: 2,
        comments: Default::default(),
        perf: Default::default(),
        display: Default::default(),
        screenshot_reads: [0; 2],
        reason: None,
    }
}

#[test]
fn all_present_paths_and_limit_reasons_are_independent_of_decode_samples() {
    let mut s = sample();
    let absent = s.json("no-renderer", 0, Counts::default());
    assert_eq!(
        absent.get("present_occluded_total"),
        Some(&serde_json::Value::Null)
    );
    s.display.presentation = Some(Presentation {
        occluded: 13,
        busy: 9,
        draw_max_us: Some(100),
        present_max_us: Some(55),
        probes: 4,
        recoveries: 1,
        ..Default::default()
    });
    s.comments.counts = simple_live_danmaku::Counts {
        no_track: 2,
        overflow: 3,
        too_wide: 5,
        invalid: 7,
        blocked: 11,
        ..Default::default()
    };
    for summary in [false, true] {
        s.reason = summary.then_some("user_close");
        let row = s.json("pattern", 0, Counts::default());
        assert_eq!(row["present_occluded_total"], 13);
        assert_eq!(row["present_still_drawing_total"], 9);
        assert_eq!(row["present_max_us"], 55);
        assert_eq!(row["visibility_probes_total"], 4);
        assert_eq!(row["visibility_recoveries_total"], 1);
        assert_eq!(row["danmaku_dropped"], 10);
        assert_eq!(row["danmaku_no_track"], 2);
        assert_eq!(row["danmaku_queue_overflow"], 3);
        assert_eq!(row["danmaku_too_wide"], 5);
        assert_eq!(row["danmaku_invalid"], 7);
        assert_eq!(row["danmaku_blocked"], 11);
    }
}

#[test]
fn visibility_evidence_is_cumulative_signed_and_null_before_any_probe() {
    let mut s = sample();
    let absent = s.json("no-renderer", 0, Counts::default());
    assert_eq!(
        absent.get("visibility_probe_busy_total"),
        Some(&serde_json::Value::Null)
    );
    s.display.presentation = Some(Presentation::default());
    let idle = s.json("no-probe", 0, Counts::default());
    assert_eq!(idle["visibility_probe_busy_total"], 0);
    for key in [
        "visibility_probe_last_hresult",
        "visibility_probe_last_result",
        "visibility_probe_last_us",
        "visibility_occlusion_last_us",
        "visibility_recovery_present_last_us",
    ] {
        assert_eq!(idle.get(key), Some(&serde_json::Value::Null));
    }
    let code = windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED.0;
    s.display.presentation = Some(Presentation {
        probes: 25,
        recoveries: 3,
        visibility: player_renderer::VisibilityStats {
            occluded: 8,
            busy: 7,
            held: 4,
            other: 2,
            errors: 1,
            last_hresult: Some(code),
            last_result: Some("error"),
            last_probe_us: Some(14),
            max_probe_us: Some(19),
            last_occlusion_us: Some(901_014),
            recovery_presents: 2,
            last_recovery_present_us: Some(7_800),
            recovery_pending: false,
        },
        ..Default::default()
    });
    for summary in [false, true] {
        s.reason = summary.then_some("decode_error");
        let row = s.json("pattern", 0, Counts::default());
        let sum: u64 = ["occluded", "busy", "held", "other", "errors"]
            .iter()
            .map(|name| {
                row[format!("visibility_probe_{name}_total")]
                    .as_u64()
                    .unwrap()
            })
            .sum();
        assert_eq!(
            row["visibility_probes_total"],
            sum + row["visibility_recoveries_total"].as_u64().unwrap()
        );
        assert_eq!(row["visibility_probe_last_hresult"], code);
        assert_eq!(row["visibility_probe_last_result"], "error");
        assert_eq!(row["visibility_probe_last_us"], 14);
        assert_eq!(row["visibility_probe_max_us"], 19);
        assert_eq!(row["visibility_occlusion_last_us"], 901_014);
        assert_eq!(row["visibility_recovery_presents_total"], 2);
        assert_eq!(row["visibility_recovery_pending"], false);
        assert_eq!(row["visibility_recovery_present_last_us"], 7_800);
    }
}

#[test]
fn discontinuity_is_signed_and_does_not_replace_the_raw_media_position() {
    let mut s = sample();
    let mut audio = player_audio::Snapshot::default();
    audio.us = Some(-20_000);
    audio.discontinuity_us = -3_000_000;
    s.sound = Some((audio, Default::default()));
    for summary in [false, true] {
        s.reason = summary.then_some("user_close");
        let row = s.json("local", 0, Counts::default());
        assert_eq!(row["audio_discontinuity_us"], -3_000_000);
        assert_eq!(row["audio_us"], -20_000);
        assert_eq!(row["av_samples"], 0);
    }
}

#[test]
fn effect_selection_and_frame_counts_round_trip_in_metrics() {
    let mut s = sample();
    s.display.menu = true;
    s.display.effect_open = true;
    s.comments.applied.effect = simple_live_danmaku::Effect::None;
    s.comments.effect_frames = [2, 3, 4, 5];
    s.comments.frames = 14;
    s.comments.edge_glyphs = 28;
    let row = s.json("effects", 0, Counts::default());
    assert_eq!(row["danmaku_effect"], "none");
    assert_eq!(row["danmaku_effect_menu"], true);
    assert_eq!(row["danmaku_duration_s"], 10);
    assert_eq!(row["danmaku_edge_glyphs"], 28);
    assert_eq!(row["danmaku_outline_frames"], 2);
    assert_eq!(row["danmaku_shadow_frames"], 3);
    assert_eq!(row["danmaku_projection_frames"], 4);
    assert_eq!(row["danmaku_borderless_frames"], 5);
}

#[test]
fn live_first_presented_does_not_consume_overlay_or_display_samples() {
    let mut s = sample();
    let report = s.live.get_or_insert_default();
    report.event = Some("first_presented");
    s.local = Some(Counts {
        first_presented: Some(-1035),
        ..Default::default()
    });
    let event = s.json("a", 0, Counts::default());
    assert_eq!(event["kind"], "live_event");
    assert_eq!(event["first_presented_pts_us"], -1035);
    assert!(event.get("compose_peak_video_api_ms").is_none());
    s.adapter = Some("synthetic adapter".into());
    s.visible = 8;
    s.comments.frames = 37;
    s.perf.frames = 44;
    s.screenshot_reads = [1, 2];
    s.display.dxgi = (Some(71), Some(53));
    assert_eq!(event, s.json("a", 0, Counts::default()));
}

#[test]
fn measured_quantiles_and_wake_gate_counts_are_separate() {
    let mut s = sample();
    s.perf.p99 = Some(19.);
    s.perf.steady_p99 = Some(2.);
    s.perf.video_only_p99_ms = Some(1.);
    s.display.activity.wake_gate_checks = 7;
    s.display.activity.wake_gate_submitted = 3;
    s.display.activity.backlog_checks = 9;
    s.display.activity.backlog_submitted = 6;
    let start = std::time::Instant::now();
    let [setup, armed, output, done] = [1, 2, 5, 6].map(|v| start + Duration::from_millis(v));
    s.display
        .activity
        .record_first(start, setup, armed, output, done);
    let row = s.json("a", 0, Counts::default());
    assert_eq!(row["compose_p99_ms"], 19.0);
    assert_eq!(row["compose_steady_p99_ms"], 2.0);
    assert_eq!(row["video_only_p99_ms"], 1.0);
    assert_eq!(row["video_wake_gate_checks"], 7);
    assert_eq!(row["video_wake_gate_submitted"], 3);
    assert_eq!(row["video_backlog_checks"], 9);
    assert_eq!(row["video_backlog_submitted"], 6);
    assert_eq!(row["first_events_ms"], 4.);
    assert_eq!(row["first_power_ms"], 3.);
    assert_eq!(row["first_output_ms"], 1.);
    assert_eq!(row["video_timer_gate_submitted"], 0);
}

#[test]
fn peak_breakdowns_keep_unobserved_paths_null_and_attempts_separate() {
    use super::super::perf::VideoTimes;
    let mut s = sample();
    let empty = s.json("a", 0, Counts::default());
    for field in [
        "compose_p99_ms",
        "compose_steady_p99_ms",
        "video_only_p99_ms",
        "compose_peak_video_api_ms",
        "compose_peak_video_local_state_ms",
        "compose_peak_video_session_state_ms",
        "video_only_peak_state_ms",
        "video_only_peak_local_state_ms",
        "video_only_peak_session_state_ms",
        "video_only_peak_total_ms",
    ] {
        assert_eq!(empty.get(field), Some(&serde_json::Value::Null));
    }
    s.perf.attribution.peak_frame = 2;
    s.perf.attribution.peak_video = VideoTimes {
        total: Duration::from_millis(12),
        prepare: Duration::from_millis(1),
        api: Duration::from_millis(6),
        local_state_ns: 1_500_000,
        session_state_ns: 500_000,
        path: Some("d3d11_redraw"),
    };
    s.perf.attribution.direct_peak_frame = 6;
    s.perf.attribution.direct_peak = VideoTimes {
        total: Duration::from_millis(5),
        prepare: Duration::from_millis(4),
        ..Default::default()
    };
    let row = s.json("a", 0, Counts::default());
    assert_eq!(row["compose_peak_video_path"], "d3d11_redraw");
    assert_eq!(row["compose_peak_video_api_ms"], 6.0);
    assert_eq!(row["compose_peak_video_state_ms"], 2.0);
    assert_eq!(row["compose_peak_video_local_state_ms"], 1.5);
    assert_eq!(row["compose_peak_video_session_state_ms"], 0.5);
    assert_eq!(row["compose_peak_video_other_ms"], 3.0);
    assert_eq!(row["video_only_peak_frame"], 6);
    assert_eq!(row["video_only_peak_total_ms"], 5.0);
    assert_eq!(row["video_only_peak_prepare_ms"], 4.0);
    assert_eq!(row["video_only_peak_api_ms"], 0.0);
    assert_eq!(row["video_only_peak_other_ms"], 1.0);
    assert!(row["video_only_peak_path"].is_null());
    assert!(row["video_only_peak_local_state_ms"].is_null());
    assert!(row["video_only_peak_session_state_ms"].is_null());
    s.perf.attribution.peak_video.path = Some("pattern");
    let pattern = s.json("a", 0, Counts::default());
    assert_eq!(pattern["compose_peak_video_state_ms"], 2.0);
    assert!(pattern["compose_peak_video_local_state_ms"].is_null());
    assert!(pattern["compose_peak_video_session_state_ms"].is_null());
}

#[test]
fn sample_delta_and_summary_total_are_distinct() {
    let mut s = sample();
    assert_eq!(s.json("a", 12, Counts::default())["pattern_submits"], 5);
    s.reason = Some("time_limit");
    let summary = s.json("a", 12, Counts::default());
    assert_eq!(summary["pattern_submits"], 17);
    assert!(summary["first_setup_ms"].is_null());
    assert!(summary["presented_unique"].is_null());
    assert!(summary["readbacks"].is_null());
    let last = Counts {
        decoded: 10,
        presented: 9,
        uploads: 9,
        ..Default::default()
    };
    s.local = Some(Counts {
        decoded: 16,
        presented: 15,
        uploads: 15,
        ..Default::default()
    });
    assert_eq!(s.json("a", 12, last)["decoded"], 16);
    s.reason = None;
    let interval = s.json("a", 12, last);
    assert_eq!(interval["video_submits"], 5);
    assert_eq!(interval["presented_unique"], 6);
    assert_eq!(interval["software_uploads"], 6);
    assert!(interval["pattern_submits"].is_null());
}
