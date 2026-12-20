use super::*;

// 仅保留 720p 测试图的 hvcC 配置，不含视频帧或编码器元数据。
const HVCC: &[u8] = &[
    1, 1, 96, 0, 0, 0, 144, 0, 0, 0, 0, 0, 93, 240, 0, 252, 253, 248, 248, 0, 0, 15, 3, 32, 0, 1,
    0, 24, 64, 1, 12, 1, 255, 255, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 93, 186, 2, 64, 33,
    0, 1, 0, 41, 66, 1, 1, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 93, 160, 2, 128, 128, 45,
    22, 91, 169, 36, 202, 240, 22, 128, 128, 0, 0, 3, 0, 128, 0, 0, 15, 4, 34, 0, 1, 0, 7, 68, 1,
    193, 114, 180, 34, 64,
];

fn start(hvcc: &[u8], legacy: bool) -> Vec<u8> {
    let prefix = if legacy {
        &[0x1c, 0, 0, 0, 0]
    } else {
        b"\x90hvc1"
    };
    tag(9, 0, &[prefix.as_slice(), hvcc].concat())
}

fn frame(dts: u32, header: &[u8], width: usize, units: &[&[u8]]) -> Vec<u8> {
    let mut data = header.to_vec();
    for &nal in units {
        data.extend_from_slice(&(nal.len() as u32).to_be_bytes()[4 - width..]);
        data.extend_from_slice(nal);
    }
    tag(9, dts, &data)
}

#[test]
fn both_framings_preserve_annex_b_signed_cts_and_config_at_every_split() {
    for width in [1, 2, 4] {
        let mut hvcc = HVCC.to_vec();
        hvcc[21] = 12 | (width as u8 - 1);
        let keys = [&[0x46, 1, 0x50][..], &[0x26, 1, 0xae], &[0x26, 1, 0x2e]];
        let delta = [&[2, 1, 0xd0][..]];
        let enhanced = [
            HEADER,
            &start(&hvcc, false),
            &tag(9, 9999, b"\xd4hvc1\x02\x00\x01x"),
            &frame(7, b"\x91hvc1\xff\xff\xf1", width, &keys),
            &frame(47, b"\xa3hvc1", width, &delta),
            &frame(87, b"\xa1hvc1\x00\x00\x28", width, &delta),
            &tag(9, 87, b"\x92hvc1"),
        ]
        .concat();
        let expected = read(&[
            HEADER,
            &start(&hvcc, true),
            &frame(7, &[0x1c, 1, 255, 255, 241], width, &keys),
            &frame(47, &[0x2c, 1, 0, 0, 0], width, &delta),
            &frame(87, &[0x2c, 1, 0, 0, 40], width, &delta),
            &tag(9, 87, &[0x1c, 2, 0, 0, 0]),
        ])
        .unwrap();
        for i in 0..=enhanced.len() {
            assert_eq!(read(&[&enhanced[..i], &enhanced[i..]]).unwrap(), expected);
        }
        assert_eq!(
            read(&enhanced.chunks(1).collect::<Vec<_>>()).unwrap(),
            expected
        );
        let Event::HevcConfig { id: 1, config } = &expected[1] else {
            panic!()
        };
        assert_eq!(config.nal_length_size as usize, width);
        assert_eq!((config.profile, config.level, config.bit_depth), (1, 93, 8));
        assert_eq!((config.width, config.height), (1280, 720));
        for (set, nal) in [
            (&config.vps, &HVCC[28..52]),
            (&config.sps, &HVCC[57..98]),
            (&config.pps, &HVCC[103..]),
        ] {
            assert_eq!(&set[..4], &[0, 0, 0, 1]);
            assert_eq!(&set[4..], nal);
        }
        let samples = samples(&expected);
        assert_eq!(
            samples[0].data,
            [
                0, 0, 0, 1, 70, 1, 80, 0, 0, 0, 1, 38, 1, 174, 0, 0, 0, 1, 38, 1, 46
            ]
        );
        assert_eq!(
            samples
                .iter()
                .map(|s| (s.dts_ms, s.pts_ms, s.keyframe))
                .collect::<Vec<_>>(),
            [(7, -8, true), (47, 47, false), (87, 127, false)]
        );
        assert_eq!(expected.last(), Some(&Event::VideoEnd));
    }
}

#[test]
fn mixed_codec_switches_duplicates_end_and_timeline_gate_at_random_access() {
    let mut updated = HVCC.to_vec();
    updated[21] = 13;
    let mut with_sei = HVCC.to_vec();
    with_sei[22] = 4;
    with_sei.extend_from_slice(&[39, 0, 1, 0, 5, 78, 1, 3, 0, 128]);
    let delta = |dts, width| frame(dts, b"\xa3hvc1", width, &[&[2, 1, 0xd0]]);
    let key = |dts, width, kind: u8| frame(dts, b"\x93hvc1", width, &[&[kind << 1, 1, 0xae]]);
    let events = read(&[
        HEADER,
        &tag(9, 0, VIDEO_CONFIG),
        &tag(9, 0, &video(4, true, 0)),
        &start(HVCC, false),
        &delta(5, 4),
        &key(10, 4, 21),
        &start(&with_sei, true),
        &delta(15, 4),
        &start(&updated, false),
        &delta(20, 2),
        &key(25, 2, 16),
        &delta(6000, 2),
        &key(6040, 2, 20),
        &tag(9, 6040, b"\x92hvc1"),
        &start(&updated, false),
        &delta(6050, 2),
        &key(6060, 2, 19),
        &tag(9, 6060, VIDEO_CONFIG),
        &tag(9, 6070, &video(4, false, 0)),
        &tag(9, 6080, &video(4, true, 0)),
    ])
    .unwrap();
    assert_eq!(
        samples(&events)
            .iter()
            .map(|s| (s.config_id, s.timeline, s.dts_ms))
            .collect::<Vec<_>>(),
        [
            (1, 0, 0),
            (2, 0, 10),
            (2, 0, 15),
            (3, 0, 25),
            (3, 1, 6040),
            (4, 1, 6060),
            (5, 1, 6080),
        ]
    );
    for kind in 16..=21 {
        let events = read(&[HEADER, &start(HVCC, false), &key(10, 4, kind)]).unwrap();
        assert!(samples(&events)[0].keyframe);
    }
}

#[test]
fn main10_crops_in_chroma_units_and_rejects_empty_windows_or_depth_mismatch() {
    // Main10、1280×720，左/右/上/下裁剪 1/2/3/4 个色度采样点。
    let mut h = HVCC.to_vec();
    for pos in [1, 34, 60] {
        h[pos] = 2;
        h[pos + 1] = 32;
    }
    // Main10 8 位在规范内可用，但会使只拿到位深的调用方误选 Main 解码器。
    assert_eq!(
        read(&[HEADER, &start(&h, false)]),
        Err(Error::UnsupportedConfig)
    );
    h[17..19].fill(250);
    assert_eq!(
        read(&[HEADER, &start(&h, false)]),
        Err(Error::InvalidConfig)
    );
    h[56] = 45;
    h.splice(
        75..98,
        [
            160, 2, 128, 128, 45, 26, 100, 43, 101, 186, 146, 76, 175, 1, 104, 8, 0, 0, 3, 0, 8, 0,
            0, 3, 0, 240, 64,
        ],
    );
    let events = read(&[HEADER, &start(&h, false)]).unwrap();
    let Event::HevcConfig { config, .. } = &events[1] else {
        panic!()
    };
    assert_eq!(
        (
            config.profile,
            config.bit_depth,
            config.width,
            config.height
        ),
        (2, 10, 1274, 706)
    );
    // 上、下两个偏移和恰好为 360，不能留下零高度。
    h[75..102].copy_from_slice(&[
        160, 2, 128, 128, 45, 26, 96, 22, 82, 182, 91, 169, 36, 202, 240, 22, 128, 128, 0, 0, 3, 0,
        128, 0, 0, 15, 4,
    ]);
    assert_eq!(
        read(&[HEADER, &start(&h, false)]),
        Err(Error::InvalidConfig)
    );
    h[75..102].copy_from_slice(&[
        160, 0, 64, 2, 0, 180, 105, 144, 173, 150, 234, 73, 50, 188, 5, 160, 32, 0, 0, 3, 0, 32, 0,
        0, 3, 3, 193,
    ]);
    assert_eq!(
        read(&[HEADER, &start(&h, false)]),
        Err(Error::UnsupportedConfig)
    );
}

#[test]
fn damaged_hvcc_rejected_before_publication() {
    for size in 0..HVCC.len() {
        assert!(read(&[HEADER, &start(&HVCC[..size], false)]).is_err());
    }
    for (offset, value) in [
        (0, 2),
        (1, 3),
        (12, 0),
        (13, 0),
        (15, 0),
        (16, 254),
        (17, 250),
        (18, 250),
        (21, 14),
        (21, 23),
        (22, 2),
        (23, 96),
        (25, 0),
        (25, 2),
        (26, 255),
        (28, 66),
        (29, 0),
        (30, 28),
        (31, 0),
        (32, 0),
        (33, 254),
        (38, 1),
        (51, 0),
        (52, 32),
        (57, 0xc2),
        (58, 9),
        (59, 17),
        (60, 2),
        (65, 8),
        (74, 60),
        (75, 0xb0),
        (97, 0),
        (98, 40),
        (103, 66),
        (104, 0),
        (105, 0xa1),
        (109, 0),
    ] {
        let mut h = HVCC.to_vec();
        h[offset] = value;
        assert!(
            read(&[HEADER, &start(&h, false)]).is_err(),
            "offset {offset}"
        );
    }
    let mut h = HVCC.to_vec();
    h.push(0);
    assert_eq!(read(&[HEADER, &start(&h, true)]), Err(Error::InvalidConfig));
    h.resize(MAX_CONFIG_BYTES + 1, 0);
    assert_eq!(read(&[HEADER, &start(&h, true)]), Err(Error::SizeLimit));
}

#[test]
fn mismatched_codec_end_malformed_metadata_and_extensions_do_not_reuse_config() {
    let config = start(HVCC, false);
    for (payload, expected) in [
        (&b"\x90hev1"[..], Error::UnsupportedCodec),
        (b"\x90av01", Error::UnsupportedCodec),
        (b"\x96hvc1", Error::UnsupportedConfig),
        (b"\x91hvc1\x00\x01", Error::InvalidTag),
        (b"\x92hvc1\x00", Error::InvalidTag),
        (b"\xd4hvc1", Error::InvalidTag),
        (b"\xa0hvc1", Error::InvalidTag),
        (&[0x1c, 0, 0, 0, 1], Error::InvalidTag),
        (&[0x1c, 2, 0, 0, 1], Error::InvalidTag),
        (&[0x17, 2, 0, 0, 0], Error::MissingConfig),
        (&video(4, true, 0), Error::MissingConfig),
    ] {
        assert_eq!(read(&[HEADER, &config, &tag(9, 0, payload)]), Err(expected));
    }
    let mut huge = b"\x84hvc1".to_vec();
    huge.resize(MAX_SCRIPT_BYTES + 6, 1);
    assert_eq!(
        read(&[HEADER, &config, &tag(9, 0, &huge)]),
        Err(Error::SizeLimit)
    );
    let key = frame(0, b"\x93hvc1", 4, &[&[38, 1, 0xae]]);
    for prior in [&tag(9, 0, VIDEO_CONFIG), &tag(9, 0, b"\x92hvc1")] {
        assert_eq!(
            read(&[HEADER, &config, prior, &key]),
            Err(Error::MissingConfig)
        );
    }
    assert_eq!(read(&[HEADER, &key]), Err(Error::MissingConfig));
}

#[test]
fn nal_lengths_layer_temporal_slice_and_key_must_match() {
    let config = start(HVCC, false);
    let check = |head: &[u8], nals: &[&[u8]]| read(&[HEADER, &config, &frame(1, head, 4, nals)]);
    let key = b"\x93hvc1";
    let idr = &[38, 1, 0xae];
    let good = check(key, &[&HVCC[28..52], &HVCC[57..98], &HVCC[103..], idr]).unwrap();
    assert!(samples(&good)[0].keyframe);
    for (nal, error) in [
        (&[][..], Error::InvalidSample),
        (&[38, 1], Error::InvalidSample),
        (&[0xa6, 1, 0xae], Error::InvalidSample),
        (&[38, 0, 0xae], Error::InvalidSample),
        (&[38, 2, 0xae], Error::InvalidSample),
        (&[38, 9, 0xae], Error::UnsupportedConfig),
        (&[39, 1, 0xae], Error::UnsupportedConfig),
        (&[44, 1, 0xae], Error::UnsupportedConfig),
        (&[38, 1, 0x2e], Error::InvalidSample),
        (&[38, 1, 0x90], Error::InvalidSample),
        (&[70, 1, 128], Error::InvalidSample),
        (&[2, 1, 0xd0], Error::InvalidKeyframe),
        (&[38, 1, 0xae, 0, 0, 1, 68, 1, 0x80], Error::InvalidSample),
    ] {
        assert_eq!(check(key, &[nal]), Err(error));
    }
    assert_eq!(check(b"\xa3hvc1", &[idr]), Err(Error::InvalidKeyframe));
    assert_eq!(check(key, &[idr, idr]), Err(Error::InvalidSample));
    assert_eq!(
        check(key, &[idr, &[40, 1, 0x2e]]),
        Err(Error::InvalidSample)
    );
    assert_eq!(
        check(key, &[&[68, 1, 128], idr]),
        Err(Error::UnsupportedConfig)
    );
    for length in [0, 1, 2, 4, u32::MAX] {
        let packet = [key.as_slice(), &length.to_be_bytes(), idr].concat();
        assert_eq!(
            read(&[HEADER, &config, &tag(9, 1, &packet)]),
            Err(Error::InvalidSample)
        );
    }
    assert_eq!(
        check(key, &vec![&[78, 1, 128][..]; 4097]),
        Err(Error::SizeLimit)
    );
}

#[test]
fn cancellation_mid_hevc_frame_is_terminal_and_releases_config() {
    let mut decoder = Demuxer::new();
    let bytes = [HEADER, &start(HVCC, false)].concat();
    let mut input = bytes.as_slice();
    assert!(matches!(
        decoder.next(&mut input),
        Ok(Some(Event::Header(_)))
    ));
    assert!(matches!(
        decoder.next(&mut input),
        Ok(Some(Event::HevcConfig { .. }))
    ));
    let mut nal = vec![38, 1, 0xae];
    nal.resize(2 * COPY_STEP, 128);
    let data = frame(10, b"\x93hvc1", 4, &[&nal]);
    assert_eq!(decoder.next(&mut &data[..COPY_STEP]), Ok(None));
    let stop = decoder.cancellation();
    std::thread::spawn(move || stop.cancel()).join().unwrap();
    let mut tail = &data[COPY_STEP..];
    assert_eq!(decoder.next(&mut tail), Err(Error::Cancelled));
    assert_eq!(tail.len(), data.len() - COPY_STEP);
    assert!(decoder.streams.video.is_none());
    assert_eq!(decoder.pending.capacity(), 0);
    assert_eq!(decoder.finish(), Err(Error::Cancelled));
}

#[test]
#[ignore = "先用 tools/android-media-matrix.py 生成受控 720p HEVC-FLV"]
fn android_hevc_pair() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/android-matrix/720p-hevc");
    let parse = |name: &str| {
        let data = std::fs::read(dir.join(name)).unwrap();
        read(&data.chunks(997).collect::<Vec<_>>()).unwrap()
    };
    let mut enhanced = parse("hevc.flv");
    // 不同 FFmpeg 版本可能发送可选的增强序列结束标记，其后仍可有音频。
    if let Some(i) = enhanced.iter().position(|e| *e == Event::VideoEnd) {
        assert!(
            samples(&enhanced[i + 1..])
                .iter()
                .all(|s| s.track == Track::Audio)
        );
        enhanced.remove(i);
    }
    let mut legacy = parse("hevc-legacy.flv");
    assert_eq!(legacy.pop(), Some(Event::VideoEnd));
    assert_eq!(enhanced.len(), 1 + 2 + 360 + 564);
    assert_eq!(enhanced.len(), legacy.len());
    assert!(enhanced.iter().any(|e| matches!(e,
        Event::HevcConfig { id: 1, config } if (config.profile, config.bit_depth, config.width, config.height) == (1, 8, 1280, 720)
    )));
    assert!(enhanced.iter().any(|e| matches!(e,
        Event::AacConfig { id: 1, config } if (config.sample_rate, config.channels) == (48_000, 2)
    )));
    for (actual, expected) in enhanced.iter().zip(&legacy) {
        assert_eq!(actual, expected);
    }
    let frames = samples(&enhanced);
    let mut video = 0;
    let mut audio = 0;
    let mut keys = vec![];
    for frame in frames {
        assert_eq!(frame.timeline, 0);
        assert_eq!(frame.config_id, 1);
        assert_eq!(frame.dts_ms, frame.pts_ms);
        match frame.track {
            Track::Video => {
                assert_eq!(frame.dts_ms, 21 + (video * 1000 + 15) / 30);
                assert!(frame.data.starts_with(&[0, 0, 0, 1]));
                if frame.keyframe {
                    keys.push(frame.dts_ms);
                }
                video += 1;
            }
            Track::Audio => {
                assert_eq!(frame.dts_ms, audio * 1024 / 48);
                assert!(!frame.keyframe);
                audio += 1;
            }
        }
    }
    assert_eq!((video, audio), (360, 564));
    assert_eq!(keys, [21, 2021, 4021, 6021, 8021, 10021]);
}
