use super::*;
const NONE: i64 = av::AV_NOPTS_VALUE;
const BASE: av::AVRational = av::AVRational {
    num: 1,
    den: 90_000,
};

fn packet(pts: i64, dts: i64, duration: i64) -> Packet {
    let pkt = Packet::allocate().unwrap();
    // SAFETY: 测试独占 av_packet_alloc 返回的包，只写合成时序，不访问载荷。
    unsafe {
        (*pkt.0).pts = pts;
        (*pkt.0).dts = dts;
        (*pkt.0).duration = duration;
    }
    pkt
}

#[test]
fn missing_timestamps_after_lane_drains_do_not_block_the_other_decoder() {
    crate::versions().unwrap();
    for lane in [0, 1] {
        let mut q = State::default();
        // 6 s 前后的音视频，另一轨还有 40 ms 未消费。同轨已解空。
        let other = q
            .prepare(1 - lane, packet(540_000, 540_000, 3_600), BASE, NONE)
            .unwrap();
        assert!(q.admit(1 - lane, other).is_ok());
        let first = q
            .prepare(lane, packet(541_800, 540_000, 1_800), BASE, NONE)
            .unwrap();
        assert!(q.admit(lane, first).is_ok());
        drop(q.take(lane).unwrap());
        for n in 1..=3 {
            let missing = q
                .prepare(lane, packet(NONE, NONE, 1_800), BASE, NONE)
                .unwrap();
            let span = q.span(Some((missing.begin, missing.end)));
            assert_eq!(span, 40_000.max((n + 1) * 20_000));
            assert_eq!(missing.begin, 6_000_000 + n as i64 * 20_000);
            assert!(q.admit(lane, missing).is_ok());
            let out = q.take(lane).unwrap();
            assert_eq!(
                (out.data().unwrap().pts, out.data().unwrap().dts),
                (NONE, NONE)
            );
        }
        drop(q.take(1 - lane).unwrap());
        assert_eq!((q.stats.packets, q.stats.span_us), (0, 0));
    }
}

#[test]
fn missing_timestamps_on_audio_return_use_active_video_not_the_old_epoch() {
    crate::versions().unwrap();
    let mut q = State::default();
    let first = q
        .prepare(1, packet(90_000, NONE, 1_800), BASE, NONE)
        .unwrap();
    assert!(q.admit(1, first).is_ok());
    drop(q.clear_lane(1));
    let video = q
        .prepare(0, packet(720_000, NONE, 1_800), BASE, NONE)
        .unwrap();
    assert!(q.admit(0, video).is_ok());
    let new = q
        .prepare(1, packet(NONE, NONE, 1_800), BASE, 90_000)
        .unwrap();
    assert_eq!(q.span(Some((new.begin, new.end))), 40_000);
    assert!(q.admit(1, new).is_ok());
    // 真实 PTS 不能为了入队被平移。此处时间差确实超过预算。
    let jump = q
        .prepare(1, packet(90_000, NONE, 1_800), BASE, NONE)
        .unwrap();
    assert!(q.admit(1, jump).is_err());
    let following = q.prepare(1, packet(NONE, NONE, 1_800), BASE, NONE).unwrap();
    assert_eq!(following.begin, 8_040_000);
}

#[test]
#[ignore = "读取本地合成 av.flv 的轨道时基，向分流器投递合成包，不打开网络"]
fn fixture_missing_timestamps_keep_push_pop_moving_across_audio_suspension() {
    use crate::input::Input;
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/fixtures/av.flv");
    let input = Input::open(&path).unwrap();
    let (video, audio) = (input.select(false).unwrap(), input.select(true).unwrap());
    for stream in [&video, &audio] {
        assert_eq!((stream.time_base.num, stream.time_base.den), (1, 1000));
    }
    let q = Shared::new(Arc::default(), false);
    q.publish(video, Ok(audio));
    let cancel = AtomicBool::new(false);
    let old = q.audio_lane().unwrap();
    q.push(Lane::Video, packet(6_000, 6_000, 40)).unwrap();
    q.push(old, packet(6_000, 6_000, 20)).unwrap();
    drop(q.pop(true, &cancel).unwrap().unwrap());
    q.push(old, packet(NONE, NONE, 20)).unwrap();
    assert_eq!(q.snapshot().span_us, 40_000);
    q.suspend_audio();
    drop(q.pop(false, &cancel).unwrap().unwrap());
    q.push(Lane::Video, packet(12_000, NONE, 20)).unwrap();
    q.resume_audio(&cancel);
    q.push(old, packet(6_040, NONE, 20)).unwrap();
    q.push(q.audio_lane().unwrap(), packet(NONE, NONE, 20))
        .unwrap();
    let at = q.snapshot();
    assert_eq!((at.packets, at.peak_span_us), (2, 40_000));
    let delivered = q.pop(true, &cancel).unwrap().unwrap();
    assert_eq!(delivered.data().unwrap().pts, NONE);
    assert_eq!(delivered.data().unwrap().dts, NONE);
    drop(q.pop(false, &cancel).unwrap().unwrap());
    let end = q.snapshot();
    assert_eq!((end.packets, end.bytes, end.span_us), (0, 0, 0));
}

#[test]
fn unknown_start_is_relative_only_until_the_first_real_timestamp() {
    crate::versions().unwrap();
    for timestamp in [720_000, -360_000] {
        let mut q = State::default();
        let first = q.prepare(1, packet(NONE, NONE, 1_800), BASE, NONE).unwrap();
        assert!(q.admit(1, first).is_ok());
        // 无任何可用起点，先入队的 20 ms 无时间戳包不应卡住整个分流器。
        let next = q
            .prepare(0, packet(timestamp, NONE, 1_800), BASE, NONE)
            .unwrap();
        let t = next.begin;
        assert!(q.admit(0, next).is_ok());
        assert_eq!((q.stats.packets, q.stats.span_us), (2, 40_000));
        let audio = q.prepare(1, packet(NONE, NONE, 1_800), BASE, NONE).unwrap();
        assert_eq!(audio.begin, t);
        let back = q
            .prepare(0, packet(timestamp - 270_000, NONE, 1_800), BASE, NONE)
            .unwrap();
        assert!(q.admit(0, back).is_err());
    }
}

#[test]
fn duration_budget_cannot_be_truncated_by_timestamp_overflow() {
    crate::versions().unwrap();
    let q = State::default();
    let base = av::AVRational {
        num: 1,
        den: 1_000_000,
    };
    for duration in [20_000, 2_000_001] {
        let entry = q.prepare(0, packet(i64::MAX - 1, NONE, duration), base, NONE);
        assert_eq!(entry.err().unwrap().kind, "invalid_input");
    }
}

#[test]
fn missing_timestamps_at_start_preserve_the_signed_track_origin() {
    crate::versions().unwrap();
    let q = State::default();
    let first = q
        .prepare(0, packet(NONE, NONE, 1_800), BASE, -360_000)
        .unwrap();
    assert_eq!((first.begin, first.end), (-4_000_000, -3_980_000));
}

fn item(bytes: usize, time: i64) -> Entry {
    Entry {
        packet: Packet::allocate().unwrap(),
        bytes,
        begin: time,
        end: time,
        anchored: true,
    }
}

#[test]
fn hls_early_video_exit_releases_audio_backlog_but_eof_drains_it() {
    crate::versions().unwrap();
    for closed in [false, true] {
        let q = Shared::new(Arc::default(), true);
        assert!(q.lock().admit(0, item(1024, 0)).is_ok());
        assert!(q.lock().admit(1, item(512, 20_000)).is_ok());
        if closed {
            q.close(Err(network("eof", "合成的直播结束")));
        }
        q.disable(false);
        assert_eq!(q.stop.load(Ordering::Acquire), !closed);
        let expected = if closed { (1, 512) } else { (0, 0) };
        let snapshot = q.snapshot();
        assert_eq!((snapshot.packets, snapshot.bytes), expected);
        assert_eq!(
            q.pop(true, &AtomicBool::new(false)).unwrap().is_some(),
            closed
        );
        q.disable(true);
        assert_eq!(q.snapshot().bytes, 0);
    }
}

#[test]
fn ts_startup_never_filters_audio_other_containers_or_packets_after_sync() {
    crate::versions().unwrap();
    for (container, audio, skipped) in [
        ("flv", false, 0),
        ("fmp4", false, 0),
        ("mpegts", true, 0),
        ("mpegts", false, 1),
    ] {
        let q = Shared::new(Arc::new(AtomicBool::new(false)), false);
        q.container.set(container).unwrap();
        for flags in [0, av::AV_PKT_FLAG_KEY, 0] {
            let entry = item(1, 0);
            // SAFETY: 本测试独占刚分配的空包，只模拟头部标志，不送入解码器。
            unsafe { (*entry.packet.0).flags = flags };
            assert!(q.lock().admit(usize::from(audio), entry).is_ok());
        }
        q.close(Err(network("eof", "结束")));
        let mut packets = Vec::new();
        while let Some(packet) = q.pop(audio, &AtomicBool::new(false)).unwrap() {
            packets.push(packet.data().unwrap().flags);
        }
        assert_eq!(packets, [0, av::AV_PKT_FLAG_KEY, 0][skipped..]);
        let stats = q.snapshot();
        let d = stats.diagnostic;
        assert_eq!(d.video_packets, if audio { 0 } else { 3 });
        assert_eq!(d.first_video_key, (!audio).then_some(false));
        assert_eq!(d.key_packets, u64::from(!audio));
        assert_eq!(d.startup_skipped, skipped as u64);
        assert_eq!((d.stage, stats.bytes, stats.packets), (None, 0, 0));
    }
}

#[test]
fn ts_startup_budget_and_missing_random_access_point_are_diagnosable() {
    let mut d = Diagnostic::default();
    for _ in 0..MAX_PACKETS {
        assert!(!d.accept_video(true, false, 10).unwrap());
    }
    assert_eq!(
        d.accept_video(true, false, 10).unwrap_err().kind,
        "invalid_data"
    );
    assert_eq!(d.startup_skipped, MAX_PACKETS as u64);
    crate::versions().unwrap();
    let q = Shared::new(Arc::new(AtomicBool::new(false)), false);
    q.container.set("mpegts").unwrap();
    assert!(q.lock().admit(0, item(1, 0)).is_ok());
    q.close(Err(network("eof", "结束")));
    assert!(q.pop(false, &AtomicBool::new(false)).unwrap().is_none());
    assert_eq!(q.failure().unwrap().kind, "eof");
    assert_eq!(q.snapshot().diagnostic.stage, Some("video_sync"));
    assert_eq!(q.snapshot().diagnostic.startup_skipped, 1);
}

#[test]
fn diagnostics_preserve_first_error_stage_without_input_text() {
    let q = Shared::new(Arc::new(AtomicBool::new(false)), false);
    q.failure_at("read", &network("cancelled", "取消"));
    q.failure_at("read", &network("eof", "结束"));
    let error = MediaError::native("decode", av::AVERROR_INVALIDDATA);
    q.failure_at("video_send", &error);
    q.failure_at("video_decode", &error);
    let d = q.snapshot().diagnostic;
    assert_eq!(d.stage, Some("video_send"));
    assert_eq!(d.native_code, Some(av::AVERROR_INVALIDDATA));
}

#[test]
fn suspend_audio_releases_only_its_lane_and_rejects_stale_packets() {
    crate::versions().unwrap();
    let q = Shared::new(Arc::default(), false);
    let active = AtomicBool::new(false);
    let mut lane = q.audio_lane().unwrap();
    assert!(q.lock().admit(0, item(4, 100)).is_ok());
    for _ in 0..2 {
        assert!(q.lock().admit(1, item(MAX_BYTES - 4, 5100)).is_ok());
        assert_eq!(q.snapshot().span_us, 5000);
        q.suspend_audio();
        q.suspend_audio();
        assert!(q.audio_lane().is_none());
        assert!(!q.accepting(lane) && q.accepting(Lane::Video));
        let stats = q.snapshot();
        assert_eq!((stats.packets, stats.bytes, stats.span_us), (1, 4, 0));
        assert_eq!(stats.peak_bytes, MAX_BYTES);
        q.resume_audio(&active);
        let next = q.audio_lane().unwrap();
        // 读包/背压等待跨越了整个停用周期，不能仅按当前是否接收来判断。
        assert!(!q.accepting(lane) && q.accepting(next));
        q.push(lane, Packet::allocate().unwrap()).unwrap();
        assert_eq!(q.snapshot().packets, 1);
        lane = next;
    }
    assert!(q.pop(false, &active).unwrap().is_some());
    assert_eq!(q.snapshot().bytes, 0);
}

#[test]
fn suspended_lane_never_revives_a_closed_cancelled_or_disabled_input() {
    for reason in 0..5 {
        let q = Shared::new(Arc::default(), false);
        q.suspend_audio();
        let cancelled = AtomicBool::new(false);
        match reason {
            0 => q.close(Err(network("eof", "结束"))),
            1 => q.stop.store(true, Ordering::Release),
            2 => q.disable(true),
            3 => q.disable(false),
            _ => cancelled.store(true, Ordering::Release),
        }
        q.resume_audio(&cancelled);
        assert!(q.stopped(true) && q.audio_lane().is_none());
        assert!(q.pop(true, &cancelled).unwrap().is_none());
    }
}

#[test]
fn aggregate_budget_is_shared_between_tracks() {
    crate::versions().unwrap();
    let mut q = State::default();
    assert!(q.admit(0, item(MAX_BYTES - 1, -500)).is_ok());
    assert!(q.admit(1, item(2, 0)).is_err());
    assert!(q.admit(1, item(1, MAX_SPAN_US as i64 - 499)).is_err());
    assert!(q.admit(1, item(1, MAX_SPAN_US as i64 - 500)).is_ok());
    assert_eq!(q.stats.peak_bytes, MAX_BYTES);
    assert_eq!(q.stats.peak_span_us, MAX_SPAN_US);
    drop(q.take(0));
    for n in 1..MAX_PACKETS {
        assert!(q.admit(n % 2, item(1, MAX_SPAN_US as i64)).is_ok());
    }
    assert!(q.admit(1, item(1, MAX_SPAN_US as i64)).is_err());
    assert_eq!(q.stats.peak_packets, MAX_PACKETS);
    for lane in 0..=1 {
        while q.take(lane).is_some() {}
    }
    assert_eq!((q.stats.packets, q.stats.bytes, q.stats.span_us), (0, 0, 0));
}
