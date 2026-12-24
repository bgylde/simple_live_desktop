use crate::cabi::{sl_ohos_invoke_json, sl_ohos_release_handle, sl_ohos_string_free};
use crate::demux::{CODEC_AVC, LiveDemuxer, MediaEvent};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::ffi::{CStr, CString};

fn invoke(method: &str, params: Value) -> Value {
    let m = CString::new(method).unwrap();
    let p = CString::new(params.to_string()).unwrap();
    unsafe {
        let raw = sl_ohos_invoke_json(m.as_ptr(), p.as_ptr());
        let text = CStr::from_ptr(raw).to_str().unwrap().to_owned();
        sl_ohos_string_free(raw);
        serde_json::from_str(&text).unwrap()
    }
}

#[test]
fn rpc_core_api_and_qr_and_overlay_roundtrip() {
    let ver = invoke("core_api_version", json!({}));
    assert_eq!(ver["ok"], true);
    assert_eq!(ver["data"], 2);

    let qr = invoke("encode_qr", json!({ "text": "http://192.168.1.10:23234" }));
    assert_eq!(qr["ok"], true);
    let side = qr["data"]["side"].as_i64().unwrap() as usize;
    let modules = qr["data"]["modules"].as_array().unwrap();
    assert_eq!(side * side, modules.len());

    let valid = invoke("overlay_valid_patterns", json!({ "patterns": ["^666+$"] }));
    assert_eq!(valid["data"], true);

    let overlay = invoke(
        "overlay_create",
        json!({
            "widthDp": 800.0,
            "heightDp": 450.0,
            "fontDp": 18,
            "areaPercent": 50,
            "blocked": ["屏蔽"],
            "patterns": []
        }),
    );
    assert_eq!(overlay["ok"], true);
    let h = overlay["data"].as_u64().unwrap();
    let prep = invoke(
        "overlay_prepare",
        json!({
            "overlay": h,
            "batchId": 1,
            "nowMs": 0,
            "items": [
                { "text": "屏蔽词", "color": -1, "placement": "scroll" },
                { "text": "你好", "color": -1, "placement": "scroll" }
            ]
        }),
    );
    assert_eq!(prep["ok"], true);
    assert_eq!(prep["data"], json!([1]));

    let placed = invoke(
        "overlay_place",
        json!({ "overlay": h, "batchId": 1, "nowMs": 0, "widthsDp": [0.0, 48.0] }),
    );
    assert_eq!(placed["ok"], true);
    assert_eq!(placed["data"]["added"].as_array().unwrap().len(), 1);
    sl_ohos_release_handle(h);
}

#[test]
fn rpc_library_follow_history_keywords_and_undo() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("ohos.db").to_string_lossy().into_owned();
    let opened = invoke("lib_open", json!({ "path": db_path }));
    assert_eq!(opened["ok"], true);
    let lib = opened["data"].as_u64().unwrap();

    let room = json!({
        "site": "bilibili",
        "id": "12345",
        "title": "测试直播间",
        "anchor": "主播A",
        "cover": "",
        "avatar": "",
        "online": 100,
        "live": true
    });
    assert_eq!(
        invoke(
            "lib_follow",
            json!({ "library": lib, "room": room, "enabled": true })
        )["ok"],
        true
    );
    assert_eq!(
        invoke(
            "lib_followed",
            json!({ "library": lib, "site": "bilibili", "id": "12345" })
        )["data"],
        true
    );
    assert_eq!(
        invoke("lib_watched", json!({ "library": lib, "room": room }))["ok"],
        true
    );
    assert_eq!(
        invoke(
            "lib_rooms",
            json!({ "library": lib, "history": false, "page": 1 })
        )["data"]["rooms"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        invoke("lib_watch_history", json!({ "library": lib, "page": 1 }))["data"]["records"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    assert_eq!(
        invoke(
            "lib_save_keywords",
            json!({ "library": lib, "data": "[\"测试\"]" })
        )["ok"],
        true
    );
    assert_eq!(
        invoke("lib_keywords", json!({ "library": lib }))["data"],
        json!(["测试"])
    );
    assert_eq!(invoke("lib_undo", json!({ "library": lib }))["data"], 1);
    assert_eq!(
        invoke("lib_keywords", json!({ "library": lib }))["data"],
        json!([])
    );
    sl_ohos_release_handle(lib);
}

fn make_ts_packet(pid: u16, pusi: bool, payload: &[u8]) -> Vec<u8> {
    let mut pkt = vec![0xffu8; 188];
    pkt[0] = 0x47;
    pkt[1] = (if pusi { 0x40 } else { 0x00 }) | ((pid >> 8) as u8 & 0x1f);
    pkt[2] = pid as u8;
    pkt[3] = 0x10; // payload only
    let copy = payload.len().min(184);
    pkt[4..4 + copy].copy_from_slice(&payload[..copy]);
    pkt
}

#[test]
fn mpegts_demuxer_emits_header_avc_config_and_aac_sample() {
    let (mut demux, _) = LiveDemuxer::from_name("mpegts").unwrap();
    let mut out = VecDeque::new();

    // PAT pointing program 1 -> PMT PID 0x100
    let pat = [
        0x00, // pointer
        0x00, 0xb0, 0x0d, 0x00, 0x01, 0xc1, 0x00, 0x00, 0x00, 0x01, 0xe1,
        0x00, // prog 1 -> pid 0x100
        0x00, 0x00, 0x00, 0x00,
    ];
    // PMT: video H.264 pid 0x101, audio AAC pid 0x102
    let pmt = [
        0x00, // pointer
        0x02, 0xb0, 0x17, 0x00, 0x01, 0xc1, 0x00, 0x00, 0xe1, 0x01, 0xf0, 0x00, 0x1b, 0xe1, 0x01,
        0xf0, 0x00, 0x0f, 0xe1, 0x02, 0xf0, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];
    // Video PES with SPS + PPS + IDR
    let mut vpes = vec![
        0, 0, 1, 0xe0, 0, 0, 0x80, 0x80, 5, 0x21, 0x00, 0x01, 0x00, 0x01,
    ];
    vpes.extend_from_slice(&[0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1e]);
    vpes.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80]);
    vpes.extend_from_slice(&[0, 0, 0, 1, 0x65, 0x88, 0x84, 0x21]);
    // Audio PES with 1 ADTS AAC frame (48kHz, 2ch, 10 bytes total)
    let mut apes = vec![
        0, 0, 1, 0xc0, 0, 0, 0x80, 0x80, 5, 0x21, 0x00, 0x01, 0x00, 0x01,
    ];
    apes.extend_from_slice(&[0xff, 0xf1, 0x4c, 0x80, 0x01, 0x5f, 0xfc, 0x21, 0x10, 0x04]);

    let mut stream = Vec::new();
    stream.extend_from_slice(&make_ts_packet(0, true, &pat));
    stream.extend_from_slice(&make_ts_packet(0x100, true, &pmt));
    stream.extend_from_slice(&make_ts_packet(0x101, true, &vpes));
    stream.extend_from_slice(&make_ts_packet(0x102, true, &apes));
    demux.push(&stream, &mut out).unwrap();
    demux.finish(&mut out);

    assert!(out.iter().any(|e| matches!(
        e,
        MediaEvent::Header {
            has_audio: true,
            has_video: true,
            container: "mpegts"
        }
    )));
    assert!(out.iter().any(|e| matches!(
        e,
        MediaEvent::VideoConfig {
            codec: CODEC_AVC,
            ..
        }
    )));
    assert!(out.iter().any(|e| matches!(
        e,
        MediaEvent::Sample {
            video: true,
            keyframe: true,
            ..
        }
    )));
    assert!(out.iter().any(|e| matches!(
        e,
        MediaEvent::AudioConfig {
            sample_rate: 48000,
            channels: 2,
            ..
        }
    )));
    assert!(
        out.iter()
            .any(|e| matches!(e, MediaEvent::Sample { video: false, .. }))
    );

    for chunk_size in [1, 17, 187, 188, 189, 512] {
        let (mut split, _) = LiveDemuxer::from_name("mpegts").unwrap();
        let mut events = VecDeque::new();
        for part in stream.chunks(chunk_size) {
            split.push(part, &mut events).unwrap();
        }
        split.finish(&mut events);
        assert_eq!(events, out, "chunk_size = {chunk_size}");
    }
}

fn mp4_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = (8 + payload.len()) as u32;
    [&size.to_be_bytes()[..], kind, payload].concat()
}

fn audio_init(mdhd: &[u8]) -> Vec<u8> {
    let mut tkhd = [0; 24];
    tkhd[15] = 1;
    let mut entry = [0; 28];
    entry[17] = 2;
    entry[24..26].copy_from_slice(&48000u16.to_be_bytes());
    let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1];
    stsd.extend(mp4_box(b"mp4a", &entry));
    let mdia = [
        mp4_box(b"mdhd", mdhd),
        mp4_box(b"hdlr", b"\0\0\0\0\0\0\0\0soun"),
        mp4_box(b"minf", &mp4_box(b"stbl", &mp4_box(b"stsd", &stsd))),
    ]
    .concat();
    let trak = [mp4_box(b"tkhd", &tkhd), mp4_box(b"mdia", &mdia)].concat();
    mp4_box(b"moov", &mp4_box(b"trak", &trak))
}

fn audio_fragment(count: u32, size: u32) -> Vec<u8> {
    let tfhd = mp4_box(b"tfhd", &[0, 0, 0, 0, 0, 0, 0, 1]);
    // 8 moof + 8 traf + 16 tfhd + 24 trun + 8 free + 16 mdat 扩展头 + 1 填充
    let trun: Vec<u8> = [0x201, count, 81, size]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect();
    let traf = mp4_box(b"traf", &[tfhd, mp4_box(b"trun", &trun)].concat());
    [
        mp4_box(b"moof", &traf),
        mp4_box(b"free", &[]),
        b"\0\0\0\x01mdat".to_vec(),
        20u64.to_be_bytes().to_vec(),
        vec![0, 1, 2, 3],
    ]
    .concat()
}

#[test]
fn fmp4_chunk_boundaries_preserve_extended_mdat_offset() {
    let mut mdhd = [0; 20];
    mdhd[12..16].copy_from_slice(&48000u32.to_be_bytes());
    let input = [audio_init(&mdhd), audio_fragment(1, 3)].concat();
    for chunk_size in [1, 7, 16, 63, input.len()] {
        let (mut d, _) = LiveDemuxer::from_name("fmp4").unwrap();
        let mut out = VecDeque::new();
        for chunk in input.chunks(chunk_size) {
            d.push(chunk, &mut out).unwrap();
        }
        assert_eq!(out.len(), 3);
        assert!(
            matches!(out.back(), Some(MediaEvent::Sample { video: false, data, .. }) if data == &[1, 2, 3])
        );
    }
}

#[test]
fn fmp4_rejects_unbounded_boxes_and_invalid_runs_without_allocating_samples() {
    for size in [0u32, 7, 64 * 1024 * 1024 + 1] {
        let (mut d, _) = LiveDemuxer::from_name("fmp4").unwrap();
        let header = [&size.to_be_bytes()[..], b"mdat"].concat();
        assert!(d.push(&header, &mut VecDeque::new()).is_err());
    }
    for (count, size) in [(u32::MAX, 0), (2, 1), (1, 0), (1, 4)] {
        let (mut d, _) = LiveDemuxer::from_name("fmp4").unwrap();
        let mut out = VecDeque::new();
        d.push(&audio_init(&[0; 20]), &mut out).unwrap();
        out.clear();
        assert!(d.push(&audio_fragment(count, size), &mut out).is_err());
        assert!(out.is_empty());
    }
}

#[test]
fn fmp4_truncated_version_one_mdhd_is_ignored() {
    let (mut d, _) = LiveDemuxer::from_name("fmp4").unwrap();
    let mut out = VecDeque::new();
    let mut mdhd = [0; 20];
    mdhd[0] = 1;
    d.push(&audio_init(&mdhd), &mut out).unwrap();
    assert!(out.is_empty());
}

fn playback_ticket(url: &str) -> u64 {
    use crate::handles::{self, HandleValue};
    use simple_live_sites::{Playback, Room, RoomEntry, Source, VideoCodec};
    let source = json!({"url": url, "line_id": "1", "quality_id": "hd"});
    let stream = player_net::LiveStream::from_json(&serde_json::to_vec(&source).unwrap()).unwrap();
    let entry = simple_live_ffi::RoomEntry::try_from(RoomEntry::Playable(
        Playback {
            room: Room {
                site: "bilibili".into(),
                id: "123".into(),
                live: true,
                ..Default::default()
            },
            qualities: Vec::new(),
            sources: vec![Source {
                label: "线路".into(),
                stream,
                video_codec: VideoCodec::Avc,
            }],
        },
        None,
    ))
    .unwrap();
    handles::insert(HandleValue::Ticket(entry.ticket.unwrap()))
}

#[test]
fn releasing_prepared_reader_cancels_pending_open_without_reusing_handle() {
    use crate::cabi::{sl_ohos_media_connect, sl_ohos_media_prepare};
    use crate::handles;
    let ticket = playback_ticket("https://fixture.invalid/live.flv");
    assert_eq!(sl_ohos_media_prepare(ticket, -1), 0);
    let pending = sl_ohos_media_prepare(ticket, 0);
    let reader = handles::stream(pending).unwrap();
    let next = sl_ohos_media_prepare(ticket, 0);
    assert_ne!(pending, next);
    sl_ohos_release_handle(ticket);
    sl_ohos_release_handle(pending);
    assert_eq!(reader.open(), Err(simple_live_ffi::LiveError::Cancelled));
    assert!(handles::stream(next).is_some());
    let mut media = 0;
    unsafe {
        assert_eq!(
            sl_ohos_media_connect(pending, &mut media, std::ptr::null_mut()),
            -1
        );
    }
    assert_eq!(media, 0);
    sl_ohos_release_handle(next);
}

#[test]
fn media_session_cancel_discards_queued_samples_and_release_is_idempotent() {
    use crate::cabi::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    // 音频 FLV 头、AAC 配置和一个待播放的音频包。
    const FLV: &[u8] = b"FLV\x01\x04\0\0\0\x09\0\0\0\0\
        \x08\0\0\x04\0\0\0\0\0\0\0\xaf\0\x11\x90\0\0\0\x0f\
        \x08\0\0\x05\0\0\0\0\0\0\0\xaf\x01\x01\x02\x03\0\0\0\x10";
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let ticket = playback_ticket(&format!(
        "http://{}/live.flv",
        listener.local_addr().unwrap()
    ));
    let server = std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        for line in BufReader::new(&peer).lines() {
            if line.unwrap().is_empty() {
                break;
            }
        }
        write!(
            peer,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            FLV.len()
        )
        .unwrap();
        peer.write_all(FLV).unwrap();
    });
    let reader = sl_ohos_media_prepare(ticket, 0);
    assert_ne!(reader, 0);
    sl_ohos_release_handle(ticket);
    let mut handle = 0;
    unsafe {
        assert_eq!(
            sl_ohos_media_connect(reader, &mut handle, std::ptr::null_mut()),
            0
        );
        let mut event: SlMediaEvent = std::mem::zeroed();
        assert_eq!(sl_ohos_media_poll(handle, &mut event), 0);
        assert_eq!(event.kind, crate::demux::EVENT_HEADER);
        sl_ohos_media_event_free(&mut event);
        assert_eq!(sl_ohos_media_poll(handle, &mut event), 0);
        assert_eq!(event.kind, crate::demux::EVENT_AUDIO_CONFIG);
        assert!(!event.data.is_null());
        sl_ohos_media_event_free(&mut event);
        assert!(event.data.is_null());
        sl_ohos_media_cancel(handle);
        let mut stats: SlMediaStats = std::mem::zeroed();
        assert_eq!(sl_ohos_media_stats(handle, &mut stats), 0);
        assert_eq!(stats.container_kind, crate::demux::CONTAINER_FLV);
        assert!(stats.received_bytes > 0);
        assert_eq!(stats.cancelled, 1);
        for _ in 0..2 {
            assert_eq!(sl_ohos_media_poll(handle, &mut event), 0);
            assert_eq!(event.kind, crate::demux::EVENT_ERROR);
            assert!(
                CStr::from_ptr(event.detail)
                    .to_bytes()
                    .starts_with(b"cancelled")
            );
            sl_ohos_media_event_free(&mut event);
            sl_ohos_release_handle(handle);
        }
    }
    sl_ohos_release_handle(reader);
    server.join().unwrap();
}
