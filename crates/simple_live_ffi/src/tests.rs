use super::*;
use player_net::LiveStream;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
};

#[test]
fn mobile_core_contract_is_v2() {
    assert_eq!(core_api_version(), 2);
}

#[test]
fn resolve_share_returns_only_the_room_identity() {
    let request = SiteRequest::new();
    let room = request
        .resolve_share("【主播】https://live.bilibili.com/123?source=example")
        .unwrap()
        .unwrap();
    assert_eq!((room.site.as_str(), room.id.as_str()), ("bilibili", "123"));
    assert!(request.resolve_share("普通关键词").unwrap().is_none());
    assert!(
        request
            .resolve_share("https://example.invalid/123")
            .is_err()
    );
    request.cancel();
    assert!(matches!(
        request.resolve_share("123"),
        Err(LiveError::Cancelled)
    ));
}

fn fixture(stream: LiveStream) -> RoomEntry {
    RoomEntry::try_from(sites::RoomEntry::Playable(
        sites::Playback {
            room: sites::Room {
                site: "huya".into(),
                id: "123".into(),
                title: "测试 🌅".into(),
                live: true,
                ..Default::default()
            },
            qualities: vec![sites::Quality {
                id: "1".into(),
                label: "高清".into(),
            }],
            sources: vec![sites::Source {
                label: "线路 1".into(),
                stream,
                video_codec: sites::VideoCodec::Unknown,
            }],
        },
        None,
    ))
    .unwrap()
}

#[test]
fn late_response_releases_ticket_without_cancelling_another_request() {
    let a = SiteRequest::new();
    let b = SiteRequest::new();
    let entry = fixture(LiveStream::parse("https://example.invalid/a.flv").unwrap());
    let weak = Arc::downgrade(entry.ticket.as_ref().unwrap());
    let (send, recv) = mpsc::channel();
    let (started, ready) = mpsc::channel();
    let request = a.clone();
    let job = thread::spawn(move || {
        request.run("huya", |_, _| {
            started.send(()).unwrap();
            recv.recv().unwrap();
            Ok(entry)
        })
    });
    ready.recv().unwrap();
    a.cancel();
    a.cancel();
    assert_eq!(b.run("douyu", |s, _| Ok(s.id())), Ok("douyu"));
    send.send(()).unwrap();
    assert!(matches!(job.join().unwrap(), Err(LiveError::Cancelled)));
    assert!(weak.upgrade().is_none());
    assert_eq!(a.live_status("huya", "123"), Err(LiveError::Cancelled));
}

#[test]
fn preview_and_invalid_input_never_open_media() {
    let preview = RoomEntry::try_from(sites::RoomEntry::Preview(Default::default())).unwrap();
    assert!(preview.sources.is_empty() && preview.ticket.is_none());
    let req = SiteRequest::new();
    for site in ["bilibili", "huya", "douyin", "douyu"] {
        assert!(matches!(
            req.recommend(site, -1),
            Err(LiveError::InvalidInput)
        ));
    }
    assert!(matches!(
        req.open_room("unknown", "1"),
        Err(LiveError::InvalidInput)
    ));
    let entry = fixture(LiveStream::parse("https://example.invalid/a.m3u8").unwrap());
    assert!(entry.sources[0].hls);
    assert_eq!(entry.qualities[0].label, "高清");
    let ticket = entry.ticket.unwrap();
    assert!(matches!(ticket.reader(-1), Err(LiveError::InvalidInput)));
    assert!(matches!(ticket.reader(1), Err(LiveError::InvalidInput)));
    assert!(matches!(
        req.select_quality(&ticket, "unknown"),
        Err(LiveError::InvalidInput)
    ));
}

#[test]
fn cancellation_only_affects_its_reader_and_rejects_late_reads() {
    let endpoint =
        LiveStream::from_json(br#"{"url":"https://example.invalid/a.flv","expires_at":1}"#)
            .unwrap();
    let ticket = fixture(endpoint).ticket.unwrap();
    for _ in 0..100 {
        let reader = ticket.reader(0).unwrap();
        let weak = Arc::downgrade(&reader);
        assert_eq!(reader.read(1), Err(LiveError::InvalidInput));
        reader.cancel();
        reader.cancel();
        assert_eq!(reader.open(), Err(LiveError::Cancelled));
        assert_eq!(reader.read(1), Err(LiveError::Cancelled));
        assert_eq!(reader.failure_detail(), None);
        drop(reader);
        assert!(weak.upgrade().is_none());
    }
    let reader = ticket.reader(0).unwrap();
    assert_eq!(reader.open(), Err(LiveError::Expired));
    assert_eq!(reader.failure_detail().as_deref(), Some("expired"));
    assert_eq!(ticket.reader(0).unwrap().failure_detail(), None);
}

#[test]
fn stream_keeps_network_in_rust_and_propagates_end_and_rate_limit() {
    for code in [200, 429] {
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}/sample.flv", server.local_addr().unwrap());
        let job = thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            let mut bytes = [0; 1024];
            assert!(socket.read(&mut bytes).unwrap() > 0);
            write!(
                socket,
                "HTTP/1.1 {code} Test\r\nContent-Length: 3\r\n\r\nFLV"
            )
            .unwrap();
        });
        let ticket = fixture(LiveStream::parse(&url).unwrap()).ticket.unwrap();
        let reader = ticket.reader(0).unwrap();
        if code == 200 {
            assert_eq!(reader.open().unwrap(), "flv");
            assert_eq!(reader.open(), Err(LiveError::InvalidInput));
            assert_eq!(reader.read(0), Err(LiveError::InvalidInput));
            assert_eq!(reader.read(1).unwrap(), b"F");
            assert_eq!(reader.read(i32::MAX).unwrap(), b"LV");
            assert!(reader.read(1).unwrap().is_empty());
            assert_eq!(reader.failure_detail(), None);
        } else {
            assert_eq!(reader.open(), Err(LiveError::RateLimited));
            assert_eq!(reader.failure_detail().as_deref(), Some("http_429"));
        }
        job.join().unwrap();
    }
}

#[test]
fn unsupported_hls_variant_is_not_a_retryable_network_error() {
    let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}/index.m3u8", server.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let (mut socket, _) = server.accept().unwrap();
        let mut bytes = [0; 1024];
        assert!(socket.read(&mut bytes).unwrap() > 0);
        let playlist =
            "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1,CODECS=\"avc1.42e01e,ac-3\"\nother.m3u8\n";
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{playlist}",
            playlist.len()
        )
        .unwrap();
    });
    let ticket = fixture(LiveStream::parse(&url).unwrap()).ticket.unwrap();
    let reader = ticket.reader(0).unwrap();
    assert_eq!(reader.open(), Err(LiveError::Unsupported));
    assert_eq!(
        reader.failure_detail().as_deref(),
        Some("unsupported_codec")
    );
    worker.join().unwrap();
}

#[test]
fn media_failure_details_distinguish_rejected_redirects_and_http_errors_without_addresses() {
    let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!(
        "http://{}/sample.flv?sign=private",
        server.local_addr().unwrap()
    );
    let worker = thread::spawn(move || {
        for status in [
            "302 Test\r\nLocation: https://other.invalid/private.flv?auth=private",
            "302 Test",
            "400 Test",
            "410 Test",
            "403 Test",
            "503 Test",
            "200 Test",
        ] {
            let (mut socket, _) = server.accept().unwrap();
            let mut bytes = [0; 1024];
            assert!(socket.read(&mut bytes).unwrap() > 0);
            write!(socket, "HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n").unwrap();
        }
    });
    let ticket = fixture(LiveStream::parse(&url).unwrap()).ticket.unwrap();
    let other = ticket.reader(0).unwrap();
    for (error, detail) in [
        (LiveError::Unsupported, "redirect_origin"),
        (LiveError::Unsupported, "redirect_format"),
        (LiveError::Unsupported, "http_400"),
        (LiveError::Expired, "http_410"),
        (LiveError::Forbidden, "http_403"),
        (LiveError::Network, "http_503"),
    ] {
        let reader = ticket.reader(0).unwrap();
        assert_eq!(reader.failure_detail(), None);
        assert_eq!(reader.open(), Err(error));
        assert_eq!(reader.failure_detail().as_deref(), Some(detail));
        assert_eq!(other.failure_detail(), None);
    }
    assert_eq!(other.open().unwrap(), "flv");
    assert_eq!(other.failure_detail(), None);
    worker.join().unwrap();
}
