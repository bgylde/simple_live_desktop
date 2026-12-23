use super::*;
use std::{sync::mpsc, thread, time::Duration};

const HEADER: &[u8] = b"FLV\x01\x05\x00\x00\x00\x09\x00\x00\x00\x00";
const ASC: &[u8] = &[0xaf, 0, 0x11, 0x90];
// 与 simple_live_flv 合成测试同源的 640×360 High Profile 配置。
const AVC: &[u8] = &[
    0x17, 0, 0, 0, 0, 1, 100, 0, 30, 255, 225, 0, 25, 0x67, 0x64, 0, 0x1e, 0xac, 0xb4, 5, 1, 0x7f,
    0xcb, 0x80, 0x88, 0, 0, 3, 0, 8, 0, 0, 3, 1, 0x90, 0x78, 0xb1, 0x75, 1, 0, 4, 0x68, 0xef, 0x3c,
    0xb0, 0xfd, 0xf8, 0xf8, 0,
];

fn tag(kind: u8, ms: u32, data: &[u8]) -> Vec<u8> {
    let size = data.len() as u32;
    let mut out = vec![kind];
    out.extend_from_slice(&size.to_be_bytes()[1..]);
    out.extend_from_slice(&ms.to_be_bytes()[1..]);
    out.extend_from_slice(&[(ms >> 24) as u8, 0, 0, 0]);
    out.extend_from_slice(data);
    out.extend_from_slice(&(size + 11).to_be_bytes());
    out
}

fn audio() -> Arc<FlvDemuxer> {
    let parser = FlvDemuxer::new();
    let batch = parser.push([HEADER, &tag(8, 0, ASC)].concat()).unwrap();
    assert!(!batch.more && batch.events.len() == 2);
    parser
}

#[test]
fn signed_timestamps_and_codec_payloads_work_even_bytewise() {
    let data = [
        HEADER,
        &tag(9, 0, AVC),
        &tag(8, 0, ASC),
        &tag(9, 7, &[0x17, 1, 255, 255, 241, 0, 0, 0, 2, 0x65, 0x80]),
        &tag(8, 21, &[0xaf, 1, 10, 20]),
        &tag(9, 41, &[0x17, 2, 0, 0, 0]),
    ]
    .concat();
    for size in [1, 3, 47, MAX_INPUT] {
        let parser = FlvDemuxer::new();
        let mut events = Vec::new();
        for chunk in data.chunks(size) {
            let batch = parser.push(chunk.to_vec()).unwrap();
            assert!(!batch.more);
            events.extend(batch.events);
        }
        assert!(matches!(events.as_slice(), [
            FlvEvent::Header { audio: true, video: true },
            FlvEvent::AvcConfig { id:1, width:640, height:360, sps, pps },
            FlvEvent::AacConfig { id:1, sample_rate:48000, channels:2, asc },
            FlvEvent::Sample { video:true, config_id:1, timeline:0, dts_us:7000, pts_us:-8000, keyframe:true, data:video },
            FlvEvent::Sample { video:false, config_id:1, timeline:0, dts_us:21000, pts_us:21000, keyframe:false, data:audio },
            FlvEvent::VideoEnd,
        ] if sps.starts_with(&[0,0,0,1,0x67]) && pps.starts_with(&[0,0,0,1,0x68]) &&
              asc == &[0x11,0x90] && video == &[0,0,0,1,0x65,0x80] && audio == &[10,20]));
        assert_eq!(parser.finish(), Ok(()));
        assert_eq!(parser.finish(), Ok(()));
        assert!(matches!(parser.push(vec![1]), Err(LiveError::InvalidInput)));
        assert_eq!(parser.failure_detail(), None);
    }
}

#[test]
fn hevc_tags_preserve_parameter_sets_and_signed_composition_time() {
    // 只保留 720p 合成矩阵的 hvcC 和一个最小 IRAP 头部。
    const HVCC: &[u8] = &[
        1, 1, 96, 0, 0, 0, 144, 0, 0, 0, 0, 0, 93, 240, 0, 252, 253, 248, 248, 0, 0, 15, 3, 32, 0,
        1, 0, 24, 64, 1, 12, 1, 255, 255, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 93, 186, 2,
        64, 33, 0, 1, 0, 41, 66, 1, 1, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 93, 160, 2,
        128, 128, 45, 22, 91, 169, 36, 202, 240, 22, 128, 128, 0, 0, 3, 0, 128, 0, 0, 15, 4, 34, 0,
        1, 0, 7, 68, 1, 193, 114, 180, 34, 64,
    ];
    let sample = [0, 0, 0, 3, 0x28, 1, 0xaf];
    for (header, packet, end) in [
        (b"\x90hvc1", &b"\x91hvc1\xff\xff\xfa"[..], b"\x92hvc1"),
        (
            b"\x1c\0\0\0\0",
            &b"\x1c\x01\xff\xff\xfa"[..],
            b"\x1c\x02\0\0\0",
        ),
    ] {
        let stream = [
            HEADER,
            &tag(9, 0, &[&header[..], HVCC].concat()),
            &tag(9, 3, &[packet, &sample].concat()),
            &tag(9, 4, end),
        ]
        .concat();
        let demux = FlvDemuxer::new();
        let mut events = vec![];
        for data in stream.chunks(3) {
            let batch = demux.push(data.to_vec()).unwrap();
            assert!(!batch.more);
            events.extend(batch.events);
        }
        assert!(matches!(events.as_slice(), [
            FlvEvent::Header { .. },
            FlvEvent::HevcConfig { id: 1, width: 1280, height: 720, bit_depth: 8, vps, sps, pps },
            FlvEvent::Sample { video: true, config_id: 1, timeline: 0, dts_us: 3000, pts_us: -3000, keyframe: true, data },
            FlvEvent::VideoEnd,
        ] if vps.starts_with(&[0,0,0,1,64]) && sps.starts_with(&[0,0,0,1,66]) &&
             pps.starts_with(&[0,0,0,1,68]) && data == &[0,0,0,1,0x28,1,0xaf]));
        assert_eq!(events[1].bytes(), 24 + 41 + 7 + 12);
        assert_eq!(demux.finish(), Ok(()));
    }
}

#[test]
fn changed_configs_and_timeline_wait_for_idr() {
    let mut updated = AVC.to_vec();
    updated[9] = 0xfd; // 两字节 NAL 长度。
    let mut data = [
        HEADER,
        &tag(9, 0, AVC),
        &tag(9, 0, AVC),
        &tag(9, 0, &[0x17, 1, 0, 0, 0, 0, 0, 0, 2, 0x65, 1]),
        &tag(9, 40, &updated),
        &tag(9, 40, &[0x27, 1, 0, 0, 0, 0, 2, 0x41, 1]),
        &tag(9, 80, &[0x17, 1, 0, 0, 0, 0, 2, 0x65, 1]),
    ]
    .concat();
    data.extend(tag(8, 0, ASC));
    data.extend(tag(8, 0, ASC));
    data.extend(tag(8, 0, &[0xaf, 0, 0x12, 8]));
    data.extend(tag(8, 80, &[0xaf, 1, 1]));
    data.extend(tag(8, 7100, &[0xaf, 1, 2]));
    data.extend(tag(9, 7110, &[0x27, 1, 0, 0, 0, 0, 2, 0x41, 1]));
    data.extend(tag(9, 7150, &[0x17, 1, 0, 0, 0, 0, 2, 0x65, 1]));
    let batch = FlvDemuxer::new().push(data).unwrap();
    assert!(matches!(
        batch.events.as_slice(),
        [
            FlvEvent::Header { .. },
            FlvEvent::AvcConfig { id: 1, .. },
            FlvEvent::Sample { config_id: 1, .. },
            FlvEvent::AvcConfig { id: 2, .. },
            FlvEvent::Sample {
                config_id: 2,
                dts_us: 80000,
                ..
            },
            FlvEvent::AacConfig { id: 1, .. },
            FlvEvent::AacConfig {
                id: 2,
                channels: 1,
                sample_rate: 44100,
                ..
            },
            FlvEvent::Sample {
                config_id: 2,
                timeline: 0,
                ..
            },
            FlvEvent::Sample {
                config_id: 2,
                timeline: 1,
                video: false,
                ..
            },
            FlvEvent::Sample {
                config_id: 2,
                timeline: 1,
                video: true,
                keyframe: true,
                dts_us: 7150000,
                ..
            },
        ]
    ));
}

#[test]
fn event_bound_and_rejected_calls_preserve_pending_tail() {
    let parser = audio();
    assert!(matches!(parser.push(vec![]), Err(LiveError::InvalidInput)));
    assert!(matches!(
        parser.push(vec![0; MAX_INPUT + 1]),
        Err(LiveError::InvalidInput)
    ));
    assert!(matches!(parser.drain(), Err(LiveError::InvalidInput)));
    assert_eq!(parser.failure_detail(), None);
    let data = (0..135)
        .flat_map(|i| tag(8, i, &[0xaf, 1, i as u8]))
        .collect();
    let mut batch = parser.push(data).unwrap();
    let mut found = vec![];
    loop {
        for event in batch.events {
            let FlvEvent::Sample { data, .. } = event else {
                panic!()
            };
            found.extend(data);
        }
        if !batch.more {
            break;
        }
        assert_eq!(found.len() % MAX_EVENTS, 0);
        assert_eq!(parser.finish(), Err(LiveError::InvalidInput));
        assert!(matches!(parser.push(vec![1]), Err(LiveError::InvalidInput)));
        assert_eq!(parser.failure_detail(), None);
        batch = parser.drain().unwrap();
    }
    assert_eq!(found, (0u8..135).collect::<Vec<_>>());
    assert_eq!(parser.finish(), Ok(()));
}

#[test]
fn byte_budget_holds_at_most_one_deferred_packet_and_never_fragments_a_sample() {
    let packet = |size: usize| {
        let mut body = vec![0xaf, 1];
        body.resize(size + 2, 3);
        tag(8, 0, &body)
    };
    let parser = audio();
    let data = [packet(51_000), packet(25_000)].concat();
    assert!(
        parser
            .push(data[..14_000].to_vec())
            .unwrap()
            .events
            .is_empty()
    );
    let one = parser.push(data[14_000..].to_vec()).unwrap();
    assert!(one.more && one.events.len() == 1 && one.events[0].bytes() == 51_000);
    let two = parser.drain().unwrap();
    assert!(!two.more && two.events.len() == 1 && two.events[0].bytes() == 25_000);

    let size = simple_live_flv::MAX_AUDIO_BYTES - 2;
    let data = [packet(size), packet(7)].concat();
    let mut chunks = data.chunks(MAX_INPUT);
    for _ in 0..8 {
        let batch = parser.push(chunks.next().unwrap().to_vec()).unwrap();
        assert!(!batch.more && batch.events.is_empty());
    }
    let large = parser.push(chunks.next().unwrap().to_vec()).unwrap();
    assert!(large.more && large.events.len() == 1 && large.events[0].bytes() == size);
    let small = parser.drain().unwrap();
    assert!(!small.more && small.events.len() == 1 && small.events[0].bytes() == 7);
    assert_eq!(parser.finish(), Ok(()));
}

#[test]
fn truncation_corruption_unknown_codec_and_overflow_have_stable_errors() {
    let data = tag(8, 0, &[0xaf, 1, 7, 8]);
    for cut in 1..data.len() {
        let parser = audio();
        assert!(parser.push(data[..cut].to_vec()).unwrap().events.is_empty());
        assert_eq!(parser.failure_detail(), None);
        assert_eq!(parser.finish(), Err(LiveError::Malformed));
        assert_eq!(parser.failure_detail().as_deref(), Some("flv_truncated"));
        assert_eq!(parser.finish(), Err(LiveError::Malformed));
        assert_eq!(parser.failure_detail().as_deref(), Some("flv_truncated"));
    }
    let mut bad = data;
    *bad.last_mut().unwrap() ^= 1;
    for (payload, expected) in [
        (bad, LiveError::Malformed),
        (tag(9, 0, &[0x1d, 0, 0, 0, 0]), LiveError::Unsupported),
        (tag(9, 0, &[0x1c, 0, 0, 0, 0]), LiveError::Malformed),
        (
            vec![9, 0xff, 0xff, 0xff, 0, 0, 0, 0, 0, 0, 0],
            LiveError::Malformed,
        ),
    ] {
        let parser = audio();
        assert!(matches!(parser.push(payload),Err(e) if e == expected));
        assert_eq!(parser.finish(), Err(expected));
    }
    assert_eq!(micros(i64::MAX), Err(LiveError::Malformed));
    assert_eq!(micros(i64::MIN), Err(LiveError::Malformed));
    assert_eq!(id64(u64::MAX), Err(LiveError::Malformed));
}

#[test]
fn fragmented_errors_expose_only_the_matching_parser_code() {
    let with_header = |item: Vec<u8>| [HEADER, &item].concat();
    let mut previous = tag(8, 0, ASC);
    *previous.last_mut().unwrap() ^= 1;
    let mismatched = tag(9, 1, &[0x27, 1, 0, 0, 0, 0, 0, 0, 2, 0x65, 0x80]);
    for (bytes, expected, code) in [
        (
            b"NotHeader".to_vec(),
            LiveError::Malformed,
            "flv_invalid_header",
        ),
        (
            with_header(tag(0x29, 0, ASC)),
            LiveError::Malformed,
            "flv_invalid_tag",
        ),
        (
            with_header(previous),
            LiveError::Malformed,
            "flv_previous_size",
        ),
        (
            with_header(vec![9, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0]),
            LiveError::Malformed,
            "flv_size_limit",
        ),
        (
            with_header(tag(9, 0, &[0x1d, 0, 0, 0, 0])),
            LiveError::Unsupported,
            "flv_unsupported_codec",
        ),
        (
            with_header(tag(8, 0, &[0xaf, 0, 0x0a, 0x10])),
            LiveError::Unsupported,
            "flv_unsupported_config",
        ),
        (
            with_header(tag(8, 0, &[0xaf, 0, 0x12])),
            LiveError::Malformed,
            "flv_invalid_config",
        ),
        (
            with_header(tag(8, 0, &[0xaf, 1, 7])),
            LiveError::Malformed,
            "flv_missing_config",
        ),
        (
            with_header(tag(8, 0, &[0xaf, 1])),
            LiveError::Malformed,
            "flv_invalid_sample",
        ),
        (
            [HEADER, &tag(9, 0, AVC), &mismatched].concat(),
            LiveError::Malformed,
            "flv_invalid_keyframe",
        ),
    ] {
        for size in [1, 7, MAX_INPUT] {
            let parser = FlvDemuxer::new();
            let result = bytes.chunks(size).try_for_each(|part| {
                assert_eq!(parser.failure_detail(), None);
                parser.push(part.to_vec()).map(|_| ())
            });
            assert_eq!(result, Err(expected));
            assert_eq!(parser.failure_detail().as_deref(), Some(code));
            assert_eq!(parser.finish(), Err(expected));
            assert_eq!(parser.failure_detail().as_deref(), Some(code));
        }
    }
    assert_eq!(
        failure_code(Error::TimestampOverflow),
        Some("flv_timestamp_overflow")
    );
    assert_eq!(failure_code(Error::Finished), None);
    assert_eq!(failure_code(Error::Cancelled), None);
}

#[test]
fn deferred_failure_is_visible_only_after_drain_and_hidden_when_busy_or_cancelled() {
    let parser = audio();
    let mut data: Vec<_> = (0..MAX_EVENTS)
        .flat_map(|i| tag(8, i as u32, &[0xaf, 1, 7]))
        .collect();
    data.extend(tag(8, 100, &[0xaf, 1]));
    let batch = parser.push(data).unwrap();
    assert!(batch.more && batch.events.len() == MAX_EVENTS);
    assert_eq!(parser.finish(), Err(LiveError::InvalidInput));
    assert_eq!(parser.failure_detail(), None);
    assert!(matches!(parser.drain(), Err(LiveError::Malformed)));
    assert_eq!(
        parser.failure_detail().as_deref(),
        Some("flv_invalid_sample")
    );
    let guard = parser.input.lock().unwrap();
    assert_eq!(parser.failure_detail(), None);
    drop(guard);
    assert_eq!(
        parser.failure_detail().as_deref(),
        Some("flv_invalid_sample")
    );
    parser.cancel();
    assert_eq!(parser.failure_detail(), None);
    assert_eq!(parser.finish(), Err(LiveError::Cancelled));
    assert_eq!(parser.failure_detail(), None);
}

#[test]
fn cancellation_does_not_wait_for_parser_or_affect_the_next_attempt() {
    let parser = audio();
    let guard = parser.input.lock().unwrap();
    assert!(matches!(parser.push(vec![8]), Err(LiveError::InvalidInput)));
    let (notify, done) = mpsc::channel();
    let old = parser.clone();
    let worker = thread::spawn(move || {
        old.cancel();
        old.cancel();
        notify.send(()).unwrap();
    });
    done.recv_timeout(Duration::from_secs(2)).unwrap();
    drop(guard);
    worker.join().unwrap();
    assert_eq!(parser.finish(), Err(LiveError::Cancelled));
    assert!(matches!(parser.push(vec![8]), Err(LiveError::Cancelled)));
    assert!(matches!(parser.drain(), Err(LiveError::Cancelled)));
    assert_eq!(parser.failure_detail(), None);
    assert_eq!(audio().finish(), Ok(()));
}
