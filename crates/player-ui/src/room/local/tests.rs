#[test]
fn hidden_frames_advance_the_decode_cursor_without_becoming_presentations() {
    let counts = super::Counts {
        presented: 9,
        late: 2,
        hidden: 3,
        occluded: 2,
        discarded: 4,
        ..Default::default()
    };
    assert_eq!(counts.consumed(), 14);
}

#[test]
fn slow_high_rate_only_requires_extra_check_when_behind() {
    let mut t = Timeline {
        duration: 16_000,
        due: 1_867_000,
        ..Timeline::default()
    };
    assert!(!t.backlogged(1_883_536));
    t.slow_wakes = 3;
    assert!(!t.backlogged(1_878_999));
    assert!(t.backlogged(1_879_000));
    assert!(t.backlogged(1_883_536));
    t.duration = 33_333;
    assert!(!t.backlogged(1_910_000));
}

#[test]
#[ignore = "DevKit av.flv 真实解码队列，仅按已记录时钟重放，不调用 GPU"]
fn preview18_frames_109_and_114_recheck_real_queue_before_replacement() {
    let workers = Workers::default();
    let mut p = Playback::start(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/fixtures/av.flv"),
        DecoderMode::Software,
        None,
        Backend::Software,
        workers.clone(),
    )
    .unwrap();
    let limit = Instant::now() + Duration::from_secs(5);
    let at = Duration::from_micros;
    for i in 1..=115 {
        // 只给真实解码线程供帧，不把队列到达时间冒充 RDP 复现。
        while p.pending.is_none() && !p.receive(None).unwrap() {
            assert!(Instant::now() < limit);
            thread::yield_now();
        }
        p.clock.slow_wakes = 3;
        if i == 109 {
            assert_eq!(p.clock.due, 1_800_000);
            assert!(p.clock.late(1_819_931));
            assert!(p.assist_due(at(1_805_614)).unwrap());
            assert_eq!(p.pending.as_ref().unwrap().pts_us(), Some(1_833_000));
        }
        if i == 114 {
            assert_eq!(p.clock.due, 1_883_000);
            assert!(p.clock.late(1_914_056));
            assert!(!p.successor_due(at(1_882_999)).unwrap());
            assert!(p.successor_due(at(1_887_536)).unwrap());
            assert_eq!(p.pending.as_ref().unwrap().pts_us(), Some(1_916_000));
        }
        drop(p.pending.take().unwrap());
        p.stream.as_ref().unwrap().consumed();
    }
    assert_eq!(p.counts.late, 0);
    assert_eq!(p.counts.presented, 0);
    drop(p);
    workers.join().unwrap();
}

#[test]
fn high_frame_rate_video_drives_overlay() {
    let mut t = super::Timeline::default();
    t.advance(Some(0), 16667);
    assert_eq!(
        t.next_overlay(Duration::ZERO, Duration::ZERO),
        Duration::from_millis(28)
    );
    t.advance(Some(16667), 33333);
    assert_eq!(
        t.next_overlay(Duration::ZERO, Duration::ZERO),
        Duration::from_micros(12_500)
    );
}

#[test]
fn overlay_keeps_sixty_updates_across_refresh_rates_and_callback_jitter() {
    let clock = Timeline {
        duration: 33_333,
        ..Timeline::default()
    };
    for hz in [60, 75, 90, 120, 144, 165] {
        // 60 Hz 从偏晚的回调起算，之后交替提前和延后 2 ms。
        let jitter = Duration::from_millis(if hz == 60 { 2 } else { 0 });
        let mut due = clock.next_overlay(jitter, Duration::ZERO);
        let mut frames = 0;
        for tick in 1..=hz * 10 {
            let vsync = Duration::from_secs(tick) / hz as u32;
            let at = if tick % 2 == 1 {
                vsync - jitter
            } else {
                vsync + jitter
            };
            if at >= due {
                frames += 1;
                due = clock.next_overlay(at, due);
            }
        }
        assert_eq!(frames, 600, "{hz} Hz");
    }
}

#[test]
fn overlay_reanchors_after_idle_or_clock_reset_but_not_early_video() {
    let clock = Timeline::default();
    let ms = Duration::from_millis;
    assert_eq!(clock.next_overlay(ms(12), ms(15)), ms(15));
    let first = clock.next_overlay(ms(0), ms(0));
    assert_eq!(clock.next_overlay(ms(900), ms(15)), ms(900) + first);
    assert_eq!(clock.next_overlay(ms(0), ms(915)), first);
}

use super::*;
use std::thread;

#[test]
fn presentation_boundaries() {
    for (us, limit) in [(16_667, 50_000), (33_333, 66_666)] {
        let mut t = Timeline::default();
        t.advance(Some(-us), us);
        assert!(t.ready(0));
        t.advance(Some(0), us);
        assert!(!t.ready(us - us / 2 - 1));
        assert!(t.ready(us - us / 2));
        assert!(!t.late(us + limit));
        assert!(t.late(us + limit + 1));
    }
}

#[test]
fn persistent_slow_wakes_keep_video_near_audio_without_changing_normal_tolerance() {
    let mut t = Timeline::default();
    t.advance(Some(0), 16_667);
    for us in [0, 31_250, 62_500] {
        t.wake(Duration::from_micros(us));
        assert_eq!(t.late_limit(), 50_000);
    }
    t.wake(Duration::from_micros(93_750));
    assert!(!t.late(16_667));
    assert!(t.late(16_668));
    for us in [110_417, 141_667, 172_917, 500_000] {
        t.wake(Duration::from_micros(us));
        assert_eq!(t.late_limit(), 50_000);
    }
}

#[test]
fn estimate_requires_two_adjacent_valid_intervals() {
    let mut t = Timeline::default();
    for (pts, pair) in [
        (Some(0), None),
        (Some(12), None),
        (Some(28), Some(28000)),
        (Some(124), None),
        (Some(136), None),
        (Some(152), Some(28000)),
        (None, None),
        (Some(180), None),
        (Some(4), None),
        (Some(20), None),
        (Some(32), Some(28000)),
    ] {
        t.advance(pts.map(|ms: i64| ms * 1000), 16_000);
        assert_eq!(t.pair_us, pair);
    }
}

#[test]
fn variable_pts_never_replaces_with_a_frame_before_its_timestamp() {
    // 真实迟到事件的相对时间，去掉直播 PTS 起点。
    let mut t = Timeline {
        previous: Some(111_000),
        due: 111_000,
        duration: 16_000,
        slow_wakes: 3,
        ..Default::default()
    };
    assert!(t.late(129_601));
    assert_eq!(t.successor_due(Some(133_000)), 133_000);
    assert!(t.successor_due(Some(133_000)) > 129_601);
    assert_eq!(t.due, 111_000);
    for pts in [
        Some(133_000),
        None,
        Some(151_000),
        Some(-1),
        Some(i64::MAX),
        Some(i64::MIN),
    ] {
        let predicted = t.successor_due(pts);
        t.advance(pts, 16_667);
        assert_eq!(predicted, t.due);
    }
    assert_eq!(t.reanchors, 3);
}

#[test]
#[ignore = "需要 DevKit av.flv，仅软件解码，复现第 124 帧队首及主时钟时序"]
fn resume_frame_124_keeps_the_real_successor_until_its_pts() {
    let workers = Workers::default();
    let mut p = Playback::start(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/fixtures/av.flv"),
        DecoderMode::Software,
        None,
        Backend::Software,
        workers.clone(),
    )
    .unwrap();
    let limit = Instant::now() + Duration::from_secs(4);
    // 只推进队列，不调用呈现 API。真实视频首帧 PTS 为 33 ms。
    for _ in 0..123 {
        while !p.receive(None).unwrap() {
            assert!(Instant::now() < limit);
            thread::yield_now();
        }
        drop(p.pending.take().unwrap());
        p.stream.as_ref().unwrap().consumed();
    }
    p.clock.slow_wakes = 2;
    let at = Duration::from_micros;
    assert!(!p.resume_successor_due(at(2_038_035)).unwrap());
    while !p.resume_successor_due(at(2_053_827)).unwrap() {
        assert!(Instant::now() < limit);
        thread::yield_now();
    }
    assert_eq!(p.clock.due, 2_050_000);
    assert_eq!(p.pending.as_ref().unwrap().pts_us(), Some(2_083_000));
    // 复查时强制模拟设备读数回退，不使用常规的半帧提前量。
    assert!(!p.successor_due(at(2_049_999)).unwrap());
    assert!(p.successor_due(at(2_058_111)).unwrap());
    assert_eq!(p.counts.late, 0);
    assert_eq!(p.counts.presented, 0);
    p.clock.slow_wakes = 3;
    assert_eq!(p.clock.late_limit(), 16_000);
    assert!(p.clock.late(2_069_305));
    assert_eq!(p.clock.successor_due(Some(2_100_000)), 2_067_000);
    drop(p);
    workers.join().unwrap();
}

#[test]
#[ignore = "需要 DevKit 短样本，模拟可变帧间隔与上传后暂忙"]
fn preview_retains_the_slot_and_uploaded_frame_until_successor_is_due() {
    let workers = Workers::default();
    let mut p = Playback::start(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/fixtures/av.flv"),
        DecoderMode::Software,
        None,
        Backend::Software,
        workers.clone(),
    )
    .unwrap();
    let limit = Instant::now() + Duration::from_secs(3);
    while !p.ready(Duration::ZERO).unwrap() {
        assert!(Instant::now() < limit);
        thread::yield_now();
    }
    let first = p.pending.as_ref().unwrap().pts_us().unwrap();
    p.clock.duration = 10_000;
    p.clock.slow_wakes = 3;
    p.yuv_uploaded = true;
    while !p.stream.as_ref().unwrap().holding_future_frame() {
        assert!(p.assist_due(Duration::from_micros(12_000)).unwrap());
        assert!(Instant::now() < limit);
        assert_eq!(p.counts.late, 0);
        thread::yield_now();
    }
    for _ in 0..4 {
        assert!(p.assist_due(Duration::from_micros(15_999)).unwrap());
        assert!(p.yuv_uploaded);
        assert_eq!(p.pending.as_ref().unwrap().pts_us(), Some(first));
        assert_eq!(p.counts.late, 0);
    }
    assert!(p.assist_due(Duration::from_micros(17_000)).unwrap());
    let second = p.pending.as_ref().unwrap().pts_us().unwrap();
    assert!((16_000..=17_000).contains(&(second - first)));
    assert_eq!(p.counts.late, 1);
    assert_eq!(p.counts.future_holds, 1);
    assert!(!p.yuv_uploaded);
    drop(p);
    workers.join().unwrap();
}

#[test]
fn common_jump_keeps_the_new_video_frame_due_without_masking_normal_lateness() {
    use super::super::sound::Origin;
    for jump in [5_000_000, -3_000_000] {
        let mut audio = player_audio::Snapshot::default();
        let first = 3_000_000;
        let origin = Origin::new(first, &audio);
        let mut video = Timeline::default();
        let period = 20_000;
        for i in 0..100 {
            video.advance(Some(first + i * period), period);
        }
        let next = first + 100 * period + jump;
        let expected = video.successor_due(Some(next));
        video.advance(Some(next), period);
        assert_eq!(
            (expected, video.due, video.reanchors),
            (2_000_000, 2_000_000, 1)
        );
        audio.discontinuity_us = jump;
        let now = next - origin.at(&audio);
        assert!(
            video.ready(now) && !video.late(now),
            "jump={jump} now={now} due={}",
            video.due
        );
        assert_eq!(now, video.due);
        assert!(!video.ready(now - period / 2 - 1));
        assert!(video.late(now + 50_001));
        video.advance(None, period);
        assert_eq!(video.due, now + period);
        let after = next + period * 2;
        video.advance(Some(after), period);
        assert_eq!(video.due, after - origin.at(&audio));
        // 同文件硬解回退时位置从下一帧重新计时，不得再次扣除旧段的跳变。
        assert_eq!(Origin::new(after, &audio).at(&audio), after);
    }
}

#[test]
fn two_old_frames_before_audio_boundary_stay_due_without_false_lateness() {
    use super::super::sound::Origin;
    let mut cases = Vec::new();
    for jump in [990_000, -400_000] {
        let mut audio = player_audio::Snapshot::default();
        let mut origin = Origin::new(0, &audio);
        let mut video = Timeline::default();
        for n in 0..199 {
            video.advance(Some(20_000 * n), 20_000);
        }
        let start = 4_000_000 + jump;
        audio.last_change = player_audio::SegmentChange {
            serial: 1,
            end_us: 4_000_000,
            start_us: start,
        };
        audio.discontinuity_us = audio.last_change.accounted_us();
        let change = video.preview_boundary(Some(3_980_000), 20_000, Some(start));
        let mut preview = origin;
        preview.video_frame(Some(start), change);
        let now = start - preview.align(&audio);
        cases.push((video.ready(now), video.late(now), now));
        // 预看不移动时钟原点。真正推进两帧后，同一个音频段也只能折叠一次。
        for pts in [3_980_000, start] {
            origin.video_frame(Some(pts), video.change(Some(pts)));
            video.advance(Some(pts), 20_000);
        }
        assert_eq!(start - origin.align(&audio), 4_000_000);
        assert_eq!(start - origin.align(&audio), 4_000_000);
    }
    assert_eq!(cases, [(true, false, 4_000_000); 2]);
}

#[test]
fn second_boundary_uses_the_intervening_duration_and_requires_known_pts() {
    let mut video = Timeline::default();
    video.advance(Some(3_960_000), 20_000);
    let first = Some(3_980_000);
    let second = Some(3_600_000);
    let change = video.preview_boundary(first, 17_000, second).unwrap();
    assert_eq!((change.end, change.start), (3_997_000, 3_600_000));
    assert!(video.preview_boundary(None, 17_000, second).is_none());
    assert!(video.preview_boundary(first, 17_000, None).is_none());
    assert!(
        video
            .preview_boundary(first, 17_000, Some(4_000_000))
            .is_none()
    );
    assert_eq!(video.previous, Some(3_960_000));
    assert_eq!(video.reanchors, 0);
}

#[test]
#[ignore = "需要 short.flv，验证真实软件解码预看共用三个名额，直至 EOF"]
fn preview_boundary_keeps_three_slots_and_fifo_until_end() {
    let workers = Workers::default();
    let mut p = Playback::start(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/fixtures/short.flv"),
        DecoderMode::Software,
        None,
        Backend::Software,
        workers.clone(),
    )
    .unwrap();
    let limit = Instant::now() + Duration::from_secs(3);
    let mut full = false;
    let mut terminal_after_frame = false;
    while p.end.is_none() {
        assert!(Instant::now() < limit);
        if !p.receive(None).unwrap() {
            thread::yield_now();
            continue;
        }
        let pending = p.pending.as_ref().unwrap().pts_us();
        loop {
            assert!(Instant::now() < limit);
            assert!(p.peek_boundary().unwrap().is_none());
            if p.deferred_end.is_some() {
                terminal_after_frame |= p.boundary_next.is_some();
                break;
            }
            if p.stream.as_ref().unwrap().holding_future_frame() {
                assert!(p.boundary_next.is_some());
                full = true;
                break;
            }
            thread::yield_now();
        }
        for _ in 0..3 {
            assert!(p.peek_boundary().unwrap().is_none());
            assert_eq!(p.pending.as_ref().unwrap().pts_us(), pending);
            assert!(p.snapshot().decoded <= p.counts.consumed() + 3);
            if p.boundary_next.is_some() {
                assert!(!p.receive(Some(i64::MIN)).unwrap());
            }
        }
        drop(p.pending.take().unwrap());
        p.stream.as_ref().unwrap().consumed();
        p.counts.hidden += 1;
    }
    assert!(full && terminal_after_frame);
    assert_eq!(p.counts.late, 0);
    assert_eq!(p.counts.backwards, 0);
    assert_eq!(p.counts.hidden, p.end.as_ref().unwrap().frames);
    assert!(p.boundary_next.is_none() && p.deferred_end.is_none());
    drop(p);
    workers.join().unwrap();
}

#[test]
fn paired_segment_boundaries_keep_short_resets_and_real_lateness_separate() {
    use super::super::sound::Origin;
    for (video_jump, audio_jump) in [
        (-400_000, -400_000),
        (990_000, 990_000),
        (5_000_000, 4_980_000),
        (-3_000_000, -2_980_000),
    ] {
        let mut audio = player_audio::Snapshot::default();
        let mut origin = Origin::new(0, &audio);
        let mut video = Timeline::default();
        for n in 0..200 {
            video.advance(Some(20_000 * n), 20_000);
        }
        let next = 4_000_000 + video_jump;
        audio.last_change = player_audio::SegmentChange {
            serial: 1,
            end_us: 4_000_000,
            start_us: 4_000_000 + audio_jump,
        };
        audio.discontinuity_us = audio.last_change.accounted_us();
        origin.video_frame(Some(next), video.change(Some(next)));
        video.advance(Some(next), 20_000);
        let now = next - origin.align(&audio);
        assert_eq!(now, video.due, "video={video_jump} audio={audio_jump}");
        assert!(!video.late(now + 50_000));
        assert!(video.late(now + 50_001));
    }
}

#[test]
fn video_only_jump_never_offsets_continuous_audio_or_the_silent_clock() {
    use super::super::sound::Origin;
    let audio = player_audio::Snapshot::default();
    let origin = Origin::new(-20_000, &audio);
    let mut video = Timeline::default();
    for (i, pts) in [-20_000, 0, 5_020_000, 5_040_000, 60_000, 80_000]
        .into_iter()
        .enumerate()
    {
        let wall = i as i64 * 20_000;
        let now = wall - 20_000 - origin.at(&audio);
        assert_eq!(now, wall);
        assert_eq!(video.successor_due(Some(pts)), now);
        video.advance(Some(pts), 20_000);
        assert_eq!(video.due, now);
        assert!(video.ready(now) && !video.late(now));
    }
    assert_eq!(video.reanchors, 2);
}

#[test]
fn pts_gap_and_reanchor() {
    let mut t = Timeline::default();
    for pts in [Some(-20), None, Some(20), Some(10), Some(i64::MAX)] {
        t.advance(pts, 20);
    }
    assert_eq!(t.due, 80);
    assert_eq!(t.reanchors, 2);
}

#[test]
#[ignore = "需要 DevKit 短样本，模拟已上传后交换链暂忙，直到 EOF"]
fn busy_retry_replaces_expired_upload_but_preserves_tail() {
    let workers = Workers::default();
    let mut p = Playback::start(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/fixtures/av.flv"),
        DecoderMode::Software,
        None,
        Backend::Software,
        workers.clone(),
    )
    .unwrap();
    let perf = Composition::new(true);
    p.trace_lateness(&perf, Instant::now(), 1, None);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let late = Duration::from_secs(30);
    while !p.ready(Duration::ZERO).unwrap() {
        assert!(std::time::Instant::now() < deadline);
        thread::yield_now();
    }
    p.yuv_uploaded = true;
    assert!(p.ready(Duration::ZERO).unwrap() && p.yuv_uploaded);
    while p.end.is_none() {
        let before = p.counts.late;
        assert!(p.ready(late).unwrap());
        assert!(p.counts.late <= before + 2);
        let events = perf.take_lateness();
        assert_eq!(events.overflow, 0);
        assert_eq!(
            events.json().as_array().unwrap().len() as u64,
            p.counts.late - before
        );
        if p.counts.late != before {
            assert!(!p.yuv_uploaded);
            p.yuv_uploaded = true;
        }
        assert!(std::time::Instant::now() < deadline);
        thread::yield_now();
    }
    assert!(p.counts.late > 0);
    assert_eq!(p.end.as_ref().unwrap().frames, p.counts.late + 1);
    assert!(p.ready(late).unwrap() && p.yuv_uploaded);
    assert!(p.pending.is_some());
    assert_eq!(perf.take_lateness().json(), serde_json::json!([]));
    assert_eq!(p.finished(late).unwrap(), None);
    drop(p);
    workers.join().unwrap();
}

#[test]
#[ignore = "需要 DevKit 样本，独占检查使用本次私有副本"]
fn close_with_full_queue_releases_file() {
    use std::{fs::File, os::windows::fs::OpenOptionsExt, time::Instant};
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/fixtures/av.flv");
    // 直播测试源也会读取 av.flv。只对从未共享给服务器的副本测试独占打开。
    let path = fixture.with_file_name(format!(
        "exclusive-{}-{}.flv",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::io::copy(
        &mut File::open(fixture).unwrap(),
        &mut File::create_new(&path).unwrap(),
    )
    .unwrap();
    for _ in 0..10 {
        let workers = Workers::default();
        let mut playback = Playback::start(
            path.clone(),
            DecoderMode::Software,
            None,
            Backend::Software,
            workers.clone(),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !playback.ready(Duration::ZERO).unwrap() || playback.snapshot().decoded < 3 {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        // 一帧待展示，另两帧均可直接读取，第四帧须等待前面的名额归还。
        thread::sleep(Duration::from_millis(10));
        assert_eq!(playback.snapshot().decoded, 3);
        drop(playback);
        while !workers.is_finished() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        workers.join().unwrap();
        drop(
            File::options()
                .read(true)
                .share_mode(0)
                .open(&path)
                .unwrap(),
        );
    }
    std::fs::remove_file(path).unwrap();
}
