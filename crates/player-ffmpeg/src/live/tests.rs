use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{atomic::Ordering, mpsc},
    thread,
    time::{Duration, Instant},
};

// 每个用例只有一次 accept。若音视频分别开连接，第二次请求不会收到响应。
fn serve(
    code: u16,
    body: Vec<u8>,
    hold: bool,
) -> (LiveStream, mpsc::Sender<()>, thread::JoinHandle<()>) {
    respond(code, move |mut stream, rx| {
        if stream.write_all(&body).is_ok() && hold {
            let _ = rx.recv_timeout(Duration::from_secs(10));
        }
    })
}

fn respond(
    code: u16,
    send: impl FnOnce(TcpStream, mpsc::Receiver<()>) + Send + 'static,
) -> (LiveStream, mpsc::Sender<()>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let source = LiveStream::parse(&format!(
        "http://{}/live.flv",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let (tx, rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&stream);
        let mut line = String::new();
        while !line.ends_with("\r\n\r\n") {
            if reader.read_line(&mut line).unwrap() == 0 {
                return;
            }
        }
        write!(
            stream,
            "HTTP/1.0 {code} Test\r\nContent-Type: video/x-flv\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        send(stream, rx);
    });
    (source, tx, server)
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/fixtures")
            .join(name),
    )
    .unwrap()
}

// 与开发包的 cut/stall 相同，保留前两秒的音视频 Tag，去除元数据。
fn cut() -> Vec<u8> {
    let data = fixture("av.flv");
    let mut output = data[..13].to_vec();
    let mut tags = &data[13..];
    while tags.len() >= 11 {
        let size = u32::from_be_bytes([0, tags[1], tags[2], tags[3]]) as usize;
        let stamp = u32::from_be_bytes([tags[7], tags[4], tags[5], tags[6]]);
        if stamp >= 2000 {
            break;
        }
        if tags[0] != 18 {
            output.extend_from_slice(&tags[..15 + size]);
        }
        tags = &tags[15 + size..];
    }
    output
}

#[test]
fn metadata_rejects_unknown_rates_and_preserves_fractional_fps() {
    let r = |num, den| av::AVRational { num, den };
    assert_eq!(
        declared_fps(r(60_000, 1_001), r(59, 1)),
        Some(60_000. / 1_001.)
    );
    assert_eq!(declared_fps(r(1_000, 1), r(25, 1)), Some(25.));
    assert_eq!(declared_fps(r(60, 0), r(0, 1)), None);
    assert_eq!(declared_fps(r(-1, 1), r(25, -1)), None);
    assert_eq!(declared_fps(r(1_000, 1), r(1_000, 1)), None);
    assert_eq!(bitrate(0), None);
    assert_eq!(bitrate(av::AV_NOPTS_VALUE), None);
    assert_eq!(bitrate(128_000), Some(128_000));
}

#[test]
fn pre_cancel_never_connects() {
    let stop = Arc::new(AtomicBool::new(true));
    let source = LiveStream::parse("http://127.0.0.1:1/live.flv").unwrap();
    let (demux, video, audio, stats) = channel(source, stop.clone());
    assert_eq!(stats.tracks(), None);
    demux.run().unwrap();
    assert!(video.decode(&stop, |_| unreachable!()).unwrap().cancelled);
    drop(audio);
    assert_eq!(stats.snapshot().received_bytes, 0);
    assert_eq!(stats.tracks(), None);
}

#[test]
fn http_status_and_invalid_flv_wake_track_waiters() {
    let mut huge = b"FLV\x01\x05\0\0\0\x09\0\0\0\0".to_vec();
    huge.extend_from_slice(&[9, 128, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
    for (code, data, kind) in [
        // 302 缺失 Location。拒绝原因及 HTTP 码要同时传到等待中的轨道。
        (302, vec![], "invalid_input"),
        (403, vec![], "forbidden"),
        (404, vec![], "not_found"),
        (200, b"not an FLV file".to_vec(), "invalid_input"),
        (200, huge, "packet_too_large"),
    ] {
        let (source, _release, server) = serve(code, data, false);
        let stop = Arc::new(AtomicBool::new(false));
        let (demux, video, audio, metrics) = channel(source, stop.clone());
        let receiver = thread::spawn(move || video.decode(&stop, |_| unreachable!()));
        let failure = demux.run().unwrap_err();
        assert_eq!(failure.kind, kind);
        let waiting = receiver.join().unwrap().unwrap_err();
        assert_eq!(waiting.kind, kind);
        assert_eq!(waiting.native_code, failure.native_code);
        for error in [failure, waiting] {
            assert_eq!(
                error.redirect_reason(),
                (code == 302).then_some("redirect_format")
            );
        }
        if code != 200 {
            assert_eq!(failure.native_code, Some(i32::from(code)));
            let d = metrics.snapshot().diagnostic;
            assert_eq!(d.stage, Some("open"));
            assert_eq!(d.native_code, failure.native_code);
        }
        drop(audio);
        server.join().unwrap();
    }
}

#[test]
fn cancel_blocked_probe_and_waiters() {
    let (source, release, server) = serve(200, b"FLV".to_vec(), true);
    let stop = Arc::new(AtomicBool::new(false));
    let (demux, video, audio, stats) = channel(source, stop.clone());
    let task = thread::spawn(move || demux.run());
    let flag = stop.clone();
    let receiver = thread::spawn(move || video.decode(&flag, |_| unreachable!()));
    let start = Instant::now();
    while stats.snapshot().received_bytes != 3 {
        assert!(start.elapsed() < Duration::from_secs(3));
        thread::sleep(Duration::from_millis(5));
    }
    let stop_at = Instant::now();
    stop.store(true, Ordering::Release);
    task.join().unwrap().unwrap();
    assert!(receiver.join().unwrap().unwrap().cancelled);
    assert!(stop_at.elapsed() < Duration::from_secs(2));
    drop((release, audio));
    server.join().unwrap();
}

fn hls_origin() -> (LiveStream, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/index.m3u8", listener.local_addr().unwrap());
    (LiveStream::parse(&url).unwrap(), listener)
}

fn hls_request(listener: &TcpListener) -> TcpStream {
    let timeout = Duration::from_secs(3);
    let deadline = Instant::now() + timeout;
    let client = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(2))
            }
            _ => panic!("未收到预期的 HLS 回环请求"),
        }
    };
    client.set_nonblocking(false).unwrap();
    client.set_read_timeout(Some(timeout)).unwrap();
    client.set_write_timeout(Some(timeout)).unwrap();
    let mut reader = BufReader::new(&client);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert!(reader.read_line(&mut headers).unwrap() > 0);
    }
    client
}

#[test]
fn hls_drop_video_interrupts_stalled_manifest_and_segment() {
    use std::io::Read;

    // 阻塞于首份清单、TS、fMP4 初始化资源或滑窗刷新。服务端仅发送响应头和
    // 极短的前缀，留在 read 等待对端关闭。测试不向解封装线程额外发送 stop。
    const TS: &str = "#EXTINF:1,\nsegment.ts";
    for (stage, playlist, prefix) in [
        ("manifest", "", b"#EXTM3U".as_slice()),
        ("mpegts", TS, b"\x47"),
        (
            "fmp4",
            "#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:1,\nsegment.m4s",
            b"\0\0\0",
        ),
        ("refresh", TS, b"#EXTM3U"),
    ] {
        let (source, listener) = hls_origin();
        let (started, wait) = mpsc::channel();
        let server = thread::spawn(move || {
            let accept = || {
                let mut client = hls_request(&listener);
                write!(client, "HTTP/1.0 200 OK\r\nConnection: close\r\n\r\n").unwrap();
                client
            };
            if !playlist.is_empty() {
                write!(accept(), "#EXTM3U\n#EXT-X-TARGETDURATION:1\n{playlist}\n").unwrap();
            }
            if stage == "refresh" {
                // 一个 MPEG-TS 填充包使首个对象完整结束，随后请求下一份清单。
                let mut null_packet = [0xff; 188];
                null_packet[..4].copy_from_slice(&[0x47, 0x1f, 0xff, 0x10]);
                accept().write_all(&null_packet).unwrap();
            }
            let mut stream = accept();
            stream.write_all(prefix).unwrap();
            started.send(()).unwrap();
            match stream.read(&mut [0; 1]) {
                Ok(n) => n == 0,
                Err(e) => e.kind() == std::io::ErrorKind::ConnectionReset,
            }
        });
        let stop = Arc::new(AtomicBool::new(false));
        let (demux, video, audio, stats) = channel(source, stop.clone());
        let input = thread::spawn(move || demux.run());
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
        if !playlist.is_empty() {
            let deadline = Instant::now() + Duration::from_secs(1);
            while stats.snapshot().received_bytes < prefix.len() as u64 {
                assert!(Instant::now() < deadline, "{stage}");
                thread::sleep(Duration::from_millis(2));
            }
        }
        if stage == "refresh" {
            audio.suspend().unwrap();
        } else {
            drop(audio);
        }
        assert!(!stop.load(Ordering::Acquire));
        let start = Instant::now();
        if stage == "refresh" {
            let decoder_stop = AtomicBool::new(true);
            assert!(
                video
                    .decode(&decoder_stop, |_| unreachable!())
                    .unwrap()
                    .cancelled
            );
        } else {
            drop(video);
        }
        input.join().unwrap().unwrap();
        let released = start.elapsed();
        let closed = server.join().unwrap();
        println!("{stage}: joined={released:?}, peer_closed={closed}");
        assert!(released < Duration::from_secs(2) && closed, "{stage}");
        assert_eq!(stats.snapshot().diagnostic.stage, None);
        assert_eq!(stats.snapshot().bytes, 0);
    }
}

#[test]
fn hls_video_exit_preserves_closed_result_and_audio_drain() {
    for kind in ["eof", "network"] {
        let source = LiveStream::parse("http://127.0.0.1:1/live.m3u8").unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let (demux, video, audio, _) = channel(source, stop.clone());
        demux.shared.close(Err(network(kind, "合成的直播结束")));
        drop(video);
        assert!(!stop.load(Ordering::Acquire));
        assert!(!audio.shared.stopped(true));
        assert_eq!(audio.shared.failure().unwrap().kind, kind);
    }
}

const STEREO: AudioFormat = AudioFormat {
    rate: 48_000,
    channels: 2,
    mask: 3,
};

#[test]
#[ignore = "需要 SIMPLE_LIVE_DESKTOP_TS_DIR 指向 check-hls.py 生成的 fixture-ts，仅回环"]
fn fixture_ts_partial_gop() {
    let dir = std::path::PathBuf::from(
        std::env::var_os("SIMPLE_LIVE_DESKTOP_TS_DIR").expect("missing sample"),
    );
    let first = std::fs::read(dir.join("seg00.ts")).unwrap();
    let second = std::fs::read(dir.join("seg01.ts")).unwrap();
    let mut clean_audio = None;
    let mut clean_pts = Vec::new();
    for partial in [false, true] {
        // check-hls.py 的 H.264 PID 为 256，一秒 30 包，首包含 IDR 和参数集。
        // 保留节目表、音频和后续完整 GOP，模拟非独立分片缺少首个随机访问点。
        let mut video = 0;
        let mut ts = Vec::new();
        let (packets, tail) = first.as_chunks::<188>();
        assert!(tail.is_empty());
        for p in packets {
            assert_eq!(p[0], 0x47);
            if p[1] & 31 == 1 && p[2] == 0 {
                video += usize::from(p[1] & 64 != 0);
                if partial && video == 1 {
                    continue;
                }
            }
            ts.extend_from_slice(p);
        }
        assert_eq!(video, 30);
        ts.extend_from_slice(&second);
        let (source, listener) = hls_origin();
        let server = thread::spawn(move || {
            let list = b"#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\nvideo.ts\n#EXT-X-ENDLIST\n";
            for body in [list.as_slice(), ts.as_slice()] {
                let mut client = hls_request(&listener);
                write!(
                    client,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                let _ = client.write_all(body);
            }
        });
        let stop = Arc::new(AtomicBool::new(false));
        let (demux, video, audio, metrics) = channel(source, stop.clone());
        let input = thread::spawn(move || demux.run());
        let sound = thread::spawn(move || audio.decode(STEREO, &AtomicBool::new(false), |_| true));
        let mut pts = Vec::new();
        let result = video.decode(&stop, |f| {
            pts.push(f.pts_us().unwrap());
            true
        });
        let end = input.join().unwrap();
        let audio = sound.join().unwrap().unwrap();
        server.join().unwrap();
        let snapshot = metrics.snapshot();
        println!(
            "partial={partial} audio_samples={} {snapshot:?}",
            audio.output_samples
        );
        let stats = result.unwrap();
        assert_eq!(end.unwrap_err().kind, "eof");
        assert_eq!(stats.frames, if partial { 30 } else { 60 });
        assert_eq!((snapshot.bytes, snapshot.packets), (0, 0));
        assert_eq!(snapshot.container, Some("mpegts"));
        let d = snapshot.diagnostic;
        assert_eq!((d.stage, d.native_code), (None, None));
        assert_eq!(d.video_codec, Some("h264"));
        assert_eq!((d.width, d.height), (640, 360));
        assert!(d.extradata_bytes > 0);
        assert_eq!(d.video_frames, stats.frames);
        assert_eq!(d.first_video_key, Some(!partial));
        assert_eq!(d.startup_skipped, if partial { 29 } else { 0 });
        assert_eq!(d.key_packets, if partial { 1 } else { 2 });
        assert_eq!(d.video_packets, stats.frames + d.startup_skipped);
        assert!(!audio.cancelled && audio.output_samples > 0);
        let pcm = (
            audio.first_pts_us.unwrap(),
            audio.end_pts_us.unwrap(),
            audio.output_samples,
            audio.discontinuities,
        );
        if partial {
            assert_eq!(pts, clean_pts[30..]);
            assert_eq!(Some(pcm), clean_audio);
        } else {
            clean_pts = pts;
            clean_audio = Some(pcm);
        }
    }
}

#[test]
#[ignore = "需要 SIMPLE_LIVE_DESKTOP_HEVC_FIXTURE 指向带 AAC 的 Enhanced FLV 短样本，仅访问回环"]
fn fixture_a04_live() {
    let path = crate::decode::hevc_fixture();
    let mut expected = Vec::new();
    crate::decode(&path, |frame| {
        expected.push(frame.pts_us());
        true
    })
    .unwrap();
    let body = std::fs::read(path).unwrap();
    let bytes = body.len();
    let (source, _release, server) = serve(200, body, false);
    let stop = Arc::new(AtomicBool::new(false));
    let (demux, video, audio, metrics) = channel(source, stop.clone());
    let input = thread::spawn(move || demux.run());
    let sound = thread::spawn(move || audio.decode(STEREO, &AtomicBool::new(false), |_| true));
    let mut actual = Vec::new();
    let stats = video
        .decode(&stop, |frame| {
            assert_eq!(frame.codec_name(), "hevc");
            actual.push(frame.pts_us());
            true
        })
        .unwrap();
    assert_eq!(input.join().unwrap().unwrap_err().kind, "eof");
    let aac = sound.join().unwrap().unwrap();
    server.join().unwrap();
    assert!(!aac.cancelled && aac.output_samples > 0);
    assert_eq!(actual, expected);
    assert!(!stats.cancelled && stats.frames > 1);
    let tracks = metrics.tracks().unwrap();
    assert_eq!(
        (tracks.video_codec, tracks.audio_codec),
        ("hevc", Some("aac"))
    );
    let queue = metrics.snapshot();
    assert_eq!(queue.received_bytes, bytes as u64);
    assert_eq!((queue.bytes, queue.packets), (0, 0));
    println!("live {stats:?} audio_frames={}", aac.decoded_frames);
}

#[test]
fn audio_suspend_is_exclusive_and_does_not_rearm_on_invalid_attempts() {
    let source = LiveStream::parse("http://127.0.0.1:1/live.flv").unwrap();
    let (_input, _video, audio, metrics) = channel(source, Arc::default());
    let held = audio.claim().unwrap();
    assert_eq!(audio.suspend().unwrap_err().kind, "busy");
    assert!(metrics.0.audio_lane().is_some());
    drop(held);
    audio.suspend().unwrap();
    let decode = |format, stop| audio.decode(format, &AtomicBool::new(stop), |_| unreachable!());
    assert!(decode(STEREO, true).unwrap().cancelled);
    assert!(decode(AudioFormat { rate: 0, ..STEREO }, false).is_err());
    assert!(metrics.0.audio_lane().is_none());
    metrics.disable_audio();
    assert!(decode(STEREO, false).unwrap().cancelled);
    assert!(metrics.0.audio_lane().is_none());
}

#[test]
#[ignore = "需要 target/fixtures/av.flv，仅回环"]
fn fixture_live_suspend_resume_audio_single_connection() {
    let body = cut();
    let bytes = body.len();
    let boundary = |ms| {
        let mut at = 13;
        loop {
            let tag = &body[at..];
            if u32::from_be_bytes([tag[7], tag[4], tag[5], tag[6]]) >= ms {
                return at;
            }
            at += 15 + u32::from_be_bytes([0, tag[1], tag[2], tag[3]]) as usize;
        }
    };
    let (pause, resume) = (boundary(650), boundary(1450));
    // 用三个 FLV 边界约束输入进度，不靠睡眠模拟解码快慢。
    let timeout = Duration::from_secs(3);
    let (source, send, server) = respond(200, move |mut stream, next| {
        stream.write_all(&body[..pause]).unwrap();
        next.recv_timeout(timeout).unwrap();
        stream.write_all(&body[pause..resume]).unwrap();
        next.recv_timeout(timeout).unwrap();
        stream.write_all(&body[resume..]).unwrap();
    });
    let stop = Arc::new(AtomicBool::new(false));
    let (demux, video, audio, metrics) = channel(source, stop.clone());
    let input = thread::spawn(move || demux.run());
    let (progress, ready) = mpsc::channel();
    let picture = thread::spawn(move || {
        let mut pending = Some(progress);
        video.decode(&stop, |frame| {
            if frame.pts_us().is_some_and(|pts| pts >= 1_100_000)
                && let Some(tx) = pending.take()
            {
                tx.send(()).unwrap();
            }
            true
        })
    });
    let (before, after) = thread::scope(|scope| {
        let before = scope
            .spawn(|| {
                audio.decode(STEREO, &AtomicBool::new(false), |block| {
                    block.pts_us < 100_000
                })
            })
            .join()
            .unwrap()
            .unwrap();
        assert!(before.cancelled && before.output_samples > 0);
        let tracks = metrics.tracks().unwrap();
        assert_eq!(tracks.audio_codec, Some("aac"));
        audio.suspend().unwrap();
        audio.suspend().unwrap();
        send.send(()).unwrap();
        ready.recv_timeout(timeout).unwrap();
        assert!(metrics.0.audio_lane().is_none());
        assert_eq!(metrics.tracks(), Some(tracks));
        let decoder = scope.spawn(|| {
            audio.decode(
                AudioFormat {
                    rate: 44_100,
                    ..STEREO
                },
                &AtomicBool::new(false),
                |_| true,
            )
        });
        let start = Instant::now();
        while metrics.0.audio_lane().is_none() {
            assert!(start.elapsed() < timeout);
            thread::sleep(Duration::from_millis(1));
        }
        send.send(()).unwrap();
        (before, decoder.join().unwrap().unwrap())
    });
    assert_eq!(input.join().unwrap().unwrap_err().kind, "eof");
    let video = picture.join().unwrap().unwrap();
    server.join().unwrap();
    assert!(!video.cancelled && video.frames == 120);
    assert!(!after.cancelled && after.drained_samples > 0);
    assert!(after.first_pts_us.unwrap() >= 1_000_000);
    assert!(after.end_pts_us.unwrap() >= 1_950_000);
    let queue = metrics.snapshot();
    assert_eq!(queue.received_bytes, bytes as u64);
    assert_eq!((queue.packets, queue.bytes, queue.span_us), (0, 0, 0));
    assert!(queue.peak_packets <= 256 && queue.peak_bytes <= queue::MAX_BYTES);
    assert!(queue.peak_span_us <= 2_000_000);
    println!(
        "frames={} audio_before={} audio_after={} first_resumed_us={:?}",
        video.frames, before.output_samples, after.output_samples, after.first_pts_us
    );
}

#[test]
#[ignore = "需要 target/fixtures/av.flv"]
fn fixture_live_cut_single_request_and_reopen_audio() {
    let body = cut();
    let bytes = body.len();
    let (source, _release, server) = serve(200, body, false);
    let stop = Arc::new(AtomicBool::new(false));
    let (demux, video, audio, metrics) = channel(source, stop.clone());
    assert_eq!(metrics.tracks(), None);
    let cloned = metrics.clone();
    let input = thread::spawn(move || demux.run());
    let sound = thread::spawn(move || {
        let reset = AtomicBool::new(false);
        let before = audio
            .decode(STEREO, &reset, |block| {
                reset.store(block.pts_us > 100_000, Ordering::Release);
                true
            })
            .unwrap();
        assert!(before.cancelled);
        reset.store(false, Ordering::Release);
        let after = audio
            .decode(
                AudioFormat {
                    rate: 44_100,
                    ..STEREO
                },
                &reset,
                |_| true,
            )
            .unwrap();
        assert!(after.first_pts_us.unwrap() > before.end_pts_us.unwrap());
        assert!(after.drained_samples > 0 && !after.cancelled);
        before.decoded_frames + after.decoded_frames
    });
    let mut selected = None;
    let stats = video
        .decode(&stop, |_| {
            selected.get_or_insert_with(|| cloned.tracks().expect("首帧前应能读取源轨道"));
            true
        })
        .unwrap();
    let end = input.join().unwrap().unwrap_err();
    let audio_frames = sound.join().unwrap();
    server.join().unwrap();
    let queue = metrics.snapshot();
    println!("cut video={stats:?} aac={audio_frames} queue={queue:?}");
    assert_eq!(end.kind, "eof");
    assert_eq!((end.stage, end.native_code), ("network", None));
    assert_eq!(stats.frames, 120);
    assert_eq!(stats.fps, [60, 1]);
    let tracks = metrics.tracks().unwrap();
    assert_eq!(Some(tracks), selected);
    assert_eq!(tracks.video_codec, "h264");
    assert_eq!(tracks.audio_codec, Some("aac"));
    assert_eq!(tracks.sample_rate, Some(48_000));
    assert_eq!(tracks.channels, Some(2));
    assert_eq!(tracks.fps, Some(60.));
    assert_eq!(audio_frames, 94);
    assert_eq!(queue.received_bytes, bytes as u64);
    assert_eq!((queue.packets, queue.bytes, queue.span_us), (0, 0, 0));
    assert!(queue.peak_packets > 0 && queue.peak_packets <= 256);
    assert!(queue.peak_bytes <= queue::MAX_BYTES && queue.peak_span_us <= 2_000_000);
}

#[test]
#[ignore = "需要 target/fixtures/av.flv"]
fn fixture_live_timeout_and_cancel() {
    for cancel in [true, false] {
        let (source, release, server) = serve(200, cut(), true);
        let stop = Arc::new(AtomicBool::new(false));
        let (demux, video, audio, stats) = channel(source, stop.clone());
        drop(audio);
        let start = Instant::now();
        let input = thread::spawn(move || demux.run());
        let mut frames = 0;
        let mut stop_at = None;
        let video_stats = video
            .decode(&stop, |_| {
                frames += 1;
                if cancel && frames == 100 {
                    thread::sleep(Duration::from_millis(50));
                    stop_at = Some(Instant::now());
                    stop.store(true, Ordering::Release);
                }
                true
            })
            .unwrap();
        let result = input.join().unwrap();
        let elapsed = stop_at.unwrap_or(start).elapsed();
        println!("stall cancel={cancel} elapsed={elapsed:?} frames={frames} result={result:?}");
        drop(release);
        server.join().unwrap();
        assert!(frames >= 100);
        assert_eq!(video_stats.cancelled, cancel);
        assert_eq!(stats.snapshot().bytes, 0);
        if cancel {
            result.unwrap();
            assert!(elapsed < Duration::from_secs(2));
        } else {
            let error = result.unwrap_err();
            assert_eq!(error.kind, "timeout");
            assert_eq!(error.exit_code(), 7);
            assert!((4.9..7.0).contains(&elapsed.as_secs_f64()));
        }
    }
}

#[test]
#[ignore = "需要 target/fixtures/av.flv"]
fn fixture_live_backpressure_cancel_releases_packets() {
    let (source, release, server) = serve(200, fixture("av.flv"), true);
    let stop = Arc::new(AtomicBool::new(false));
    let (demux, video, audio, metrics) = channel(source, stop.clone());
    let task = thread::spawn(move || demux.run());
    let start = Instant::now();
    while metrics.snapshot().span_us < 1_900_000 {
        assert!(start.elapsed() < Duration::from_secs(2));
        thread::sleep(Duration::from_millis(5));
    }
    metrics.disable_audio();
    thread::sleep(Duration::from_millis(50));
    let queued = metrics.snapshot();
    assert!(queued.packets > 0 && queued.packets <= 121);
    assert!(queued.peak_bytes <= queue::MAX_BYTES && queued.peak_span_us <= 2_000_000);
    let before = Instant::now();
    stop.store(true, Ordering::Release);
    task.join().unwrap().unwrap();
    assert!(before.elapsed() < Duration::from_secs(2));
    drop((video, audio, release));
    assert_eq!(metrics.snapshot().bytes, 0);
    server.join().unwrap();
}

#[test]
#[ignore = "需要 8 秒真实单调时钟，验证探测期间的总截止时间"]
fn trickle_does_not_extend_open_deadline() {
    let (source, release, server) = respond(200, |mut stream, rx| {
        for byte in b"FLV\x01\x05\0\0\0\x09\0\0\0\0" {
            if stream.write_all(&[*byte]).is_err()
                || !matches!(
                    rx.recv_timeout(Duration::from_millis(900)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                )
            {
                break;
            }
        }
    });
    let (demux, _video, _audio, metrics) = channel(source, Arc::default());
    let start = Instant::now();
    let error = demux.run().unwrap_err();
    let elapsed = start.elapsed();
    drop(release);
    server.join().unwrap();
    println!(
        "trickle elapsed={elapsed:?} bytes={}",
        metrics.snapshot().received_bytes
    );
    assert_eq!(error.kind, "timeout");
    assert!((7.8..9.5).contains(&elapsed.as_secs_f64()));
    assert!(metrics.snapshot().received_bytes > 5);
}

#[test]
#[ignore = "需要 target/fixtures/av.flv"]
fn fixture_live_backpressure_requires_reopen() {
    let (source, release, server) = serve(200, fixture("av.flv"), true);
    let (demux, video, audio, metrics) = channel(source, Arc::default());
    let start = Instant::now();
    let end = demux.run().unwrap_err();
    assert_eq!(end.kind, "queue_stalled");
    assert!(start.elapsed() >= Duration::from_secs(2));
    let full = metrics.snapshot();
    println!("backpressure elapsed={:?} queue={full:?}", start.elapsed());
    assert!((1_900_000..=2_000_000).contains(&full.span_us));
    assert!(full.bytes <= queue::MAX_BYTES && full.packets <= 256);
    drop((video, audio, release));
    assert_eq!(metrics.snapshot().bytes, 0);
    server.join().unwrap();
}

#[test]
#[ignore = "需要 target/fixtures/short.flv 无音轨样本"]
fn fixture_live_video_only() {
    let (source, _release, server) = serve(200, fixture("short.flv"), false);
    let stop = Arc::new(AtomicBool::new(false));
    let (demux, video, audio, stats) = channel(source, stop.clone());
    let input = thread::spawn(move || demux.run());
    let error = audio.decode(STEREO, &stop, |_| unreachable!()).unwrap_err();
    assert_eq!(error.kind, "no_audio");
    drop(audio);
    assert!(video.decode(&stop, |_| true).unwrap().frames > 0);
    assert_eq!(input.join().unwrap().unwrap_err().kind, "eof");
    assert_eq!(stats.snapshot().packets, 0);
    let tracks = stats.tracks().unwrap();
    assert_eq!(tracks.video_codec, "h264");
    assert_eq!(tracks.audio_codec, None);
    assert_eq!(tracks.audio_bps, None);
    assert_eq!(tracks.channels, None);
    assert_eq!(tracks.sample_rate, None);
    server.join().unwrap();
}
