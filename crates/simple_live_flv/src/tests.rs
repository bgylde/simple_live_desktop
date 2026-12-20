use super::*;

mod hevc;

const HEADER: &[u8] = b"FLV\x01\x05\x00\x00\x00\x09\x00\x00\x00\x00";
// 受控 testsrc2 生成的 640×360 High Profile 配置。测试样本仅保留验证封装所需字段。
const VIDEO_CONFIG: &[u8] = &[
    0x17, 0, 0, 0, 0, 1, 100, 0, 30, 255, 225, 0, 25, 0x67, 0x64, 0, 0x1e, 0xac, 0xb4, 5, 1, 0x7f,
    0xcb, 0x80, 0x88, 0, 0, 3, 0, 8, 0, 0, 3, 1, 0x90, 0x78, 0xb1, 0x75, 1, 0, 4, 0x68, 0xef, 0x3c,
    0xb0, 0xfd, 0xf8, 0xf8, 0,
];
const AUDIO_CONFIG: &[u8] = &[0xaf, 0, 0x11, 0x90, 0x56, 0xe5, 0];
const AAC: &[u8] = &[0xaf, 1, 1, 2, 3];

fn tag(kind: u8, dts: u32, data: &[u8]) -> Vec<u8> {
    let size = data.len() as u32;
    let mut bytes = vec![kind];
    bytes.extend_from_slice(&size.to_be_bytes()[1..]);
    bytes.extend_from_slice(&dts.to_be_bytes()[1..]);
    bytes.extend_from_slice(&[(dts >> 24) as u8, 0, 0, 0]);
    bytes.extend_from_slice(data);
    bytes.extend_from_slice(&(size + 11).to_be_bytes());
    bytes
}

fn video(width: usize, key: bool, cts: i32) -> Vec<u8> {
    let mut data = vec![if key { 0x17 } else { 0x27 }, 1];
    data.extend_from_slice(&cts.to_be_bytes()[1..]);
    for nal in [[0x09, 0xf0], [if key { 0x65 } else { 0x41 }, 0x80]] {
        data.extend_from_slice(&2u32.to_be_bytes()[4 - width..]);
        data.extend_from_slice(&nal);
    }
    data
}

fn fixture() -> Vec<u8> {
    [
        HEADER,
        &tag(18, 0, &[0; 17]),
        &tag(9, 0, VIDEO_CONFIG),
        &tag(8, 0, AUDIO_CONFIG),
        &tag(8, 0, AAC),
        &tag(9, 21, &video(4, true, 0)),
        &tag(9, 61, &video(4, false, -20)),
        &tag(9, 61, &[0x17, 2, 0, 0, 0]),
    ]
    .concat()
}

fn read(parts: &[&[u8]]) -> Result<Vec<Event>, Error> {
    let mut parser = Demuxer::new();
    let mut events = vec![];
    for part in parts {
        let mut input = *part;
        while let Some(event) = parser.next(&mut input)? {
            events.push(event);
        }
        assert!(input.is_empty());
    }
    parser.finish()?;
    Ok(events)
}

#[test]
fn every_two_part_split_and_byte_at_a_time_match() {
    let data = fixture();
    let expected = read(&[&data]).unwrap();
    assert_eq!(expected.len(), 7);
    for offset in 0..=data.len() {
        assert_eq!(
            read(&[&data[..offset], &[], &data[offset..]]).unwrap(),
            expected
        );
    }
    assert_eq!(read(&data.chunks(1).collect::<Vec<_>>()).unwrap(), expected);
}

#[test]
fn complete_tags_do_not_need_a_second_input_buffer() {
    let data = fixture();
    let mut parser = Demuxer::new();
    let mut input = data.as_slice();
    let mut events = Vec::new();
    while let Some(event) = parser.next(&mut input).unwrap() {
        events.push(event);
        assert_eq!(parser.pending.capacity(), 0);
    }
    assert!(input.is_empty());
    assert_eq!(events, read(&data.chunks(1).collect::<Vec<_>>()).unwrap());
}

#[test]
fn large_split_script_skips_body_and_still_validates_trailer() {
    let mut script = tag(18, 0, &vec![0; MAX_SCRIPT_BYTES]);
    let mut parser = Demuxer::new();
    let mut header = HEADER;
    parser.next(&mut header).unwrap();
    for mut part in script[..script.len() - 1].chunks(997) {
        assert_eq!(parser.next(&mut part), Ok(None));
        assert!(part.is_empty());
        assert!(parser.pending.capacity() <= 11);
    }
    *script.last_mut().unwrap() ^= 1;
    let mut last = &script[script.len() - 1..];
    assert_eq!(parser.next(&mut last), Err(Error::WrongPreviousSize));
}

#[test]
fn video_commands_do_not_interrupt_decoding_or_advance_the_clock() {
    let config = tag(9, 0, VIDEO_CONFIG);
    let key = tag(9, 40, &video(4, true, 0));
    let delta = tag(9, 80, &video(4, false, 0));
    let expected = read(&[HEADER, &config, &key, &delta]).unwrap();
    let command = tag(9, 20_000, &[0x57, 0]);
    let end = tag(9, 30_000, &[0x57, 1]);
    assert_eq!(
        read(&[HEADER, &command, &config, &key, &end, &delta]).unwrap(),
        expected
    );
    for payload in [&[0x57][..], &[0x57, 2], &[0x57, 1, 0]] {
        assert_eq!(read(&[HEADER, &tag(9, 0, payload)]), Err(Error::InvalidTag));
    }
    let mut damaged = command;
    *damaged.last_mut().unwrap() ^= 1;
    assert_eq!(read(&[HEADER, &damaged]), Err(Error::WrongPreviousSize));
}

#[test]
fn enhanced_avc_reuses_avcc_and_preserves_signed_cts() {
    let legacy_config = tag(9, 0, VIDEO_CONFIG);
    let key = video(4, true, -15);
    let delta = video(4, false, 0);
    let expected = read(&[
        HEADER,
        &legacy_config,
        &tag(9, 20, &key),
        &tag(9, 60, &delta),
        &tag(9, 60, &[0x17, 2, 0, 0, 0]),
    ])
    .unwrap();
    let config = tag(9, 0, &[b"\x90avc1".as_slice(), &VIDEO_CONFIG[5..]].concat());
    let key = tag(9, 20, &[b"\x91avc1".as_slice(), &key[2..]].concat());
    let delta = tag(9, 60, &[b"\xa3avc1".as_slice(), &delta[5..]].concat());
    let enhanced = [
        HEADER,
        &config,
        &key,
        &legacy_config,
        &tag(9, 30_000, b"\xd4avc1\x02\x00\x01x"),
        &delta,
        &tag(9, 60, b"\x92avc1"),
    ]
    .concat();
    for offset in 0..=enhanced.len() {
        assert_eq!(
            read(&[&enhanced[..offset], &enhanced[offset..]]).unwrap(),
            expected
        );
    }
    assert_eq!(read(&[HEADER, &key]), Err(Error::MissingConfig));
    assert_eq!(
        read(&[HEADER, &config, &tag(9, 0, b"\x91avc1\0\0")]),
        Err(Error::InvalidTag)
    );
    assert_eq!(
        read(&[HEADER, &config, &tag(9, 0, b"\x92hvc1")]),
        Err(Error::MissingConfig)
    );
    assert_eq!(
        read(&[HEADER, &config, &tag(9, 0, b"\x96avc1")]),
        Err(Error::UnsupportedConfig)
    );
}

fn samples(events: &[Event]) -> Vec<&Sample> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Sample(sample) => Some(sample),
            _ => None,
        })
        .collect()
}

#[test]
fn all_supported_nal_sizes_produce_annex_b_and_decoder_config() {
    for width in [1, 2, 4] {
        let mut config = VIDEO_CONFIG.to_vec();
        config[9] = 0xfc | (width as u8 - 1);
        let events = read(&[
            HEADER,
            &tag(9, 0, &config),
            &tag(9, 7, &video(width, true, -15)),
        ])
        .unwrap();
        let Event::AvcConfig { config, .. } = &events[1] else {
            panic!()
        };
        assert_eq!(config.nal_length_size as usize, width);
        assert_eq!((config.width, config.height), (640, 360));
        assert_eq!(&config.sps[..5], &[0, 0, 0, 1, 0x67]);
        assert_eq!(&config.pps[..5], &[0, 0, 0, 1, 0x68]);
        let sample = samples(&events)[0];
        assert_eq!(sample.data, [0, 0, 0, 1, 9, 0xf0, 0, 0, 0, 1, 0x65, 0x80]);
        assert_eq!((sample.dts_ms, sample.pts_ms), (7, -8));
        assert!(sample.keyframe);
    }
}

#[test]
fn config_replacement_requires_idr_but_duplicate_does_not() {
    let mut updated = VIDEO_CONFIG.to_vec();
    updated[9] = 0xfd;
    let events = read(&[
        HEADER,
        &tag(9, 0, VIDEO_CONFIG),
        &tag(9, 0, &video(4, false, 0)),
        &tag(9, 40, &video(4, true, 0)),
        &tag(9, 80, VIDEO_CONFIG),
        &tag(9, 80, &video(4, false, 0)),
        &tag(9, 120, &updated),
        &tag(9, 120, &video(2, false, 0)),
        &tag(9, 160, &video(2, true, 0)),
    ])
    .unwrap();
    assert_eq!(events.len(), 6);
    let actual = samples(&events)
        .iter()
        .map(|s| (s.config_id, s.dts_ms))
        .collect::<Vec<_>>();
    assert_eq!(actual, [(1, 40), (1, 80), (2, 160)]);
}

#[test]
fn video_header_may_omit_aac_but_cannot_replace_config_or_trailer() {
    let mut data = fixture();
    data[4] = 1;
    let events = read(&data.chunks(1).collect::<Vec<_>>()).unwrap();
    assert_eq!(
        events[0],
        Event::Header(Tracks {
            video: true,
            audio: false
        })
    );
    assert_eq!(events[1..], read(&[&fixture()]).unwrap()[1..]);
    let header = &data[..HEADER.len()];
    assert_eq!(read(&[header, &tag(8, 0, AAC)]), Err(Error::MissingConfig));
    let mut bad = tag(8, 0, AUDIO_CONFIG);
    *bad.last_mut().unwrap() ^= 1;
    assert_eq!(read(&[header, &bad]), Err(Error::WrongPreviousSize));
}

#[test]
fn raw_aac_and_audio_only_header_use_asc_instead_of_flv_hint() {
    let mut header = HEADER.to_vec();
    header[4] = 4;
    let mono_44100 = [0xaf, 0, 0x12, 0x08];
    let events = read(&[
        &header,
        &tag(8, 0, AUDIO_CONFIG),
        &tag(8, 0, AAC),
        &tag(8, 7, AUDIO_CONFIG),
        &tag(8, 21, &mono_44100),
        &tag(8, 21, AAC),
    ])
    .unwrap();
    assert_eq!(events.len(), 5);
    let Event::AacConfig { id, config } = &events[3] else {
        panic!()
    };
    assert_eq!((*id, config.channels, config.sample_rate), (2, 1, 44_100));
    assert_eq!(config.asc, mono_44100[2..]);
    let audio = samples(&events);
    assert_eq!(audio[0].data, AAC[2..]);
    assert_eq!(audio[1].config_id, 2);
    assert_eq!(
        read(&[&header, &tag(9, 0, VIDEO_CONFIG)]),
        Err(Error::InvalidTag)
    );
}

#[test]
fn dts_stays_in_decode_order_while_signed_composition_times_reorder_pts() {
    let events = read(&[
        HEADER,
        &tag(9, 0, VIDEO_CONFIG),
        &tag(9, 0, &video(4, true, 0)),
        &tag(9, 40, &video(4, false, 40)),
        &tag(9, 80, &video(4, false, -40)),
        &tag(9, 120, &video(4, false, -8_388_608)),
        &tag(9, 160, &video(4, false, 8_388_607)),
    ])
    .unwrap();
    let pts = samples(&events)
        .iter()
        .map(|s| (s.timeline, s.pts_ms))
        .collect::<Vec<_>>();
    assert_eq!(
        pts,
        [(0, 0), (0, 80), (0, 40), (0, -8_388_488), (0, 8_388_767)]
    );
}

#[test]
fn both_tracks_extend_the_same_32_bit_timestamp_wrap() {
    let events = read(&[
        HEADER,
        &tag(8, 0, AUDIO_CONFIG),
        &tag(9, 0, VIDEO_CONFIG),
        &tag(8, u32::MAX - 20, AAC),
        &tag(9, u32::MAX - 10, &video(4, true, 0)),
        &tag(8, 0, AAC),
        &tag(9, 29, &video(4, false, 0)),
    ])
    .unwrap();
    let base = 1i64 << 32;
    let times = samples(&events)
        .iter()
        .map(|s| (s.timeline, s.dts_ms))
        .collect::<Vec<_>>();
    assert_eq!(
        times,
        [(0, base - 21), (0, base - 11), (0, base), (0, base + 29)]
    );
}

#[test]
fn backward_dts_or_large_gaps_reset_timeline_and_wait_for_idr() {
    let events = read(&[
        HEADER,
        &tag(8, 0, AUDIO_CONFIG),
        &tag(9, 0, VIDEO_CONFIG),
        &tag(9, 1_000, &video(4, true, 0)),
        &tag(9, 10, &video(4, false, 0)),
        &tag(8, 10, AAC),
        &tag(9, 50, &video(4, true, 0)),
        &tag(8, 10_000, AAC),
        &tag(9, 10_001, &video(4, false, 0)),
        &tag(9, 10_041, &video(4, true, 0)),
    ])
    .unwrap();
    let times = samples(&events)
        .iter()
        .map(|s| (s.timeline, s.dts_ms))
        .collect::<Vec<_>>();
    assert_eq!(
        times,
        [(0, 1_000), (1, 10), (1, 50), (2, 10_000), (2, 10_041)]
    );
}

#[test]
fn validates_extended_header_and_previous_size_before_delivery() {
    let mut header = HEADER.to_vec();
    header[8] = 12;
    header.splice(9..9, [1, 2, 3]);
    assert_eq!(read(&[&header]).unwrap().len(), 1);
    for (index, value) in [(0, 0), (3, 2), (4, 0), (4, 7), (8, 8), (5, 1)] {
        let mut malformed = HEADER.to_vec();
        malformed[index] = value;
        assert_eq!(read(&[&malformed]), Err(Error::InvalidHeader));
    }
    header[15] = 1;
    assert_eq!(read(&[&header]), Err(Error::WrongPreviousSize));
    let mut data = tag(9, 0, VIDEO_CONFIG);
    *data.last_mut().unwrap() ^= 1;
    let mut parser = Demuxer::new();
    let mut header = HEADER;
    parser.next(&mut header).unwrap();
    assert_eq!(
        parser.next(&mut data.as_slice()),
        Err(Error::WrongPreviousSize)
    );
    assert!(parser.streams.video.is_none());
    assert_eq!(parser.failure(), Some(Error::WrongPreviousSize));
    assert_eq!(parser.next(&mut header), Err(Error::WrongPreviousSize));
    assert_eq!(parser.failure(), Some(Error::WrongPreviousSize));
}

#[test]
fn failure_only_reports_a_recorded_terminal_error() {
    let mut parser = Demuxer::new();
    assert_eq!(parser.failure(), None);
    for mut byte in HEADER.chunks(1) {
        parser.next(&mut byte).unwrap();
        assert_eq!(parser.failure(), None);
    }
    let config = tag(8, 0, AUDIO_CONFIG);
    assert_eq!(parser.next(&mut &config[..config.len() - 1]), Ok(None));
    assert_eq!(parser.failure(), None);
    assert_eq!(parser.finish(), Err(Error::Truncated));
    assert_eq!(parser.failure(), Some(Error::Truncated));
    assert!(parser.pending.is_empty());
    assert_eq!(parser.finish(), Err(Error::Truncated));
    assert_eq!(parser.failure(), Some(Error::Truncated));
}

#[test]
fn timestamp_failure_survives_releasing_the_stream_clock() {
    let mut parser = Demuxer::new();
    let mut header = HEADER;
    parser.next(&mut header).unwrap();
    parser
        .next(&mut tag(8, 0, AUDIO_CONFIG).as_slice())
        .unwrap();
    // 模拟时钟已走到有符号上限，32 位原始时间戳回绕到 0 时需再加一毫秒。
    parser.streams.clock.anchor = Some(i64::MAX);
    assert_eq!(
        parser.next(&mut tag(8, 0, AAC).as_slice()),
        Err(Error::TimestampOverflow)
    );
    assert!(parser.streams.clock.anchor.is_none());
    assert_eq!(parser.failure(), Some(Error::TimestampOverflow));
}

#[test]
fn rejects_truncation_at_every_incomplete_tag_boundary() {
    for n in 0..HEADER.len() {
        assert_eq!(read(&[&HEADER[..n]]), Err(Error::Truncated));
    }
    for item in [
        tag(8, 0, AUDIO_CONFIG),
        tag(9, 0, VIDEO_CONFIG),
        tag(18, 0, &[9; 27]),
    ] {
        for n in 1..item.len() {
            assert_eq!(read(&[HEADER, &item[..n]]), Err(Error::Truncated));
        }
    }
    let mut parser = Demuxer::new();
    let mut data = HEADER;
    assert!(matches!(parser.next(&mut data), Ok(Some(Event::Header(_)))));
    parser.finish().unwrap();
    parser.finish().unwrap();
    assert_eq!(parser.next(&mut data), Err(Error::Finished));
    assert_eq!(parser.failure(), None);
}

#[test]
fn rejects_excessive_lengths_flags_and_missing_configuration() {
    for (kind, limit) in [
        (8, MAX_AUDIO_BYTES),
        (9, MAX_VIDEO_BYTES),
        (18, MAX_SCRIPT_BYTES),
    ] {
        let mut head = [0; 11];
        head[0] = kind;
        head[1..4].copy_from_slice(&((limit + 1) as u32).to_be_bytes()[1..]);
        assert_eq!(read(&[HEADER, &head]), Err(Error::SizeLimit));
    }
    for kind in [0, 0x29, 0x89, 0xff] {
        assert_eq!(read(&[HEADER, &tag(kind, 0, AAC)]), Err(Error::InvalidTag));
    }
    let mut bad = tag(8, 0, AAC);
    bad[10] = 1;
    assert_eq!(read(&[HEADER, &bad]), Err(Error::InvalidTag));
    assert_eq!(read(&[HEADER, &tag(8, 0, AAC)]), Err(Error::MissingConfig));
    assert_eq!(
        read(&[HEADER, &tag(9, 0, &video(4, true, 0))]),
        Err(Error::MissingConfig)
    );
    assert_eq!(
        read(&[HEADER, &tag(8, 0, &[0x2f, 1, 1])]),
        Err(Error::UnsupportedCodec)
    );
    assert_eq!(
        read(&[HEADER, &tag(9, 0, &[0x1d, 1, 0, 0, 0])]),
        Err(Error::UnsupportedCodec)
    );
}

#[test]
fn avcc_monochrome_placeholder_requires_high_profile_and_8_bit_420_sps() {
    let key = tag(9, 40, &video(4, true, 0));
    let parse = |config: &[u8]| read(&[HEADER, &tag(9, 0, config), &key]);
    let expected = parse(VIDEO_CONFIG).unwrap();
    let (params, _) = VIDEO_CONFIG.split_at(VIDEO_CONFIG.len() - 4);
    let mut config = [params, &[0xfc, 0xf8, 0xf8, 0]].concat();
    assert_eq!(parse(&config).unwrap(), expected);

    for ext in [
        &[0xfc, 0xf8, 0xf8][..],   // 截断
        &[0xfc, 0xf8, 0xf8, 0, 0], // 尾随数据
        &[0xfc, 0xf8, 0xf8, 1],    // 有附加参数集
        &[0xfc, 0xfa, 0xfa, 0],    // 10 位
        &[0xfe, 0xf8, 0xf8, 0],    // 4:2:2
        &[0, 0xf8, 0xf8, 0],       // 保留位错误
    ] {
        assert_eq!(
            parse(&[params, ext].concat()),
            Err(Error::UnsupportedConfig)
        );
    }
    config[17] |= 0x40; // SPS 自身也声明单色
    assert_eq!(parse(&config), Err(Error::UnsupportedConfig));
    config[17] = VIDEO_CONFIG[17] & !0x08; // SPS 亮度位深不再是 8 位
    assert_eq!(parse(&config), Err(Error::UnsupportedConfig));
    config[17] = VIDEO_CONFIG[17];
    config[6] = 77; // Main Profile 不允许该扩展
    config[14] = 77;
    assert_eq!(parse(&config), Err(Error::UnsupportedConfig));
}

#[test]
fn rejects_invalid_avcc_and_asc() {
    for (index, value) in [
        (5, 2),
        (9, 0xfe),
        (10, 0xe0),
        (11, 255),
        (13, 0x68),
        (15, 7),
        (38, 8),
        (41, 0x67),
        (48, 1),
    ] {
        let mut invalid = VIDEO_CONFIG.to_vec();
        invalid[index] = value;
        assert!(read(&[HEADER, &tag(9, 0, &invalid)]).is_err());
    }
    for asc in [
        &[0xaf, 0, 0x12][..],
        &[0xaf, 0, 0x17, 0x80],
        &[0xaf, 0, 0x12, 0x38],
        &[0xaf, 0, 0x0a, 0x10],
    ] {
        assert!(read(&[HEADER, &tag(8, 0, asc)]).is_err());
    }
    let mut huge = vec![0; MAX_CONFIG_BYTES + 3];
    huge[0] = 0xaf;
    assert_eq!(read(&[HEADER, &tag(8, 0, &huge)]), Err(Error::SizeLimit));
}

#[test]
fn validates_nal_boundaries_count_and_idr_flags() {
    let config = tag(9, 0, VIDEO_CONFIG);
    let mut nal = video(4, true, 0);
    for n in 5..nal.len() {
        assert_eq!(
            read(&[HEADER, &config, &tag(9, 0, &nal[..n])]),
            Err(Error::InvalidSample)
        );
    }
    nal[0] = 0x27;
    assert_eq!(
        read(&[HEADER, &config, &tag(9, 0, &nal)]),
        Err(Error::InvalidKeyframe)
    );
    nal[5..9].fill(255);
    assert_eq!(
        read(&[HEADER, &config, &tag(9, 0, &nal)]),
        Err(Error::InvalidSample)
    );
    let mut excessive = vec![0x17, 1, 0, 0, 0];
    for _ in 0..4097 {
        excessive.extend_from_slice(&[0, 0, 0, 2, 0x65, 0x80]);
    }
    assert_eq!(
        read(&[HEADER, &config, &tag(9, 0, &excessive)]),
        Err(Error::SizeLimit)
    );
}

#[test]
fn cancellation_from_another_thread_is_terminal_and_drops_partial_input() {
    let mut parser = Demuxer::new();
    let mut bytes = HEADER;
    parser.next(&mut bytes).unwrap();
    let partial = tag(9, 0, &vec![0; MAX_VIDEO_BYTES]);
    assert_eq!(parser.next(&mut &partial[..200_000]), Ok(None));
    assert!(parser.pending.len() < MAX_VIDEO_BYTES);
    let stop = parser.cancellation();
    std::thread::spawn(move || stop.cancel()).join().unwrap();
    assert_eq!(parser.failure(), None);
    let mut tail = &partial[200_000..];
    assert_eq!(parser.next(&mut tail), Err(Error::Cancelled));
    assert_eq!(tail.len(), partial.len() - 200_000);
    assert_eq!(parser.pending.capacity(), 0);
    assert_eq!(parser.finish(), Err(Error::Cancelled));
    assert_eq!(parser.failure(), Some(Error::Cancelled));
}

#[test]
#[ignore = "先用 tools/android-fixtures.py 生成受控 FLV"]
fn android_fixture() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/android/demo/demo.flv");
    let data = std::fs::read(path).unwrap();
    let mut parser = Demuxer::new();
    let mut video = 0;
    let mut audio = 0;
    let mut keys = Vec::new();
    let mut configs = 0;
    let mut end = 0;
    let mut last_audio = 0;
    for mut input in data.chunks(997) {
        while let Some(event) = parser.next(&mut input).unwrap() {
            match event {
                Event::Header(tracks) => assert!(tracks.audio && tracks.video),
                Event::HevcConfig { .. } => panic!("unexpected HEVC in AVC demo"),
                Event::AvcConfig { config, .. } => {
                    configs += 1;
                    assert_eq!((config.width, config.height), (640, 360));
                    assert_eq!(
                        (config.profile, config.level, config.nal_length_size),
                        (100, 30, 4)
                    );
                }
                Event::AacConfig { config, .. } => {
                    configs += 1;
                    assert_eq!((config.sample_rate, config.channels), (48_000, 2));
                }
                Event::Sample(s) => {
                    assert_eq!(s.timeline, 0);
                    assert_eq!(s.config_id, 1);
                    assert_eq!(s.pts_ms, s.dts_ms);
                    match s.track {
                        Track::Video => {
                            assert_eq!(s.dts_ms, 21 + video * 40);
                            assert!(s.data.starts_with(&[0, 0, 0, 1]));
                            video += 1;
                            if s.keyframe {
                                keys.push(s.dts_ms);
                            }
                        }
                        Track::Audio => {
                            assert!(!s.keyframe && !s.data.is_empty());
                            assert!(s.dts_ms >= last_audio);
                            last_audio = s.dts_ms;
                            audio += 1;
                        }
                    }
                }
                Event::VideoEnd => end += 1,
            }
        }
    }
    parser.finish().unwrap();
    assert_eq!(
        (video, audio, last_audio, configs, end),
        (600, 1126, 24_000, 2, 1)
    );
    assert_eq!(keys, (0..12).map(|i| 21 + i * 2_000).collect::<Vec<_>>());
}
