use super::*;

const HEAD: &str = "#EXTM3U\n#EXT-X-TARGETDURATION:6\n";
const TS: &str = "#EXTINF:5.5,\nx.ts\n";

fn snapshot(input: &str) -> Media {
    let Playlist::Media(m) = parse(input.as_bytes()).unwrap() else {
        panic!("expected media");
    };
    m
}

#[test]
fn master_filters_external_audio_and_sorts_muxed_codecs_before_unknown() {
    let input = r#"#EXTM3U
#EXT-X-VERSION:6
#EXT-X-STREAM-INF:BANDWIDTH=800,CODECS="avc1.64001f,mp4a.40.2",AUDIO="other"
separate.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=100
probe.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=600,CODECS="HVC1.1.6.L93.B0,mp4a.40.5"
hevc.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=200,CODECS="avc1.4d401f,mp4a.40.2"
low.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=300,CODECS="avc1.4d401f,mp4a.40.2",AUDIO="inside"
high.m3u8
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="inside",NAME="内置"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="other",NAME="外置",URI="audio.m3u8"
#EXT-X-I-FRAME-STREAM-INF:BANDWIDTH=999,URI="preview.m3u8"
"#;
    let Playlist::Master(v) = parse(input.as_bytes()).unwrap() else {
        panic!("expected master");
    };
    assert_eq!(v.len(), 4);
    assert_eq!(v[0].uri, "high.m3u8");
    assert_eq!(v[1].bandwidth, 200);
    assert_eq!(v[2].uri, "hevc.m3u8");
    assert_eq!(v[3].uri, "probe.m3u8");
}

#[test]
fn master_never_selects_unsupported_only_or_incomplete_variants() {
    for extra in [
        r#"CODECS="av01.0.08M.08,mp4a.40.2""#,
        r#"CODECS="mp4a.40.2""#,
        r#"CODECS="avc1.42e01e,ac-3""#,
        r#"CODECS="avc1,mp4a.40.34""#,
        r#"AUDIO="missing""#,
        r#"VIDEO="other""#,
    ] {
        let s = format!("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1,{extra}\none.m3u8");
        assert_eq!(parse(s.as_bytes()).err(), Some(UNSUPPORTED));
    }
    for invalid in [
        "BANDWIDTH=1,BANDWIDTH=2\nx",
        "BANDWIDTH=1,CODECS=\"avc1\nx",
        "BANDWIDTH=1,URI=\"x\"suffix\nx",
        "BANDWIDTH=1",
        "BANDWIDTH=0\nx",
        "BANDWIDTH=1\n#EXT-X-KEY:METHOD=AES-128\nx",
    ] {
        assert!(parse(format!("#EXTM3U\n#EXT-X-STREAM-INF:{invalid}").as_bytes()).is_err());
    }
}

#[test]
fn ts_live_and_vod_snapshots_keep_sequence_time_and_single_use_discontinuity() {
    let live = snapshot(&format!("{HEAD}{TS}").replace('\n', "\r\n"));
    assert_eq!(
        (live.sequence, live.target_ms, live.ended),
        (0, 6000, false)
    );
    assert_eq!(live.segments[0].duration_ms, 5500);
    assert!(live.segments[0].init.is_none());
    let ended = snapshot(&format!(
        "{HEAD}#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-MEDIA-SEQUENCE:42\n\
        #EXT-X-DISCONTINUITY-SEQUENCE:3\n#EXT-X-KEY:METHOD=NONE\n{TS}\
        #EXT-X-DISCONTINUITY\n#EXTINF:1.234567,title,still title\ny.ts\n{TS}#EXT-X-ENDLIST"
    ));
    assert_eq!(ended.sequence, 42);
    assert!(ended.ended);
    assert_eq!(ended.segments[1].duration_ms, 1235);
    assert_eq!(ended.segments[0].timeline, 3);
    assert_eq!(ended.segments[1].timeline, 4);
    assert_eq!(ended.segments[2].timeline, 4);
}

#[test]
fn mapped_fmp4_persists_init_and_tracks_implicit_offsets() {
    let media = snapshot(
        r#"#EXTM3U
#EXT-X-VERSION:7
#EXT-X-TARGETDURATION:3
#EXT-X-MAP:URI="file.mp4?part=1,2",BYTERANGE="100@0"
#EXTINF:3,
#EXT-X-BYTERANGE:300@100
file.mp4
#EXT-X-BYTERANGE:400
#EXTINF:3,
file.mp4
#EXT-X-DISCONTINUITY
#EXT-X-MAP:URI="next.mp4"
#EXTINF:1,
last.m4s
#EXT-X-ENDLIST
"#,
    );
    let v = media.segments;
    let init = v[0].init.as_ref().unwrap();
    assert_eq!(init.uri, "file.mp4?part=1,2");
    assert!(
        init.range
            == Some(ByteRange {
                offset: 0,
                len: 100
            })
    );
    assert!(v[0].init == v[1].init && v[1].init != v[2].init);
    assert!(
        v[1].range
            == Some(ByteRange {
                offset: 400,
                len: 400
            })
    );
    assert!(v[2].range.is_none() && v[2].timeline == 1);
}

#[test]
fn invalid_or_ambiguous_ranges_never_return_partial_results() {
    for prefix in [
        "#EXT-X-BYTERANGE:99",
        "#EXT-X-BYTERANGE:1@0\n#EXTINF:1,\nother\n#EXT-X-BYTERANGE:1",
        "#EXT-X-BYTERANGE:1@0\n#EXTINF:1,\nx.ts\n#EXT-X-BYTERANGE:1@18446744073709551615",
        "#EXT-X-BYTERANGE:16777217@0",
        "#EXT-X-BYTERANGE:0@1",
        "#EXT-X-BYTERANGE:1@1\n#EXT-X-BYTERANGE:2@2",
        r#"#EXT-X-MAP:URI="x",URI="y""#,
        r#"#EXT-X-MAP:URI="x",BYTERANGE="2097153@0""#,
    ] {
        assert_eq!(
            parse(format!("{HEAD}{prefix}\n{TS}").as_bytes()).err(),
            Some(INVALID)
        );
    }
}

#[test]
fn encryption_unknown_features_and_late_denials_reject_entire_snapshot() {
    for feature in [
        r#"#EXT-X-KEY:METHOD=AES-128,URI="sensitive""#,
        "#EXT-X-KEY:METHOD=SAMPLE-AES",
        "#EXT-X-KEY:METHOD=NONE,URI=\"sensitive\"",
        "#EXT-X-SESSION-KEY:METHOD=AES-128",
        "#EXT-X-PART:DURATION=0.2,URI=\"sensitive\"",
        "#EXT-X-SKIP:SKIPPED-SEGMENTS=42",
        "#EXT-X-I-FRAMES-ONLY",
        "#EXT-X-DEFINE:NAME=\"x\",VALUE=\"sensitive\"",
        "#EXT-X-GAP",
        "#EXT-X-UNKNOWN:sensitive",
    ] {
        let err = parse(format!("{HEAD}{TS}{feature}\n{TS}").as_bytes())
            .err()
            .unwrap();
        assert_eq!(err, UNSUPPORTED);
        assert!(!format!("{err:?}").contains("sensitive"));
    }
}

#[test]
fn input_and_output_limits_reject_oversize_or_unfinished_documents() {
    for invalid in [
        "not a playlist",
        "#EXTM3U\n#EXTINF:1,\nx",
        "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:2,\n",
        "#EXTM3U\n#EXT-X-TARGETDURATION:4\nx",
        "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:2,\nx\0y",
    ] {
        assert!(parse(invalid.as_bytes()).is_err());
    }
    for seconds in [
        "-1",
        "NaN",
        "inf",
        "1e9",
        "0",
        "6.500",
        "0.00001",
        "18446744073709551615",
    ] {
        assert!(parse(format!("{HEAD}#EXTINF:{seconds},\nx").as_bytes()).is_err());
    }
    let lots = TS.repeat(MAX_SEGMENTS);
    assert_eq!(
        snapshot(&format!("{HEAD}{lots}")).segments.len(),
        MAX_SEGMENTS
    );
    for too_large in [
        format!("{HEAD}{lots}{TS}"),
        format!("{HEAD}#EXT-X-MEDIA-SEQUENCE:18446744073709551615\n{TS}"),
        format!("{HEAD}#EXTINF:1,\n{}", "x".repeat(MAX_URI + 1)),
        format!("{HEAD}#EXT-X-MAP:URI=\"{}\"\n{lots}", "x".repeat(MAX_URI)),
        format!("{HEAD}#{}\n{TS}", "x".repeat(MAX_LINE)),
        format!(
            "#EXTM3U\n{}",
            "#EXT-X-STREAM-INF:BANDWIDTH=1\nx\n".repeat(MAX_VARIANTS + 1)
        ),
    ] {
        assert_eq!(parse(too_large.as_bytes()).err(), Some(INVALID));
    }
    assert_eq!(parse(&vec![0; MAX_BYTES + 1]).err(), Some(INVALID));
    assert_eq!(parse(b"#EXTM3U\n\xff").err(), Some(INVALID));
}
