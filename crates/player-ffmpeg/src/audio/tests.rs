use super::*;
use std::path::PathBuf;
#[cfg(windows)]
mod variants;

const STEREO: AudioFormat = AudioFormat {
    rate: 48_000,
    channels: 2,
    mask: 3,
};

#[test]
fn cancellation_precedes_file_access() {
    let result = decode_audio(
        Path::new("missing"),
        STEREO,
        &AtomicBool::new(true),
        |_| unreachable!(),
    )
    .unwrap();
    assert!(result.cancelled);
    assert_eq!(result.output_samples, 0);
    let result = decode_audio_from(
        Path::new("missing"),
        STEREO,
        9_000_000,
        &AtomicBool::new(true),
        |_| unreachable!(),
    )
    .unwrap();
    assert!(result.cancelled && !result.seeked);
}

#[test]
fn resume_index_rounds_in_sample_frames_with_negative_anchors() {
    assert_eq!(resume::sample_index(-12_000, -12_001, 48_000), 0);
    assert_eq!(resume::sample_index(-12_000, -11_989, 48_000), 1);
    assert_eq!(resume::sample_index(-12_000, 988_000, 44_100), 44_100);
    assert_eq!(resume::sample_index(i64::MAX, i64::MIN, 384_000), 0);
    for rate in [44_100, 48_000, 96_000] {
        for index in [0, 1, 1023, 1024, 456_789] {
            let ts = at(-12_000, index, rate).unwrap();
            assert_eq!(resume::sample_index(-12_000, ts, rate), index);
        }
    }
}

#[test]
fn invalid_speaker_masks_and_rates_are_rejected() {
    for bad in [
        AudioFormat {
            channels: 0,
            mask: 0,
            ..STEREO
        },
        AudioFormat { mask: 4, ..STEREO },
        AudioFormat {
            mask: 0x8000_0001,
            ..STEREO
        },
        AudioFormat { rate: 0, ..STEREO },
        AudioFormat {
            rate: u32::MAX,
            ..STEREO
        },
    ] {
        assert_eq!(bad.validate().unwrap_err().kind, "unsupported_format");
    }
    for mask in [0, 0x3f, 0x60f] {
        AudioFormat {
            channels: 6,
            mask,
            ..STEREO
        }
        .validate()
        .unwrap();
    }
}

fn planar_frame() -> RawFrame {
    crate::versions().unwrap();
    let raw = RawFrame::allocate().unwrap();
    // SAFETY: 持有独占空帧。分配成功后两个平面各有 1024 个可写 f32 采样。
    unsafe {
        let f = &mut *raw.0;
        f.sample_rate = 48_000;
        f.format = av::AVSampleFormat::AV_SAMPLE_FMT_FLTP as i32;
        f.nb_samples = 1024;
        av::av_channel_layout_default(&mut f.ch_layout, 2);
        assert_eq!(av::av_frame_get_buffer(f, 0), 0);
        for (channel, value) in [0.25_f32, -0.125].into_iter().enumerate() {
            for i in 0..1024 {
                f.data[channel].cast::<f32>().add(i).write(value);
            }
        }
    }
    raw
}

#[test]
fn negative_start_missing_pts_jitter_and_discontinuity() {
    let mut raw = planar_frame();
    let mut positions = Vec::new();
    let mut audio = Audio {
        format: STEREO,
        time_base: av::AVRational {
            num: 1,
            den: 1_000_000,
        },
        start: 0,
        resume: None,
        history: None,
        segment: None,
        stats: AudioStats::default(),
        sink: |block: AudioBlock<'_>| {
            positions.push(block.pts_us);
            let (pairs, tail) = block.samples.as_chunks::<2>();
            assert!(tail.is_empty());
            assert!(pairs.iter().all(|lr| *lr == [0.25, -0.125]));
            true
        },
    };
    for pts in [-21_333, av::AV_NOPTS_VALUE, 21_000, 500_000] {
        // SAFETY: 上次 frame 回调已经完成，帧头由测试独占。
        unsafe { (*raw.0).pts = pts };
        assert!(audio.frame(&mut raw, false).unwrap());
    }
    assert!(audio.convert(None).unwrap());
    assert_eq!(audio.stats.first_pts_us, Some(-21_333));
    assert_eq!(audio.stats.end_pts_us, Some(521_333));
    assert_eq!(audio.stats.missing_pts, 1);
    assert_eq!(audio.stats.discontinuities, 1);
    assert_eq!(audio.stats.output_samples, 4096);
    assert_eq!(
        [positions[0], positions[3], positions[6], positions[9]],
        [-21_333, 0, 21_334, 500_000]
    );
}

#[test]
fn resampling_preserves_tail_across_timestamp_jump() {
    let mut raw = planar_frame();
    let mut audio = Audio {
        format: AudioFormat {
            rate: 44_100,
            channels: 1,
            mask: 0,
        },
        time_base: av::AVRational { num: 1, den: 1000 },
        start: 12_000,
        resume: None,
        history: None,
        segment: None,
        stats: AudioStats::default(),
        sink: |block: AudioBlock<'_>| {
            assert!(block.samples.len() <= 441);
            assert!(block.samples.iter().all(|&s| s.is_finite() && s > 0.0));
            true
        },
    };
    assert!(audio.frame(&mut raw, false).unwrap());
    // SAFETY: 回调结束后仅测试持有该帧头。模拟回退的时间戳。
    unsafe { (*raw.0).pts = -100 };
    assert!(audio.frame(&mut raw, false).unwrap());
    let tail = audio.stats.drained_samples;
    assert!(tail > 0);
    assert!(audio.convert(None).unwrap());
    assert_eq!(audio.stats.drained_samples, 2 * tail);
    assert_eq!(audio.stats.first_pts_us, Some(12_000));
    assert_eq!(audio.stats.discontinuities, 1);
    assert_eq!(audio.stats.output_samples, 2 * 941);
    assert!(audio.stats.peak_delay_us > 0);
}

#[test]
fn resume_recovers_resampler_phase_after_rounded_flv_pts() {
    let rate = 44_100;
    let start = 12_000;
    let target = 666_666;
    let decode = |seeked: bool| {
        let mut pcm = Vec::new();
        let mut raw = planar_frame();
        let mut audio = Audio {
            format: AudioFormat { rate, ..STEREO },
            time_base: av::AVRational { num: 1, den: 1000 },
            start,
            resume: seeked.then_some(target),
            history: None,
            segment: None,
            stats: AudioStats {
                seeked,
                ..Default::default()
            },
            sink: |block: AudioBlock<'_>| {
                pcm.extend_from_slice(block.samples);
                true
            },
        };
        for i in (if seeked { 11 } else { 0 })..40 {
            // SAFETY: planar_frame 独占两条各 1024 个 f32 样本的平面。上次同步转换已结束。
            unsafe {
                let f = &mut *raw.0;
                f.pts = (at(start, i * 1024, 48_000).unwrap() + 500) / 1000;
                for k in 0..1024 {
                    let n = (i * 1024 + k) as usize;
                    f.data[0]
                        .cast::<f32>()
                        .add(k as usize)
                        .write((n % 47) as f32 / 47.);
                    f.data[1]
                        .cast::<f32>()
                        .add(k as usize)
                        .write(-(n as f32 / 13.).sin());
                }
            }
            assert!(audio.frame(&mut raw, false).unwrap());
        }
        assert!(audio.convert(None).unwrap());
        (audio.stats, pcm)
    };
    let (full, pcm) = decode(false);
    let (tail, actual) = decode(true);
    let offset = resume::sample_index(start, target, rate);
    assert_eq!(tail.first_pts_us, Some(at(start, offset, rate).unwrap()));
    assert_eq!(tail.end_pts_us, full.end_pts_us);
    assert_eq!(tail.output_samples + offset, full.output_samples);
    assert!(tail.drained_samples > 0 && tail.preroll_samples > 0);
    assert!(actual == pcm[2 * offset as usize..]);
}

#[test]
fn resume_rejects_an_unverified_landing_and_bounds_preroll() {
    let mut raw = planar_frame();
    let mut audio = Audio {
        format: STEREO,
        time_base: av::AVRational { num: 1, den: 1000 },
        start: 12_000,
        resume: Some(1_000_000),
        history: None,
        segment: None,
        stats: AudioStats {
            seeked: true,
            ..Default::default()
        },
        sink: |_: AudioBlock<'_>| unreachable!(),
    };
    for pts in [av::AV_NOPTS_VALUE, 500, 990] {
        // SAFETY: 本测试独占帧头。
        unsafe { (*raw.0).pts = pts };
        assert_eq!(audio.frame(&mut raw, false).unwrap_err().kind, "seek");
    }
    audio.stats.seeked = false;
    audio.stats.decoded_frames = resume::MAX_PREROLL_FRAMES;
    assert_eq!(audio.frame(&mut raw, false).unwrap_err().kind, "seek_limit");
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/fixtures")
        .join(name)
}

fn measure(file: &str, rate: u32, seconds: u64, expected: u64) -> AudioStats {
    let format = AudioFormat { rate, ..STEREO };
    let mut count = 0;
    let mut tones = 0;
    let mut last = None;
    let mut peak_offset_us = 0;
    let stats = decode_audio(&fixture(file), format, &AtomicBool::new(false), |block| {
        assert!(!block.samples.is_empty() && block.samples.len() <= 2 * rate as usize / 100);
        let (pairs, tail) = block.samples.as_chunks::<2>();
        assert!(tail.is_empty());
        assert_eq!(block.pts_us, at(12_000, count, rate).unwrap());
        for pair in pairs {
            assert!(pair[0].is_finite() && pair[1].is_finite());
            if pair[0].abs() > 0.03 {
                if last.is_none_or(|last| count - last > u64::from(rate) / 2) {
                    let when = at(12_000, count, rate).unwrap();
                    peak_offset_us = peak_offset_us.max(when.abs_diff(33_000 + tones * 1_000_000));
                    tones += 1;
                }
                last = Some(count);
            }
            count += 1;
        }
        true
    })
    .unwrap();
    println!(
        "{file} {rate} Hz: {stats:?}, tones={tones}, max_pcm_onset_offset_us={peak_offset_us}"
    );
    assert_eq!(tones as u64, seconds);
    // 仅核对解码后 PCM 中的短音起点与制样时序，不反映设备或物理音画误差。
    assert!(peak_offset_us < 2_000);
    assert_eq!(count, expected);
    assert_eq!(stats.output_samples, expected);
    assert_eq!(stats.input_samples, stats.decoded_frames * 1024);
    assert_eq!(stats.first_pts_us, Some(12_000));
    assert_eq!(stats.end_pts_us, Some(at(12_000, expected, rate).unwrap()));
    assert_eq!(stats.missing_pts, 0);
    assert_eq!(stats.discontinuities, 0);
    assert!(!stats.cancelled);
    stats
}

#[test]
#[ignore = "需要按开发文档第 7 节制作 target/fixtures/av.flv 和 av-truncated.flv"]
fn fixture_audio() {
    let native = measure("av.flv", 48_000, 12, 577_536);
    assert_eq!(native.drained_samples, 0);
    let resampled = measure("av.flv", 44_100, 12, 530_612);
    assert!(resampled.drained_samples > 0);
    let cancelled = AtomicBool::new(false);
    let mut calls = 0;
    let stats = decode_audio(&fixture("av.flv"), STEREO, &cancelled, |_| {
        calls += 1;
        cancelled.store(true, Ordering::Release);
        true
    })
    .unwrap();
    assert_eq!(calls, 1);
    assert!(stats.cancelled);
    assert_eq!(stats.output_samples, 480);
    let stats = decode_audio(&fixture("av.flv"), STEREO, &AtomicBool::new(false), |_| {
        false
    })
    .unwrap();
    assert!(stats.cancelled);
    assert_eq!(stats.output_samples, 0);
    let error = decode_audio(
        &fixture("av-truncated.flv"),
        STEREO,
        &AtomicBool::new(false),
        |_| true,
    )
    .unwrap_err();
    assert_eq!(error.kind, "truncated");
}

#[test]
#[ignore = "需要按开发文档第 7 节制作 target/fixtures/sync.flv，时长 120 秒"]
fn fixture_audio_sync() {
    measure("sync.flv", 48_000, 120, 5_761_024);
    measure("sync.flv", 44_100, 120, 5_292_941);
}

#[test]
#[ignore = "需要 target/fixtures/short.flv（无音轨）和 only-audio.m4a（1 秒 48 kHz AAC）"]
fn fixture_audio_tracks() {
    let cancel = AtomicBool::new(false);
    let error =
        decode_audio(&fixture("short.flv"), STEREO, &cancel, |_| unreachable!()).unwrap_err();
    assert_eq!(error.kind, "no_audio");
    assert_eq!(error.exit_code(), 6);
    let info = decode_audio(&fixture("only-audio.m4a"), STEREO, &cancel, |_| true).unwrap();
    println!("only-audio.m4a: {info:?}");
    assert_eq!(info.first_pts_us, Some(0));
    assert_eq!(info.output_samples, 48_128);
}

#[test]
#[ignore = "需要 target/fixtures/av.flv，比较实际 AAC 波形与按采样点裁切的顺序解码"]
fn fixture_audio_resume_pcm() {
    let path = fixture("av.flv");
    let cancelled = AtomicBool::new(false);
    for rate in [48_000, 44_100] {
        let format = AudioFormat { rate, ..STEREO };
        let mut reference = Vec::new();
        let full = decode_audio(&path, format, &cancelled, |block| {
            reference.extend_from_slice(block.samples);
            true
        })
        .unwrap();
        let anchor = full.first_pts_us.unwrap();
        let target = 9_037_243;
        let offset = ((target - anchor) * i64::from(rate) + 500_000) / 1_000_000;
        let expected = &reference[2 * offset as usize..];
        let mut actual = Vec::new();
        let result = decode_audio_from(&path, format, target, &cancelled, |block| {
            let index = offset as u64 + actual.len() as u64 / 2;
            assert_eq!(block.pts_us, at(anchor, index, rate).unwrap());
            actual.extend_from_slice(block.samples);
            true
        })
        .unwrap();
        println!(
            "resume {rate}: {result:?}, reference_frames={}",
            full.decoded_frames
        );
        assert!(result.seeked && !result.cancelled);
        assert!(result.decoded_frames < full.decoded_frames / 2);
        assert!(result.preroll_samples > u64::from(rate) / 8);
        assert_eq!(result.end_pts_us, full.end_pts_us);
        assert_eq!(actual.len(), expected.len());
        assert_eq!(result.output_samples, actual.len() as u64 / 2);
        assert_eq!(
            result.first_pts_us,
            Some(at(anchor, offset as u64, rate).unwrap())
        );
        assert_eq!(result.discontinuities, 0);
        let mut peak_error = 0.0_f32;
        let mut energy = 0.0_f64;
        let mut error = 0.0_f64;
        for (&a, &b) in actual.iter().zip(expected) {
            peak_error = peak_error.max((a - b).abs());
            energy += f64::from(b).powi(2);
            error += f64::from(a - b).powi(2);
        }
        println!(
            "relative_rms={} peak_error={peak_error}",
            (error / energy).sqrt()
        );
        assert!(energy > 1. && error / energy < 0.0001 && peak_error < 0.01);
    }
}

#[test]
#[ignore = "需要 target/fixtures/av.flv、av-truncated.flv、only-audio.m4a"]
fn fixture_audio_resume_boundaries() {
    let cancelled = AtomicBool::new(false);
    let early = decode_audio_from(&fixture("av.flv"), STEREO, 13_000, &cancelled, |b| {
        assert_eq!(b.pts_us, 13_000);
        false
    })
    .unwrap();
    assert!(!early.seeked && early.cancelled);
    assert_eq!(early.preroll_samples, 48);
    let tail = decode_audio_from(
        &fixture("av.flv"),
        STEREO,
        30_000_000,
        &cancelled,
        |_| unreachable!(),
    )
    .unwrap();
    assert!(!tail.cancelled && !tail.seeked);
    assert_eq!((tail.preroll_samples, tail.output_samples), (577_536, 0));
    let invalid = decode_audio_from(
        &fixture("av-truncated.flv"),
        STEREO,
        4_000_000,
        &cancelled,
        |_| unreachable!(),
    )
    .unwrap_err();
    assert_eq!(invalid.kind, "truncated");

    // M4A 轨道时间基是 1/48000，已由解码器去除的 priming 不得再次扣除。
    let mut full = Vec::new();
    let path = fixture("only-audio.m4a");
    let reference = decode_audio(&path, STEREO, &cancelled, |b| {
        full.extend_from_slice(b.samples);
        true
    })
    .unwrap();
    let mut tail = Vec::new();
    let stats = decode_audio_from(&path, STEREO, 720_000, &cancelled, |b| {
        tail.extend_from_slice(b.samples);
        true
    })
    .unwrap();
    assert_eq!(stats.first_pts_us, Some(720_000));
    assert_eq!(stats.end_pts_us, reference.end_pts_us);
    assert_eq!(tail.len(), full.len() - 2 * 34_560);
    let peak = tail
        .iter()
        .zip(&full[2 * 34_560..])
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    println!("M4A resume={stats:?} peak_error={peak}");
    assert!(peak < 0.01);

    let mut calls = 0;
    let cancelled_run =
        decode_audio_from(&fixture("av.flv"), STEREO, 10_034_000, &cancelled, |_| {
            calls += 1;
            cancelled.store(true, Ordering::Release);
            true
        })
        .unwrap();
    assert_eq!(calls, 1);
    assert!(cancelled_run.seeked && cancelled_run.cancelled);
}
