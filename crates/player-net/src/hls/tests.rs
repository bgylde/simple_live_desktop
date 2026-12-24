use super::*;

#[test]
fn range_responses_require_exact_positions_and_a_possible_total() {
    let r = ByteRange { offset: 17, len: 9 };
    for s in ["bytes 17-25/26", "bytes 17-25/*"] {
        check_range(s, r).unwrap()
    }
    for s in [
        "bytes 17-26/50",
        "bytes 17-25/25",
        "bytes 18-26/40",
        "bytes 17-25",
        "bits 17-25/60",
    ] {
        assert!(check_range(s, r).is_err());
    }
    assert!(
        bounds(ByteRange {
            offset: u64::MAX,
            len: 2
        })
        .is_err()
    );
}

#[test]
fn redirected_playlist_keeps_children_on_its_final_origin() {
    let source = LiveStream::parse("https://site.invalid/index.m3u8?original=1")
        .unwrap()
        .with_site_redirects(&[])
        .unwrap();
    let base = source
        .redirect(
            &source.url,
            "https://new.cdn.invalid/live/main.m3u8?token=2",
        )
        .unwrap();
    for file in ["variant.m3u8", "init.mp4", "part.m4s", "chunk.ts"] {
        let child = Object::resolve(&source, &base, file, None).unwrap();
        assert_eq!(child.url.origin(), base.origin());
        assert!(child.url.query().is_none());
        assert!(
            source
                .redirect(&child.url, "https://another.invalid/file")
                .is_ok()
        );
    }
    assert!(Object::resolve(&source, &base, "https://other.invalid/a.ts", None).is_err());
    assert!(source.redirect(&base, "https://[::1]/part.ts").is_err());
}

#[test]
fn strict_origin_for_all_children_and_independent_queries() {
    let src = LiveStream::parse("https://video.invalid/p/m.m3u8?secret=hidden").unwrap();
    let child = Object::resolve(&src, &src.url, "../s/part.ts?x=a", None).unwrap();
    assert_eq!(child.url.path(), "/s/part.ts");
    assert_eq!(child.url.query(), Some("x=a"));
    for url in [
        "file:///z",
        "//elsewhere.invalid/a.ts",
        "http://video.invalid/s.ts",
        "https://video.invalid:444/s.ts",
        "https://name@video.invalid/p.ts",
    ] {
        assert!(Object::resolve(&src, &src.url, url, None).is_err());
    }
}

fn snapshot(contents: &str) -> Media {
    let text = format!("#EXTM3U\n#EXT-X-TARGETDURATION:2\n{contents}");
    let Playlist::Media(media) = playlist::parse(text.as_bytes()).unwrap() else {
        panic!("media")
    };
    media
}

#[test]
fn discontinuity_can_leave_the_window_before_refresh() {
    let old = snapshot(
        "#EXT-X-MEDIA-SEQUENCE:10\n#EXT-X-DISCONTINUITY-SEQUENCE:2\n#EXTINF:1,\na.ts\n#EXTINF:1,\nb.ts",
    );
    for (sequence, valid) in [(2, true), (3, false)] {
        let next = snapshot(&format!(
            "#EXT-X-MEDIA-SEQUENCE:12\n#EXT-X-DISCONTINUITY-SEQUENCE:{sequence}\n#EXTINF:1,\nc.ts"
        ));
        let timeline = Some(old.segments[1].timeline);
        assert_eq!(
            check_timeline(timeline, next.segments[0].timeline).is_ok(),
            valid
        );
    }
    assert!(playlist::parse(b"#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-DISCONTINUITY-SEQUENCE:18446744073709551615\n#EXT-X-DISCONTINUITY\n#EXTINF:1,\nc.ts").is_err());
}

#[test]
fn live_open_skips_old_initialization_without_replaying_closed_timelines() {
    let segments = "#EXT-X-VERSION:7\n#EXT-X-MAP:URI=\"a.mp4\"\n#EXTINF:1,\na.m4s\n#EXT-X-MAP:URI=\"b.mp4\"\n#EXTINF:1,\nb.m4s";
    assert_eq!(initial_index(&snapshot(segments)).unwrap(), 1);
    assert!(initial_index(&snapshot(&format!("{segments}\n#EXT-X-ENDLIST"))).is_err());
    let plain = "#EXTINF:1,\na.ts\n".repeat(5);
    assert_eq!(initial_index(&snapshot(&plain)).unwrap(), 2);
    assert_eq!(
        initial_index(&snapshot(&format!("{plain}#EXT-X-ENDLIST"))).unwrap(),
        0
    );
}
