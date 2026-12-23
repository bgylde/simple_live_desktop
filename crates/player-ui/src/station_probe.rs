//! 公开直播端到端短检。不创建窗口或音频设备，不记录房间、地址、媒体和用户数据。
//! 默认不联网。每次手动指定一个用例，使用当时的首个在播推荐或测试提供的房号。
#[cfg(windows)]
use player_ffmpeg::HardwareLeases;
use player_ffmpeg::{AudioFormat, live};
use serde_json::json;
use simple_live_sites::{Bilibili, Douyin, Douyu, Huya, LiveSite, SiteError};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Default)]
struct VideoSample {
    first_ms: Option<u128>,
    size: [u32; 2],
    frames: u32,
    missing: u32,
    regressions: u32,
    last: Option<i64>,
    #[cfg(windows)]
    leases: Option<HardwareLeases>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    hardware_frames: u32,
}

impl VideoSample {
    fn accept(
        &mut self,
        start: Instant,
        size: [u32; 2],
        pts: Option<i64>,
        done: &mpsc::SyncSender<Instant>,
    ) -> bool {
        self.first_ms
            .get_or_insert_with(|| start.elapsed().as_millis());
        self.size = size;
        self.frames += 1;
        if let Some(time) = pts {
            if self.last.replace(time).is_some_and(|prev| time < prev) {
                self.regressions += 1;
            }
        } else {
            self.missing += 1;
        }
        if self.frames == 30 {
            // 先通知主调线程取消输入，再交还最后一帧。退出计时包括视频解码器析构。
            let _ = done.send(Instant::now());
            return false;
        }
        true
    }
}

fn probe(site: &dyn LiveSite, hls: bool, hardware: bool) -> Result<(), SiteError> {
    let stop = Arc::new(AtomicBool::new(false));
    let begin = Instant::now();
    let room = match std::env::var("SIMPLE_LIVE_DESKTOP_PROBE_ROOM") {
        Ok(id) => id,
        Err(_) => {
            site.recommend(1, &stop)?
                .rooms
                .into_iter()
                .find(|r| r.live)
                .ok_or(SiteError::Offline)?
                .id
        }
    };
    let playback = site.start_playback(&room, &stop)?;
    let source = playback
        .sources
        .into_iter()
        .find(|s| s.stream.is_hls() == hls)
        .ok_or(SiteError::Unsupported)?;
    let resolution_ms = begin.elapsed().as_millis();
    let (input, video, audio, metrics) = live::channel(source.stream, stop.clone());
    let mut sample = VideoSample::default();
    let mut pcm = 0usize;
    let start = Instant::now();
    let (done, notify) = mpsc::sync_channel(1);
    let (cancel, net, picture, sound) = thread::scope(|scope| {
        let reader = scope.spawn(move || input.run());
        let audio_thread = scope.spawn(|| {
            let format = AudioFormat {
                rate: 48_000,
                channels: 2,
                mask: 3,
            };
            audio.decode(format, &stop, |block| {
                pcm += block.samples.len() / 2;
                true
            })
        });
        let video_thread = scope.spawn(|| {
            let signal = done;
            if hardware {
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                {
                    video.decode_with_mode(player_core::DecoderMode::Hardware, &stop, |f| {
                        sample.hardware_frames += u32::from(f.is_hardware());
                        let v = f.view();
                        sample.accept(start, [v.width, v.height], f.pts_us(), &signal)
                    })
                }
                #[cfg(windows)]
                {
                    let device =
                        player_renderer::create_decoder_device().expect("D3D11 设备不可用");
                    video.decode_hardware(&device, &stop, |f| {
                        sample.leases.get_or_insert_with(|| f.leases().clone());
                        sample.accept(start, f.size(), f.pts_us(), &signal)
                    })
                }
            } else {
                video.decode(&stop, |f| {
                    let v = f.view();
                    sample.accept(start, [v.width, v.height], f.pts_us(), &signal)
                })
            }
        });
        let cancel = notify
            .recv_timeout(Duration::from_secs(8))
            .unwrap_or_else(|_| Instant::now());
        stop.store(true, Ordering::Release);
        (
            cancel,
            reader.join().unwrap(),
            video_thread.join().unwrap(),
            audio_thread.join().unwrap(),
        )
    });
    drop(audio);
    let stop_us = cancel.elapsed().as_micros();
    let queue = metrics.snapshot();
    let tracks = metrics.tracks();
    #[cfg(windows)]
    let remaining = sample.leases.as_ref().map(HardwareLeases::current);
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let remaining: Option<usize> = None;
    let result = json!({
        "site":site.id(),"hls":hls, "d3d11va":hardware, "resolve_ms":resolution_ms,
        "first_decode_ms":sample.first_ms, "decode_window_ms":cancel.duration_since(start).as_millis(),
        "video_frames":sample.frames,"size":sample.size,"missing_pts":sample.missing,
        "pts_regressions":sample.regressions,"pcm_frames_48k":pcm,
        "video":tracks.map(|t| t.video_codec), "audio":tracks.and_then(|t| t.audio_codec),
        "stop_us":stop_us,"remaining_leases":remaining, "queue":queue,
        "input_error":net.err().map(|e| e.kind), "video_error":picture.as_ref().err().map(|e|e.kind),
        "audio_error":sound.as_ref().err().map(|e| e.kind)
    });
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let result = {
        let mut result = result;
        result.as_object_mut().unwrap().remove("d3d11va");
        result[if cfg!(target_os = "macos") {
            "videotoolbox_frames"
        } else {
            "hardware_frames"
        }] = sample.hardware_frames.into();
        result
    };
    println!("stream_probe {result}");
    net.expect("输入异常");
    picture.expect("视频解码异常");
    sound.expect("音频解码异常");
    assert_eq!(sample.frames, 30);
    assert_eq!((sample.missing, sample.regressions), (0, 0));
    assert!(pcm > 0);
    #[cfg(windows)]
    assert_eq!(remaining, hardware.then_some(0));
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    assert_eq!(
        sample.hardware_frames,
        if hardware { sample.frames } else { 0 }
    );
    assert!(queue.peak_packets <= 256 && queue.peak_bytes <= 8 * 1024 * 1024);
    assert_eq!((queue.packets, queue.bytes), (0, 0));
    Ok(())
}

#[test]
#[ignore = "外网公开直播和平台硬解设备"]
fn bili_flv() -> Result<(), SiteError> {
    probe(&Bilibili, false, true)
}

#[test]
#[ignore = "外网公开 HLS 和平台硬解设备"]
fn bili_hls() -> Result<(), SiteError> {
    probe(&Bilibili, true, true)
}

#[test]
#[ignore = "外网公开直播和平台硬解设备"]
fn huya_flv() -> Result<(), SiteError> {
    probe(&Huya, false, true)
}

#[test]
#[ignore = "外网公开直播和平台硬解设备"]
fn douyin_flv() -> Result<(), SiteError> {
    probe(&Douyin::GUEST, false, true)
}

#[test]
#[ignore = "外网公开直播和平台硬解设备"]
fn douyu_flv() -> Result<(), SiteError> {
    probe(&Douyu, false, true)
}

#[test]
#[ignore = "外网公开直播，软件解码"]
fn bili_software() -> Result<(), SiteError> {
    probe(&Bilibili, false, false)
}

#[test]
#[ignore = "手动提供公开的 SIMPLE_LIVE_DESKTOP_PROBE_ROOM，仅读取醒目留言条数和头像计数"]
fn bili_snapshot() -> anyhow::Result<()> {
    let room = std::env::var("SIMPLE_LIVE_DESKTOP_PROBE_ROOM")?;
    let cancel = AtomicBool::new(false);
    let canonical = Bilibili.room_detail(&room, &cancel)?;
    let messages = simple_live_chat::bilibili_super_chats(&canonical.id, &cancel)
        .map_err(|e| anyhow::anyhow!("snapshot_error={e:?}"))?;
    let avatars = messages
        .iter()
        .filter(|m| {
            matches!(
                m,
                simple_live_chat::Message::SuperChat {
                    avatar: Some(_),
                    ..
                }
            )
        })
        .count();
    println!("snapshot_rows={} avatars={avatars}", messages.len());
    assert!(messages.len() <= 60);
    Ok(())
}
