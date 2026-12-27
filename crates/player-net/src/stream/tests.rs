use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread::{self, JoinHandle},
};

mod tls;

fn listener() -> TcpListener {
    TcpListener::bind(("127.0.0.1", 0)).unwrap()
}

fn accept(socket: &TcpListener) -> TcpStream {
    socket.set_nonblocking(true).unwrap();
    let start = Instant::now();
    loop {
        if let Ok((peer, _)) = socket.accept() {
            peer.set_nonblocking(false).unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(12)))
                .unwrap();
            return peer;
        }
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "本机服务器未收到请求"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn headers(reader: impl Read) -> std::io::Result<String> {
    let mut lines = BufReader::new(reader);
    let mut result = String::new();
    while !result.ends_with("\r\n\r\n") {
        if lines.read_line(&mut result)? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
    }
    Ok(result)
}

fn serve(
    count: usize,
    action: impl Fn(usize, &str, &mut TcpStream) + Send + 'static,
) -> (LiveStream, JoinHandle<()>) {
    let socket = listener();
    let url = format!(
        "http://{}/source?signature=TEST_ONLY",
        socket.local_addr().unwrap()
    );
    let stream=LiveStream::from_json(format!(r#"{{"url":"{url}","headers":{{
        "User-Agent":"SimpleLiveDesktopFixture/1","Referer":"https://fixture.invalid/",
        "Authorization":"Bearer TEST_ONLY","Cookie":"session=TEST_ONLY","Origin":"https://fixture.invalid"
    }}}}"#).as_bytes()).unwrap();
    let thread = thread::spawn(move || {
        for i in 0..count {
            let mut peer = accept(&socket);
            let request = headers(&mut peer).unwrap();
            action(i, &request, &mut peer);
        }
    });
    (stream, thread)
}

#[test]
fn header_isolation_same_origin_redirect_chunked_body_and_eof() {
    let (live, server) = serve(3, |i, request, peer| {
        let request = request.to_lowercase();
        if i < 2 {
            for expected in [
                "user-agent: simplelivedesktopfixture/1",
                "referer: https://fixture.invalid/",
                "authorization: bearer test_only",
                "cookie: session=test_only",
                "origin: https://fixture.invalid",
            ] {
                assert!(request.contains(expected));
            }
        } else {
            assert!(!request.contains("test_only") && !request.contains("fixture"));
        }
        if i == 0 {
            peer.write_all(
                b"HTTP/1.1 302 Found\r\nLocation: /redirected\r\nContent-Length: 0\r\n\r\n",
            )
            .unwrap();
        } else {
            assert!(request.starts_with("get /redirected "));
            peer.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nFLV\r\n2\r\nab\r\n0\r\n\r\n").unwrap();
        }
    });
    let clean = LiveStream::parse(live.url.join("/redirected").unwrap().as_str()).unwrap();
    for source in [live, clean] {
        let mut stream = Stream::open(&source, Arc::default()).unwrap();
        let mut result = Vec::new();
        let mut buf = [0; 2];
        loop {
            let n = stream.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            result.extend_from_slice(&buf[..n]);
        }
        assert_eq!(&result, b"FLVab");
    }
    server.join().unwrap();
}

#[test]
fn flv_batch_delivers_first_chunk_then_combines_and_splits_without_losing_bytes() {
    let (source, server) = serve(1, |_, _, peer| {
        peer.write_all(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
            3\r\nFLV\r\n2\r\nab\r\n2\r\ncd\r\n3\r\nefg\r\n1\r\nh\r\n0\r\n\r\n",
        )
        .unwrap();
    });
    let cancel = Arc::<AtomicBool>::default();
    let mut stream = Stream::open(&source, cancel.clone()).unwrap();
    let mut buf = [0; 5];
    assert_eq!(stream.read_batched(&mut []).unwrap(), 0);
    assert_eq!(stream.read_batched(&mut buf).unwrap(), 3);
    assert_eq!(&buf[..3], b"FLV");
    assert_eq!(stream.read_batched(&mut buf).unwrap(), 5);
    assert_eq!(&buf, b"abcde");
    assert_eq!(stream.read_batched(&mut buf).unwrap(), 3);
    assert_eq!(&buf[..3], b"fgh");
    assert_eq!(stream.read_batched(&mut buf).unwrap(), 0);
    assert_eq!(stream.read(&mut buf).unwrap(), 0);
    cancel.store(true, Ordering::Release);
    assert_eq!(stream.read_batched(&mut buf), Err(CANCELLED));
    server.join().unwrap();
}

#[test]
fn flv_batch_window_flushes_partial_data_then_resumes_the_same_response() {
    let (resume, wait) = std::sync::mpsc::channel();
    let (source, server) = serve(1, move |_, _, peer| {
        peer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nFLV")
            .unwrap();
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
        peer.write_all(b"ab").unwrap();
    });
    let mut stream = Stream::open(&source, Arc::default()).unwrap();
    let mut buf = [0; 32];
    assert_eq!(stream.read_batched(&mut buf[..1]).unwrap(), 1);
    assert_eq!(stream.read_batched(&mut buf).unwrap(), 2);
    assert_eq!(&buf[..2], b"LV");
    resume.send(()).unwrap();
    assert_eq!(stream.read_batched(&mut buf).unwrap(), 2);
    assert_eq!(&buf[..2], b"ab");
    assert_eq!(stream.read_batched(&mut buf).unwrap(), 0);
    server.join().unwrap();
}

#[test]
fn flv_batch_reports_truncation_after_delivering_the_last_valid_bytes() {
    let (source, server) = serve(1, |_, _, peer| {
        peer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nFLV")
            .unwrap();
    });
    let mut stream = Stream::open(&source, Arc::default()).unwrap();
    let mut buf = [0; 32];
    assert_eq!(stream.read_batched(&mut buf[..1]).unwrap(), 1);
    assert_eq!(stream.read_batched(&mut buf).unwrap(), 2);
    assert_eq!(&buf[..2], b"LV");
    assert_eq!(stream.read_batched(&mut buf), Err(NETWORK));
    server.join().unwrap();
}

#[test]
fn blocked_redirect_cannot_receive_headers() {
    let other = listener();
    let target = other.local_addr().unwrap();
    let (source, server) = serve(1, move |_, _, peer| {
        write!(
            peer,
            "HTTP/1.1 307 Redirect\r\nLocation: http://{target}/\r\nContent-Length: 0\r\n\r\n"
        )
        .unwrap();
    });
    let err = Stream::open(&source, Arc::default()).err().unwrap();
    assert_eq!(err.kind(), "invalid_input");
    assert_eq!(err.code(), Some(307));
    assert_eq!(err.redirect_reason(), Some("redirect_origin"));
    assert!(!format!("{err:?} {err}").contains(&target.to_string()));
    server.join().unwrap();
    other.set_nonblocking(true).unwrap();
    assert!(matches!(other.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
}

#[test]
fn redirects_bounded_http_status_classified_without_retry_and_redacted() {
    let (source, server) = serve(4, |_, _, peer| {
        peer.write_all(b"HTTP/1.1 302 Redirect\r\nLocation: /loop\r\nContent-Length: 0\r\n\r\n")
            .unwrap();
    });
    let err = Stream::open(&source, Arc::default()).err().unwrap();
    assert_eq!(err.kind(), "invalid_input");
    assert_eq!(err.code(), Some(302));
    assert_eq!(err.redirect_reason(), Some("redirect_limit"));
    server.join().unwrap();
    for (code, kind) in [
        (401, "forbidden"),
        (403, "forbidden"),
        (404, "not_found"),
        (408, "timeout"),
        (429, "network"),
        (503, "network"),
    ] {
        let (source, server) = serve(1, move |_, _, peer| {
            write!(
                peer,
                "HTTP/1.1 {code} TEST_ONLY\r\nContent-Length: 9\r\n\r\nTEST_ONLY"
            )
            .unwrap();
        });
        let err = Stream::open(&source, Arc::default()).err().unwrap();
        assert_eq!(err.kind(), kind);
        assert_eq!(err.code(), Some(code));
        assert_eq!(err.redirect_reason(), None);
        assert!(!format!("{err:?} {err} {source:?}").contains("TEST_ONLY"));
        assert!(err.source().is_none());
        server.join().unwrap();
    }
}

#[test]
fn invalid_locations_retain_status_without_request_or_response_text() {
    for location in [
        "",
        "Location: \r\n",
        "Location: /one.flv\r\nLocation: /two.flv\r\n",
        "Location: https://TARGET_ONLY@edge.invalid/video.flv?token=TEST_ONLY\r\n",
        "Location: /TARGET_ONLY.flv#TEST_ONLY\r\n",
    ] {
        let (source, server) = serve(1, move |_, _, peer| {
            write!(
                peer,
                "HTTP/1.1 303 TEST_ONLY\r\n{location}Content-Length: 0\r\n\r\n"
            )
            .unwrap();
        });
        let err = Stream::open(&source, Arc::default()).err().unwrap();
        server.join().unwrap();
        assert_eq!(err.kind(), "invalid_input");
        assert_eq!(err.code(), Some(303));
        assert_eq!(err.redirect_reason(), Some("redirect_format"));
        assert_eq!(err.to_string(), "invalid_input redirect_format (HTTP 303)");
        let debug = format!("{err:?}");
        for value in [
            "TEST_ONLY",
            "TARGET_ONLY",
            "edge.invalid",
            "fixture.invalid",
        ] {
            assert!(!debug.contains(value));
        }
        assert!(err.source().is_none());
    }
}

#[test]
fn cancel_during_dns_without_external_lookups() {
    struct Blocked(Arc<AtomicBool>);
    impl reqwest::dns::Resolve for Blocked {
        fn resolve(&self, _: reqwest::dns::Name) -> reqwest::dns::Resolving {
            let cancel = self.0.clone();
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(60)).await;
                cancel.store(true, Ordering::Release);
                std::future::pending().await
            })
        }
    }
    let source = LiveStream::parse("https://fixture.invalid/").unwrap();
    let cancel = Arc::<AtomicBool>::default();
    let client = Client::builder().dns_resolver(Arc::new(Blocked(cancel.clone())));
    let start = Instant::now();
    assert_eq!(
        Stream::connect(&source, cancel, start + OPEN, client).err(),
        Some(CANCELLED)
    );
    eprintln!(
        "dns simulated cancel total_ms={}",
        start.elapsed().as_millis()
    );
    assert!(start.elapsed() < Duration::from_secs(2));
}

fn stall(body: bool, cancel: Option<Arc<AtomicBool>>) -> (LiveStream, JoinHandle<()>) {
    serve(1, move |_, _, peer| {
        if body {
            peer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\n")
                .unwrap();
        }
        if let Some(cancel) = &cancel {
            thread::sleep(Duration::from_millis(80));
            cancel.store(true, Ordering::Release);
        }
        // 必须观察到客户端关闭连接，不能只验证本地返回码。
        match peer.read(&mut [0]) {
            Ok(0) => (),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) => {}
            _ => panic!("未按期关闭连接"),
        }
    })
}

#[test]
fn cancel_open_and_stalled_body_closes_connection() {
    for body in [false, true] {
        let cancel = Arc::<AtomicBool>::default();
        let (source, server) = stall(body, Some(cancel.clone()));
        let start = Instant::now();
        let err = Stream::open(&source, cancel)
            .and_then(|mut s| s.read(&mut [0]))
            .unwrap_err();
        server.join().unwrap();
        assert_eq!(err, CANCELLED);
        eprintln!(
            "body={body} cancel total_ms={}",
            start.elapsed().as_millis()
        );
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}

#[test]
fn probe_deadline_limits_connection_and_body() {
    for body in [false, true] {
        let (source, server) = stall(body, None);
        let start = Instant::now();
        let deadline = start + Duration::from_millis(250);
        let err = Stream::open_until(&source, Arc::default(), deadline)
            .and_then(|mut s| s.read_until(&mut [0], deadline))
            .unwrap_err();
        server.join().unwrap();
        assert_eq!(err, TIMEOUT);
        assert!(
            start.elapsed() >= Duration::from_millis(250)
                && start.elapsed() < Duration::from_secs(2)
        );
    }
}

#[test]
#[ignore = "实际等待打开 8 秒及无数据 5 秒"]
fn default_deadlines() {
    for (body, limit) in [(false, OPEN), (true, IDLE)] {
        let (source, server) = stall(body, None);
        let start = Instant::now();
        let err = Stream::open(&source, Arc::default())
            .and_then(|mut s| s.read(&mut [0]))
            .unwrap_err();
        server.join().unwrap();
        assert_eq!(err, TIMEOUT);
        eprintln!(
            "body={body} timeout total_ms={}",
            start.elapsed().as_millis()
        );
        assert!(start.elapsed() >= limit && start.elapsed() < limit + Duration::from_secs(2));
    }
}

#[test]
fn site_redirects_scope_media_credentials_to_explicit_hosts() {
    let source = LiveStream::from_json(
        br#"{"url":"https://live.site.invalid/a.flv","headers":{
            "User-Agent":"App/1","Referer":"https://site.invalid/","Origin":"https://site.invalid",
            "Cookie":"session=TEST_ONLY","Authorization":"Bearer TEST_ONLY"
        }}"#,
    )
    .unwrap()
    .with_site_redirects(&["authorized.cdn.invalid"])
    .unwrap();
    let authorized = source
        .redirect(&source.url, "https://authorized.cdn.invalid/new.flv")
        .unwrap();
    let mut trusted = true;
    let same = source.redirect(&source.url, "/next.flv").unwrap();
    assert_eq!(source.request_headers(&same, &mut trusted).len(), 5);
    let headers = source.request_headers(&authorized, &mut trusted);
    assert_eq!(headers.len(), 4);
    assert!(headers.contains_key(header::COOKIE) && headers.contains_key(header::AUTHORIZATION));
    assert!(!headers.contains_key(header::ORIGIN));
    for host in [
        "new.cdn.invalid",
        "authorized.cdn.invalid.other",
        "sub.authorized.cdn.invalid",
    ] {
        let mut trusted = true;
        let edge = source
            .redirect(&authorized, &format!("https://{host}/a.flv"))
            .unwrap();
        for target in [&edge, &authorized, &same] {
            let headers = source.request_headers(target, &mut trusted);
            assert_eq!(headers.len(), 2);
            assert_eq!(headers[header::USER_AGENT], "App/1");
            assert_eq!(headers[header::REFERER], "https://site.invalid/");
            assert!(!trusted);
        }
    }
}

#[test]
fn site_redirects_require_public_https_and_explicit_opt_in() {
    let live = LiveStream::parse("https://site.invalid/a.flv?source=TEST_ONLY").unwrap();
    let target = "https://node.cdn.invalid/new.flv";
    assert_eq!(live.redirect(&live.url, target), Err(Reject::Origin));
    // 普通用户 URL 不要求扩展名，仍可跟随同源相对路径。
    assert!(live.redirect(&live.url, "/live?part=2").is_ok());
    let live = live.with_site_redirects(&[]).unwrap();
    let next = live.redirect(&live.url, target).unwrap();
    assert_eq!(next.as_str(), target);
    assert_ne!(live.url.origin(), next.origin());
    assert_eq!(
        live.redirect(&next, "/more.flv").unwrap().origin(),
        next.origin()
    );
    for (bad, reason) in [
        ("https://node.localhost/a.flv", "redirect_domain"),
        ("https://10.1.2.3/a.flv", "redirect_domain"),
        ("https://[::ffff:127.0.0.1]/a.flv", "redirect_domain"),
        ("https://[fe80::1]/a.flv", "redirect_domain"),
        ("https://2130706433/a.flv", "redirect_domain"),
        ("https://node..cdn.invalid/a.flv", "redirect_domain"),
        ("https://node.cdn.invalid:8080/a.flv", "redirect_port"),
        ("https://node.cdn.invalid:0/a.flv", "redirect_port"),
        ("https://node.cdn.invalid/a.m3u8", "redirect_path"),
        ("https://user@node.cdn.invalid/a.flv", "redirect_format"),
        ("https://@node.cdn.invalid/a.flv", "redirect_format"),
        ("//node.cdn.invalid/a.flv", "redirect_format"),
        ("http://node.cdn.invalid/a.flv", "redirect_protocol"),
        ("https://127.0.0.1/a.flv", "redirect_domain"),
        ("file:///movie.flv", "redirect_protocol"),
    ] {
        let rejection = live.redirect(&live.url, bad).unwrap_err();
        let error = NetError::rejected(302, rejection);
        assert_eq!(error.redirect_reason(), Some(reason));
        assert_eq!(error.code(), Some(302));
        assert_eq!(error.kind(), "invalid_input");
    }
    for origin in [&live.url, &next] {
        for bad in ["/watch?file=a.flv", "/playlist.m3u8", "/live.flv/index"] {
            assert_eq!(live.redirect(origin, bad), Err(Reject::Path));
        }
        assert!(live.redirect(origin, "?token=TEST_ONLY").is_ok());
    }
    let private = LiveStream::from_json(
        br#"{"url":"https://site.invalid/a.flv","headers":{"Referer":"https://site.invalid/?private=1"}}"#,
    )
    .unwrap();
    assert!(private.with_site_redirects(&[]).is_err());
    assert!(
        LiveStream::from_json(
            br#"{"url":"https://site.invalid/a.flv","cdn_auth_hosts":["cdn.invalid"]}"#
        )
        .is_err()
    );
}

#[test]
fn rejected_dns_error_preserves_redirect_domain_classification() {
    struct RejectDns;
    impl reqwest::dns::Resolve for RejectDns {
        fn resolve(&self, _: reqwest::dns::Name) -> reqwest::dns::Resolving {
            Box::pin(async {
                Err(Box::new(NetError::rejected_address())
                    as Box<dyn std::error::Error + Send + Sync>)
            })
        }
    }
    let source = LiveStream::parse("https://fixture.invalid/live.flv").unwrap();
    let client = Client::builder().dns_resolver(Arc::new(RejectDns));
    let err = Stream::connect(&source, Arc::default(), Instant::now() + OPEN, client)
        .err()
        .unwrap();
    assert_eq!(err.kind(), "invalid_input");
    assert_eq!(err.code(), None);
    assert_eq!(err.redirect_reason(), Some("redirect_domain"));
}
