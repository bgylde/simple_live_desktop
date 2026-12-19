use super::*;
use std::os::windows::fs::OpenOptionsExt;

#[derive(Default)]
struct Slice {
    first: Option<i64>,
    pcm: Vec<f32>,
}

// 独立顺序解码，不调用恢复路径的 sample_index。每个时间戳连续段都有自己的采样原点。
fn reference(path: &Path, format: AudioFormat, target: i64) -> (Slice, AudioStats) {
    let mut slice = Slice::default();
    let mut anchor = None;
    let mut frames = 0i64;
    let rate = i64::from(format.rate);
    let stats = decode_audio(path, format, &AtomicBool::new(false), |block| {
        let start = anchor.get_or_insert(block.pts_us);
        if (*start + (frames * 1_000_000 + rate / 2) / rate).abs_diff(block.pts_us) > 2_000 {
            *start = block.pts_us;
            frames = 0;
        }
        let count = (block.samples.len() / 2) as i64;
        let skipped = if slice.first.is_none() {
            (((target - *start).max(0) * rate + 500_000) / 1_000_000 - frames).clamp(0, count)
        } else {
            0
        };
        if skipped < count {
            slice
                .first
                .get_or_insert(*start + ((frames + skipped) * 1_000_000 + rate / 2) / rate);
            slice
                .pcm
                .extend_from_slice(&block.samples[2 * skipped as usize..]);
        }
        frames += count;
        true
    })
    .unwrap();
    assert!(!stats.cancelled && slice.first.is_some() && slice.pcm.len() > 1000);
    (slice, stats)
}

fn compare(dir: &Path, name: &str, rate: u32, target: i64) -> bool {
    let format = AudioFormat { rate, ..STEREO };
    let mut actual = Slice::default();
    let (file, shift) = match name {
        "lc-repeat.m4a" => ("lc.m4a", 47 * 4_032_000),
        _ => (name, 0),
    };
    let (expected, full) = reference(&dir.join(file), format, target - shift);
    let stats = decode_audio_from(
        &dir.join(name),
        format,
        target,
        &AtomicBool::new(false),
        |block| {
            actual.first.get_or_insert(block.pts_us);
            actual.pcm.extend_from_slice(block.samples);
            true
        },
    )
    .unwrap();
    let start_error = actual.first.unwrap() - expected.first.unwrap() - shift;
    let end_error = stats.end_pts_us.unwrap() - full.end_pts_us.unwrap() - shift;
    let mut peak = 0.0_f32;
    let mut energy = 0.;
    let mut error = 0.;
    for (&a, &b) in actual.pcm.iter().zip(&expected.pcm) {
        peak = peak.max((a - b).abs());
        error += f64::from(a - b).powi(2);
        energy += f64::from(b).powi(2);
    }
    println!(
        "case={name} rate={rate} target={target} seek={} decoded={} cuts={} first_delta_us={start_error} end_delta_us={end_error} len_delta={} peak={peak} rms={}",
        stats.seeked,
        stats.decoded_frames,
        full.discontinuities,
        actual.pcm.len() as i64 - expected.pcm.len() as i64,
        (error / energy).sqrt()
    );
    assert_eq!(stats.output_samples * 2, actual.pcm.len() as u64);
    assert_eq!(stats.first_pts_us, actual.first);
    assert!(!stats.cancelled && energy > 1.);
    // 感知噪声替代（PNS）的噪声序列会随解码历史变化；未启用 PNS 的对照必须逐样本全等。
    if name == "no-pns.mp4" {
        assert!(actual.pcm == expected.pcm);
    }
    assert_eq!(
        stats.seeked,
        matches!(
            name,
            "mux.ts" | "fragments.mp4" | "no-pns.mp4" | "lc-repeat.m4a"
        )
    );
    start_error == 0
        && end_error == 0
        && actual.pcm.len() == expected.pcm.len()
        && peak < 0.0001
        && error / energy < 0.00000001
}

fn exclusive(path: &Path) {
    // Windows 下确认失败/取消和正常结束后，FFmpeg 均不再持有这个临时样本。
    let _file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .unwrap();
}

fn repeated_rebuilds(path: &Path) {
    let audio = LocalAudio::new(path.into());
    let stop = AtomicBool::new(false);
    let first = audio
        .decode(STEREO, None, &stop, |b| b.pts_us < 1_320_000)
        .unwrap();
    assert!(first.cancelled && first.discontinuities == 1);
    exclusive(path);
    // 已经预读了第二段，但实际停点在前一段。接着分别在跳空中和第二段内部换设备。
    for (target, end, rate) in [
        (1_152_790, Some(1_400_000), 44_100),
        (1_245_000, Some(3_010_000), 48_000),
        (2_921_790, None, 44_100),
    ] {
        let format = AudioFormat { rate, ..STEREO };
        let (expected, _) = reference(path, format, target);
        let mut actual = Vec::new();
        let stats = audio
            .decode(format, Some(target), &stop, |b| {
                if end.is_some_and(|end| b.pts_us >= end) {
                    return false;
                }
                actual.extend_from_slice(b.samples);
                true
            })
            .unwrap();
        let peak = actual
            .iter()
            .zip(&expected.pcm)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        println!(
            "tracked={target} rate={rate} seek={} frames={} peak={peak}",
            stats.seeked, stats.decoded_frames
        );
        assert!(stats.seeked && actual.len() > 1_000 && actual.len() <= expected.pcm.len());
        assert_eq!(stats.first_pts_us, expected.first);
        assert_eq!(stats.cancelled, end.is_some());
        assert!(peak < 0.0001);
        if end.is_none() {
            assert_eq!(actual.len(), expected.pcm.len());
        }
        exclusive(path);
    }
}

fn long_track(dir: &Path) {
    // 真实解码但不播放，逐包消费，不缓存整条长音轨。验证已知原点时不必重扫前缀。
    let path = dir.join("lc-repeat.ts");
    let track = LocalAudio::new(path.clone());
    let stop = AtomicBool::new(false);
    let mut expected = Vec::new();
    let mut actual = Vec::new();
    let start = 1_400_000 + 47 * 4_032_000 + 2_920_000;
    let reference = start - 4_032_000;
    let first = track
        .decode(STEREO, None, &stop, |b| {
            let off = resume::sample_index(b.pts_us, reference, STEREO.rate)
                .min((b.samples.len() / 2) as u64);
            expected.extend_from_slice(&b.samples[off as usize * 2..]);
            b.pts_us < reference + 110_000
        })
        .unwrap();
    assert!(first.decoded_frames > 8192 && first.cancelled && expected.len() > 1000);
    assert_eq!(first.first_pts_us, Some(1_400_000));
    for max in [320, 120] {
        actual.clear();
        let continued = track
            .decode(STEREO, Some(start), &stop, |b| {
                actual.extend_from_slice(b.samples);
                true
            })
            .unwrap();
        assert!(continued.seeked && continued.decoded_frames < max && !continued.cancelled);
        assert_eq!(continued.first_pts_us, Some(start));
        assert!(actual.starts_with(&expected));
        println!(
            "long TS first={} resumed={} compared={}",
            first.decoded_frames,
            continued.decoded_frames,
            expected.len() / 2
        );
        exclusive(&path);
    }
    let path = dir.join("main-repeat.m4a");
    let error =
        decode_audio_from(&path, STEREO, start - 1_400_000, &stop, |_| unreachable!()).unwrap_err();
    assert_eq!(error.kind, "seek_limit");
    exclusive(&path);
}

#[test]
#[ignore = "仅本地合成，运行 tools/check-aac-resume.py"]
fn fixture_resume_containers() {
    let dir = PathBuf::from(
        std::env::var_os("SIMPLE_LIVE_DESKTOP_AAC_DIR").expect("missing fixture directory"),
    );
    let mut valid = true;
    for rate in [48_000, 44_100] {
        for (name, target) in [
            ("mux.ts", 4_321_790),
            ("fragments.mp4", 2_921_790),
            ("no-pns.mp4", 2_921_790),
            ("gap.ts", 2_921_790),
            ("aligned-gap.ts", 2_921_790),
            ("gap.ts", 1_245_000),
            ("main.m4a", 2_921_790),
        ] {
            valid &= compare(&dir, name, rate, target);
        }
    }
    valid &= compare(&dir, "lc-repeat.m4a", 48_000, 47 * 4_032_000 + 2_921_790);
    for name in ["gap.ts", "aligned-gap.ts"] {
        repeated_rebuilds(&dir.join(name));
    }
    long_track(&dir);
    assert!(valid);
}
