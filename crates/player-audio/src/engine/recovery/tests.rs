use super::*;
use std::sync::atomic::AtomicUsize;

fn state() -> Shared {
    Shared {
        commands: Commands::new().unwrap(),
        snapshot: Mutex::new(Snapshot {
            state: State::Rebuilding,
            us: Some(60_680),
            padding: 128,
            queued: 4410,
            ..Snapshot::default()
        }),
        video: AtomicI64::new(0),
        silent_cursor: AtomicI64::new(99_000_000),
        gain: AtomicU32::new(0),
        quit: AtomicBool::new(false),
        output: Arc::default(),
    }
}

fn lost() -> anyhow::Error {
    WindowsError::from_hresult(HRESULT::from_win32(ERROR_NOT_FOUND.0)).into()
}

#[test]
fn long_loss_releases_queue_before_probing_and_resumes_at_the_silent_cursor() {
    let shared = state();
    let suspended = Arc::new(AtomicUsize::new(0));
    let count = suspended.clone();
    let mut polls = 0;
    let mut wakes = 0;
    let selected = wait(
        &shared,
        Some(&move || {
            count.fetch_add(1, AcqRel);
            Ok(())
        }),
        lost(),
        || {
            polls += 1;
            match polls {
                1 => Err(lost()),
                2 => Ok(None),
                _ => Ok(Some("active".into())),
            }
        },
        |delay| {
            wakes += 1;
            assert_eq!(suspended.load(Acquire), 1);
            assert_eq!(delay, PROBE_INTERVAL);
            let s = shared.get();
            assert!(s.waiting_endpoint && s.state == State::Unavailable);
            assert_eq!((s.padding, s.queued, s.us), (0, 0, Some(60_680)));
            if wakes == 1 {
                assert_eq!(shared.silent_cursor.load(Acquire), i64::MIN);
            }
            shared
                .silent_cursor
                .store(60_680 + wakes * 1_000_000, Release);
        },
    )
    .unwrap();
    assert_eq!(selected.as_deref(), Some("active"));
    assert_eq!((wakes, polls), (3, 3));
    let s = shared.get();
    assert_eq!(
        (s.state, s.outages, s.recoveries, s.us),
        (State::Rebuilding, 1, 0, Some(3_060_680))
    );
    assert!(!s.waiting_endpoint && s.recovery_pending);
}

#[test]
fn missing_endpoint_never_keeps_a_non_suspendable_source_or_restarts_after_stop() {
    let shared = state();
    assert!(wait(&shared, None, lost(), || unreachable!(), |_| unreachable!()).is_err());
    let result = wait(
        &shared,
        Some(&|| Ok(())),
        lost(),
        || unreachable!(),
        |_| shared.quit.store(true, Release),
    )
    .unwrap();
    assert_eq!(result, None);
    let shared = state();
    let result = wait(
        &shared,
        Some(&|| Ok(())),
        lost(),
        || {
            shared.quit.store(true, Release);
            Ok(Some("obsolete".into()))
        },
        |_| {},
    )
    .unwrap();
    assert_eq!(result, None);
    assert!(!shared.get().recovery_pending);
}

#[test]
fn recovery_does_not_advance_during_pause_or_reuse_stale_position() {
    let shared = state();
    shared.commands.request(true);
    wait(
        &shared,
        Some(&|| Ok(())),
        lost(),
        || Ok(Some("same".into())),
        |_| {},
    )
    .unwrap();
    let s = shared.get();
    assert_eq!(s.us, Some(60_680));
    assert!(shared.commands.pause_request().is_some());
    assert_eq!((s.outages, s.recoveries), (1, 0));
}

// 不打开真实端点。生产填充循环和解码线程不变，只控制虚拟设备消费量及位置。
struct TestDevice<'a> {
    rate: u32,
    channels: u16,
    pause: Option<&'a Shared>,
    written: Vec<f32>,
    fail_start_after: Option<u64>,
    played: std::cell::Cell<u64>,
}

impl TestDevice<'_> {
    fn stereo(rate: u32) -> Self {
        Self {
            rate,
            channels: 2,
            pause: None,
            written: Vec::new(),
            fail_start_after: None,
            played: 0.into(),
        }
    }
}

impl wasapi::RenderDevice for TestDevice<'_> {
    fn format(&self) -> Format {
        Format {
            rate: self.rate,
            channels: self.channels,
            mask: if self.channels == 1 { 4 } else { 3 },
        }
    }
    fn capacity(&self) -> u32 {
        self.rate / 100
    }
    fn frequency(&self) -> u64 {
        u64::from(self.rate)
    }
    fn latency_us(&self) -> i64 {
        0
    }
    fn padding(&self) -> Result<u32> {
        Ok((self.written.len() / self.channels as usize) as u32 - self.played.get() as u32)
    }
    fn position(&self) -> Result<u64> {
        Ok(self.played.get())
    }
    fn wait(&self, _command: &wasapi::Event, _ms: u32) -> Result<wasapi::Wake> {
        self.played
            .set((self.written.len() / self.channels as usize) as u64);
        if let Some(s) = self.pause {
            s.commands.request(true);
            return Ok(wasapi::Wake::Command);
        }
        Ok(wasapi::Wake::Device)
    }
    fn start(&self) -> Result<()> {
        if self
            .fail_start_after
            .is_some_and(|played| self.played.get() >= played)
        {
            anyhow::bail!("模拟启动失败")
        }
        Ok(())
    }
    fn stop(&self) -> Result<()> {
        Ok(())
    }
    fn reset(&self) -> Result<()> {
        Ok(())
    }
    fn write(&mut self, frames: u32, fill: impl FnOnce(&mut [f32])) -> Result<()> {
        assert!(frames <= self.capacity());
        let before = self.written.len();
        self.written
            .resize(before + self.channels as usize * frames as usize, 0.);
        fill(&mut self.written[before..]);
        Ok(())
    }
}

#[test]
fn resumed_render_loop_cuts_stale_pcm_and_preserves_timestamp_gap_and_gain() {
    for rate in [44_100, 48_000] {
        for delta in [-10_000i64, 30_000] {
            let s = state();
            s.snapshot.lock().unwrap().discontinuity_us = -3_000_000;
            s.gain.store(0.25f32.to_bits(), Release);
            let mut device = TestDevice::stereo(rate);
            wait(
                &s,
                Some(&|| Ok(())),
                lost(),
                || Ok(Some("back".into())),
                |_| {
                    s.silent_cursor.store(2_000_000, Release);
                },
            )
            .unwrap();
            assert!(s.get().waiting_first_pcm());
            // 首个音频包到达前，视频又消费 20 ms。−10 ms 场景裁掉先前的旧数据，
            // +30 ms 场景只有前面 30 ms 需要静音，不能从第一帧重新补 2 秒。
            let cursor = 2_020_000;
            s.silent_cursor.store(cursor, Release);
            let samples = rate as usize / 20;
            let mut data = vec![1.; 2 * samples];
            if delta < 0 {
                data[..2 * rate as usize / 100].fill(-1.);
            }
            let source: Arc<Decode> = Arc::new(move |p, _| Ok(p.push_live(cursor + delta, &data)));
            output::run_on(&s, &mut device, 4, source, Arc::default()).unwrap();
            let r = s.get();
            assert_eq!((r.state, r.outages, r.recoveries), (State::Ended, 1, 1));
            assert!(!r.waiting_first_pcm() && !r.waiting_endpoint);
            assert_eq!(r.us, Some(cursor + delta + 50_000));
            assert_eq!(r.discontinuity_us, -3_000_000);
            assert_eq!(r.queued, 0);
            let trim = delta.min(0).unsigned_abs() * u64::from(rate) / 1_000_000;
            let lead = delta.max(0) as usize * rate as usize / 1_000_000;
            assert_eq!(r.submitted, samples as u64 - trim);
            assert_eq!(device.written.len(), 2 * (lead + r.submitted as usize));
            assert!(device.written[..lead * 2].iter().all(|&n| n == 0.));
            assert!(device.written[lead * 2..].iter().all(|&n| n == 0.25));
        }
    }
}

fn segments(at: impl Into<Vec<i64>>, live: bool) -> Arc<Decode> {
    let timestamps = at.into();
    Arc::new(move |producer, _| {
        let push = if live {
            Producer::push_live
        } else {
            Producer::push
        };
        Ok(timestamps
            .iter()
            .all(|&pts| push(producer, pts, &[0.25; 960])))
    })
}

#[test]
fn reanchored_pcm_keeps_raw_time_but_excludes_large_timestamp_jumps_from_elapsed() {
    for (from, to) in [(3_000_000, 8_010_000), (3_000_000, 10_000)] {
        for live in [false, true] {
            let shared = state();
            shared.store(Snapshot::default());
            shared.video.store(from, Release);
            let mut device = TestDevice::stereo(48_000);
            let decode = segments([from, to], live);
            output::run_on(&shared, &mut device, 1, decode, Arc::default()).unwrap();
            let ended = shared.get();
            assert_eq!(ended.state, State::Ended);
            assert_eq!(ended.submitted, 960);
            assert_eq!(ended.us, Some(to + 10_000));
            let elapsed = ended.us.unwrap() - from - ended.discontinuity_us;
            assert_eq!(elapsed, 20_000);
        }
    }
}

#[test]
fn short_backward_segment_is_evidence_not_an_automatic_offset() {
    for live in [false, true] {
        let s = state();
        s.store(Snapshot::default());
        s.video.store(3_990_000, Release);
        let mut device = TestDevice::stereo(48_000);
        let decode = segments([3_990_000, 3_600_000], live);
        output::run_on(&s, &mut device, 1, decode, Arc::default()).unwrap();
        let report = s.get();
        let jump = report.last_change;
        assert_eq!(
            (jump.serial, jump.end_us, jump.start_us),
            (1, 4_000_000, 3_600_000)
        );
        assert_eq!((report.us, report.discontinuity_us), (Some(3_610_000), 0));
        assert_eq!(report.submitted, 960);
    }
}

#[test]
fn segment_offsets_accumulate_only_for_started_segments_and_preserve_short_gaps() {
    for fail_start_after in [None, Some(1)] {
        let s = state();
        s.store(Snapshot::default());
        let mut device = TestDevice {
            fail_start_after,
            ..TestDevice::stereo(48_000)
        };
        // 跳过 5 s，回退 2 s，再留 100 ms 正常正向间隔。
        let decode = segments([0, 5_010_000, 3_020_000, 3_130_000], false);
        let result = output::run_on(&s, &mut device, 1, decode, Arc::default());
        let report = s.get();
        if fail_start_after.is_some() {
            assert!(result.is_err());
            assert_eq!(report.last_change.serial, 0);
            assert_eq!((report.us, report.discontinuity_us), (Some(10_000), 0));
        } else {
            result.unwrap();
            assert_eq!(
                (report.us, report.discontinuity_us),
                (Some(3_140_000), 3_000_000)
            );
        }
    }
}

#[test]
fn local_rebuild_does_not_round_an_already_aligned_sample_twice() {
    for (rate, cursor) in [(88_200u32, 60_017i64), (192_000, 60_013)] {
        let s = state();
        s.snapshot.lock().unwrap().us = None;
        s.gain.store(1f32.to_bits(), Release);
        wait(
            &s,
            Some(&|| Ok(())),
            lost(),
            || Ok(Some("new".into())),
            |_| s.silent_cursor.store(cursor, Release),
        )
        .unwrap();
        // 与本地 AAC 恢复相同，先从目标时间算最近的完整采样，再把采样下标
        // 换回整数微秒。88.2 kHz 下 60017 us 的最近采样 PTS 是 60011 us。
        let hz = i64::from(rate);
        let sample = (cursor * hz + 500_000) / 1_000_000;
        let pts = (sample * 1_000_000 + hz / 2) / hz;
        assert!((cursor - pts) * hz >= 500_000);
        let mut device = TestDevice::stereo(rate);
        let source: Arc<Decode> = Arc::new(move |p, _| {
            assert_eq!(p.take_resume_us(), Some(cursor));
            Ok(p.push(pts, &[0.75, -0.75, 0.5, -0.5]))
        });
        output::run_on(&s, &mut device, 8, source, Arc::default()).unwrap();
        assert_eq!(device.written, [0.75, -0.75, 0.5, -0.5]);
        assert_eq!(s.get().submitted, 2);
    }
}

#[test]
fn paused_switch_retires_stereo_pcm_and_reopens_mono_at_the_held_position() {
    let s = state();
    s.store(Snapshot::default());
    s.gain.store(1f32.to_bits(), Release);
    let stop = Arc::<AtomicBool>::default();
    let mut old = TestDevice {
        pause: Some(&s),
        ..TestDevice::stereo(44_100)
    };
    let source: Arc<Decode> = Arc::new(|p, _| {
        // 超过整个缓冲区，切换还须唤醒阻塞中的旧生产者。
        Ok(p.push(0, &vec![-1.; 2 * 441 * 20]))
    });
    thread::scope(|scope| {
        scope.spawn(|| {
            let until = Instant::now() + Duration::from_secs(2);
            while s.get().state != State::Paused && Instant::now() < until {
                thread::sleep(Duration::from_millis(1));
            }
            stop.store(true, Release);
            s.commands.event.signal();
        });
        output::run_on(&s, &mut old, 1, source, stop.clone()).unwrap();
    });
    assert_eq!(old.written.len(), 2 * 441);
    let held = s.get();
    assert_eq!((held.pause_count, held.us), (1, Some(10_000)));
    assert_eq!((held.queued, held.padding), (0, 0));
    assert!(s.commands.pause_request().is_some());
    s.store(Snapshot {
        state: State::Rebuilding,
        ..held
    });
    let mut new = TestDevice {
        channels: 1,
        ..TestDevice::stereo(48_000)
    };
    let (sent, ready) = std::sync::mpsc::channel();
    let source: Arc<Decode> = Arc::new(move |p, _| {
        assert_eq!(
            p.format(),
            Format {
                rate: 48_000,
                channels: 1,
                mask: 4
            }
        );
        assert_eq!(p.take_resume_us(), Some(10_000));
        let ok = p.push(10_000, &[0.25; 960]);
        sent.send(()).unwrap();
        Ok(ok)
    });
    thread::scope(|scope| {
        let shared = &s;
        scope.spawn(move || {
            let pushed = ready.recv_timeout(Duration::from_secs(2));
            let frozen = shared.get();
            shared.commands.request(false);
            pushed.unwrap();
            assert_eq!(
                (frozen.endpoint, frozen.position, frozen.us),
                (Some(2), 0, Some(10_000))
            );
            assert_eq!(frozen.state, State::Rebuilding);
        });
        output::run_on(&s, &mut new, 2, source, Arc::default()).unwrap();
    });
    assert_eq!(new.written, vec![0.25; 960]);
    let end = s.get();
    assert_eq!(
        (end.state, end.us, end.switches),
        (State::Ended, Some(30_000), 1)
    );
    assert_eq!(
        (end.position, end.frequency, end.pause_count),
        (960, 48_000, 1)
    );
}

#[test]
fn discovery_without_a_successful_start_does_not_count_as_recovery() {
    let s = state();
    let mut device = TestDevice {
        fail_start_after: Some(0),
        ..TestDevice::stereo(48_000)
    };
    wait(
        &s,
        Some(&|| Ok(())),
        lost(),
        || Ok(Some("back".into())),
        |_| {},
    )
    .unwrap();
    let stop = Arc::<AtomicBool>::default();
    let source: Arc<Decode> = Arc::new(|p, _| Ok(p.push_live(60_680, &[0.5; 960])));
    assert!(output::run_on(&s, &mut device, 4, source, stop.clone()).is_err());
    assert_eq!(s.get().recoveries, 0);
    assert!(stop.load(Acquire));
}

#[test]
fn retry_before_first_start_preserves_the_video_lead() {
    let s = state();
    s.store(Snapshot::default());
    s.video.store(1_000_000, Release);
    s.gain.store(1f32.to_bits(), Release);
    let mut old = TestDevice {
        fail_start_after: Some(0),
        ..TestDevice::stereo(44_100)
    };
    let mut new = TestDevice::stereo(48_000);
    // 视频先到 120 ms。首次设备已填好首块，但还未成功 Start 就失效。
    let source = segments([1_120_000], false);
    assert!(output::run_on(&s, &mut old, 1, source.clone(), Arc::default()).is_err());
    let failed = s.get();
    assert_eq!(failed.us, None);
    s.store(Snapshot {
        state: State::Rebuilding,
        ..failed
    });
    output::run_on(&s, &mut new, 2, source, Arc::default()).unwrap();
    let end = s.get();
    assert_eq!(
        (failed.first_us, new.written.len() / 2),
        (None, 5_760 + 480)
    );
    assert!(new.written[..2 * 5_760].iter().all(|&v| v == 0.));
    assert!(new.written[2 * 5_760..].iter().all(|&v| v == 0.25));
    assert_eq!((end.first_us, end.us), (Some(1_120_000), Some(1_130_000)));
    assert_eq!((end.switches, end.underruns, end.padded_frames), (1, 0, 0));
}

#[test]
fn another_outage_before_start_keeps_the_live_silent_cursor() {
    let s = state();
    s.gain.store(1f32.to_bits(), Release);
    wait(
        &s,
        Some(&|| Ok(())),
        lost(),
        || Ok(Some("short-lived".into())),
        |_| s.silent_cursor.store(2_000_000, Release),
    )
    .unwrap();
    let mut short = TestDevice {
        fail_start_after: Some(0),
        ..TestDevice::stereo(44_100)
    };
    let source = segments([2_000_000], true);
    assert!(output::run_on(&s, &mut short, 1, source, Arc::default()).is_err());
    assert!(s.get().waiting_first_pcm());
    // 与直播调度的 silent_position 一致。设备重试仍无首包，视频又走了 30 ms。
    s.silent_cursor.store(2_030_000, Release);
    let mut held = None;
    wait(
        &s,
        Some(&|| Ok(())),
        lost(),
        || Ok(Some("stable".into())),
        |_| {
            held = s.get().us;
            assert_eq!(s.silent_cursor.load(Acquire), i64::MIN);
        },
    )
    .unwrap();
    let mut new = TestDevice::stereo(48_000);
    let decode: Arc<Decode> = Arc::new(|p, _| {
        // 区分旧音频和游标之后的内容，不能只检查末尾时间。
        let mut pcm = [0.25; 2 * 1_920];
        pcm[..2 * 1_440].fill(-0.5);
        Ok(p.push_live(2_000_000, &pcm))
    });
    output::run_on(&s, &mut new, 2, decode, Arc::default()).unwrap();
    let end = s.get();
    assert_eq!((held, new.written.len() / 2), (Some(2_030_000), 480));
    assert!(new.written.iter().all(|&sample| sample == 0.25));
    assert_eq!(
        (end.us, end.outages, end.recoveries),
        (Some(2_040_000), 2, 1)
    );
    assert_eq!((end.queued, end.padding), (0, 0));
}

#[test]
fn successful_start_then_pts_reset_invalidates_an_older_silent_cursor() {
    let s = state();
    wait(
        &s,
        Some(&|| Ok(())),
        lost(),
        || Ok(Some("first".into())),
        |_| s.silent_cursor.store(2_000_000, Release),
    )
    .unwrap();
    let mut device = TestDevice::stereo(48_000);
    let source = segments([2_000_000, 0], true);
    output::run_on(&s, &mut device, 1, source, Arc::default()).unwrap();
    let played = s.get();
    assert_eq!((played.recoveries, played.us), (1, Some(10_000)));
    assert_eq!(s.silent_cursor.load(Acquire), 2_000_000);
    // 端点已成功启播，新的分段使用另一组媒体 PTS。绝不可再取旧游标的较大值。
    s.store(Snapshot {
        state: State::Rebuilding,
        ..played
    });
    wait(
        &s,
        Some(&|| Ok(())),
        lost(),
        || Ok(Some("second".into())),
        |_| assert_eq!(s.get().us, Some(10_000)),
    )
    .unwrap();
    let next = s.get();
    assert_eq!(
        (next.us, next.outages, next.recoveries),
        (Some(10_000), 2, 1)
    );
    assert_eq!(next.discontinuity_us, -2_010_000);
}

#[test]
fn next_output_can_leave_a_removed_pinned_device() {
    let choice = OutputPreference::default();
    *choice.pinned.lock().unwrap() = Some("removed".into());
    choice.request(true);
    let actual = choice
        .select(
            Some("removed"),
            || unreachable!(),
            || Ok(vec!["first".into(), "second".into()]),
        )
        .unwrap();
    assert_eq!(actual, "first");
    assert_eq!(choice.pinned.lock().unwrap().as_deref(), Some("first"));
}
