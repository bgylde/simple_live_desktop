use super::*;
use serde_json::json;
use std::{
    net::{TcpListener as BlockingTcp, UdpSocket as BlockingUdp},
    sync::atomic::AtomicBool,
    time::Instant,
};

const LOOPBACK: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);

fn v4(address: std::net::SocketAddr) -> SocketAddrV4 {
    match address {
        std::net::SocketAddr::V4(address) => address,
        _ => unreachable!(),
    }
}

fn wait_for(mut success: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !success() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn manual_addresses_reject_external_targets_before_connecting() {
    let stop = AtomicBool::new(true);
    for ip in ["10.3.2.1", "http://192.168.1.1:23234/", "172.16.0.1:23234"] {
        assert_eq!(connect(ip, &stop), Err(Error::Cancelled));
    }
    for ip in [
        "https://192.168.1.1",
        "example.org",
        "127.1",
        "0.0.0.0",
        "192.168.1.1@10.0.0.1",
        "172.32.0.1",
        "192.168.1.1:80",
        "192.168.1.1/path",
        "169.254.169.254",
        "224.0.0.1",
    ] {
        assert_eq!(connect(ip, &stop), Err(Error::InvalidAddress));
    }
}

#[test]
fn discovery_sends_hello_uses_packet_source_deduplicates_and_stops() {
    let client = BlockingUdp::bind(LOOPBACK).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let session = Session::bind(
        LOOPBACK,
        LOOPBACK,
        vec![],
        vec![v4(client.local_addr().unwrap())],
        Profile {
            name: "客厅电视 🌙".into(),
            platform: "TV".into(),
            version: "1.0.2".into(),
        }
        .normalized(),
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    assert!(session.receiving() && session.discovering());
    let mut buf = [0u8; 1024];
    let (size, addr) = client.recv_from(&mut buf).unwrap();
    let hello: Value = serde_json::from_slice(&buf[..size]).unwrap();
    assert_eq!(hello["type"], "hello");
    let probe = br#"{"id":"phone","type":"hello"}"#;
    client.send_to(probe, addr).unwrap();
    let (size, _) = client.recv_from(&mut buf).unwrap();
    let identity: Value = serde_json::from_slice(&buf[..size]).unwrap();
    assert_eq!(identity["id"], hello["id"]);
    assert_eq!(identity["name"], "Simple Live");
    assert_eq!(identity["type"], "tv");
    // 等待限流窗口后再测旧版纯文本探测包。
    std::thread::sleep(Duration::from_millis(280));
    client.send_to(b"Who is SimpleLive?", addr).unwrap();
    let (size, _) = client.recv_from(&mut buf).unwrap();
    let legacy: Value = serde_json::from_slice(&buf[..size]).unwrap();
    assert_eq!(legacy["id"], hello["id"]);
    assert_eq!(legacy["type"], "tv");
    client.send_to(&buf[..size], addr).unwrap();
    let tv = br#"{"id":"tv01","name":"SimpleLive-TV","type":"tv","address":"1.2.3.4"}"#;
    client.send_to(tv, addr).unwrap();
    wait_for(|| session.devices().first().is_some_and(|d| d.id == "tv01"));
    // 等待同一 IP 的第二个包已处理，再测试刷新，避免旧 UDP 包晚于清空抵达。
    client
        .send_to(br#"{"id":"tv02","name":"SimpleLive-TV","type":"tv"}"#, addr)
        .unwrap();
    wait_for(|| session.devices().first().is_some_and(|d| d.id == "tv02"));
    assert_eq!(session.devices().len(), 1);
    assert_eq!(session.devices()[0].address, Ipv4Addr::LOCALHOST);
    session.refresh();
    client.recv_from(&mut buf).unwrap();
    assert!(session.devices().is_empty());
    drop(session);
    wait_for(|| BlockingUdp::bind(addr).is_ok());
}

#[test]
fn each_port_can_be_used_independently_when_another_client_is_open() {
    let tcp = BlockingTcp::bind(LOOPBACK).unwrap();
    let udp = BlockingUdp::bind(LOOPBACK).unwrap();
    let t = v4(tcp.local_addr().unwrap());
    let u = v4(udp.local_addr().unwrap());
    assert!(matches!(
        Session::bind(
            t,
            u,
            vec![],
            vec![],
            Profile::default(),
            None,
            Arc::new(AtomicBool::new(false))
        ),
        Err(Error::Unavailable)
    ));
    let receive = Session::bind(
        LOOPBACK,
        u,
        vec![],
        vec![],
        Profile::default(),
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    assert!(receive.receiving() && !receive.discovering());
    let discover = Session::bind(
        t,
        LOOPBACK,
        vec![],
        vec![],
        Profile::default(),
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    assert!(!discover.receiving() && discover.discovering());
}

async fn server_with_inbox() -> (SocketAddrV4, mpsc::Receiver<Incoming>) {
    server_with_profile(Profile::default()).await
}

async fn server_with_profile(profile: Profile) -> (SocketAddrV4, mpsc::Receiver<Incoming>) {
    let listener = TcpListener::bind(LOOPBACK).await.unwrap();
    let address = v4(listener.local_addr().unwrap());
    let (tx, rx) = mpsc::sync_channel(MAX_PENDING);
    let state = server::ServerState {
        id: "test-id".into(),
        profile: profile.normalized(),
        inbox: tx,
        store: None,
        ask_before_write: Arc::new(AtomicBool::new(false)),
        events: Arc::default(),
        approvals: Arc::default(),
        account_pulls: Arc::default(),
    };
    tokio::spawn(server::listen(listener, state));
    (address, rx)
}

#[tokio::test]
#[ignore = "需安装 Dart SDK，DART 可指定可执行文件"]
async fn dart_sdk_http_interop() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let (address, inbox) = server_with_inbox().await;
    let (mut child, port) = tokio::task::spawn_blocking(move || {
        let mut command = Command::new(std::env::var_os("DART").unwrap_or_else(|| "dart".into()));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/src/lan/peer.dart"))
            .arg(address.to_string())
            .stdout(Stdio::piped())
            .spawn()
            .expect("请检查 DART 路径");
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let port = line.trim().parse::<u16>().expect("Dart 未能发送测试数据");
        (child, port)
    })
    .await
    .unwrap();
    let messages = inbox.try_iter().collect::<Vec<_>>();
    assert_eq!(
        messages.iter().map(|m| m.kind).collect::<Vec<_>>(),
        [Kind::Favorites, Kind::Tags, Kind::History, Kind::Keywords]
    );
    assert!(messages.iter().all(|m| m.overlay));
    let target = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    let device = Device {
        id: "dart-test".into(),
        address: Ipv4Addr::LOCALHOST,
        platform: "android".into(),
        version: "1.0.0".into(),
        name: "测试设备".into(),
        protocol: 1,
        capabilities: vec![],
    };
    client::transmit(
        &device,
        target,
        Kind::Favorites,
        messages[0].data.clone(),
        true,
        &AtomicBool::new(false),
    )
    .await
    .unwrap();
    assert!(child.wait().unwrap().success());
}

#[tokio::test]
async fn http_round_trip_matches_flutter_arrays_and_keeps_overlay_pending() {
    let (address, inbox) = server_with_profile(Profile {
        name: "客厅电视 🌙".into(),
        platform: "TV".into(),
        version: "1.2.3".into(),
    })
    .await;
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let info = http
        .get(format!("http://{address}/info"))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let info: Value = serde_json::from_slice(&info).unwrap();
    assert_eq!(info["address"], "127.0.0.1");
    assert_eq!(info["port"], 23234);
    assert_eq!(info["type"], "tv");
    assert_eq!(info["name"], "客厅电视 🌙");
    assert_eq!(info["version"], "1.2.3");
    assert_eq!(info["protocol"], PROTOCOL_V2);
    let mut device = Device::parse(Ipv4Addr::LOCALHOST, &info, true).unwrap();
    assert!(device.supports_v2());
    let stop = AtomicBool::new(false);
    let follow = json!([{"id":"douyu_123", "roomId":"123", "siteId":"douyu", "userName":"甲",
        "face":"", "tag":"收藏", "addTime":"2026-05-01 12:00:00.123456"}]);
    let tags = json!([{"id":"tag1","tag":"收藏","userId":["douyu_123"]}]);
    let history = json!([{"id":"huya_test", "roomId":"test", "siteId":"huya", "userName":"乙",
        "face":"", "updateTime":"2026-05-01 12:00:00.123456"}]);
    let account = json!({"cookie": "SESSDATA=sample%2Fok==; DedeUserID=42"});
    let douyu_account = json!({"cookie": "acf_uid=42; acf_auth=sample"});
    let douyu_mobile = json!({"cookie": "m_uid=42; acf_jwt_token=a.b.c"});
    let huya_account = json!({"cookie": "yyuid=123; udb_passdata=sample"});
    let douyin_account = json!({"cookie": "sessionid=sample; ttwid=tt"});
    for (kind, data, overlay, expected_overlay) in [
        (Kind::Favorites, follow, true, true),
        (Kind::Tags, tags, true, true),
        (Kind::History, history, false, false),
        (Kind::Keywords, json!(["示例"]), false, false),
        (Kind::BiliAccount, account, true, false),
        (Kind::DouyuAccount, douyu_account, true, false),
        (Kind::DouyuAccount, douyu_mobile, false, false),
        (Kind::HuyaAccount, huya_account, true, false),
        (Kind::DouyinAccount, douyin_account, true, false),
    ] {
        let bytes = data.to_string().into_bytes();
        client::transmit(&device, address, kind, bytes.clone(), overlay, &stop)
            .await
            .unwrap();
        let message = inbox.try_recv().unwrap();
        assert_eq!(message.source, Ipv4Addr::LOCALHOST);
        assert_eq!(message.kind, kind);
        assert_eq!(message.data, bytes);
        assert_eq!(message.overlay, expected_overlay);
        if kind.is_account() {
            assert!(extract_account_cookie(kind, &message.data).is_some());
        }
        if kind == Kind::BiliAccount {
            assert_eq!(
                extract_bili_cookie(&message.data)
                    .as_deref()
                    .map(Vec::as_slice),
                Some(b"SESSDATA=sample%2Fok==; DedeUserID=42".as_slice())
            );
        }
    }
    device.id = "changed".into();
    assert_eq!(
        client::transmit(
            &device,
            address,
            Kind::History,
            b"[]".to_vec(),
            false,
            &stop
        )
        .await,
        Err(Error::DeviceChanged)
    );
    assert!(inbox.try_recv().is_err());
}

#[tokio::test]
async fn server_rejects_unknown_data_and_bounds_queue_before_acknowledging() {
    let (address, inbox) = server_with_inbox().await;
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let post = |path: &str| http.post(format!("http://{address}/sync/{path}"));
    for (request, status) in [
        (post("unknown").body("{}"), 404),
        (post("account/bilibili").body("{}"), 400),
        (post("account/bilibili").body(r#"{"cookie":""}"#), 400),
        (
            post("account/douyu").body(r#"{"cookie":"m_uid=42; acf_dmjwt_token=a.b.c"}"#),
            400,
        ),
        (
            post("account/bilibili").body(r#"{"cookie":"DedeUserID=1"}"#),
            400,
        ),
        (
            post("account/bilibili").body(format!(
                r#"{{"cookie":"SESSDATA={}"}}"#,
                "a".repeat(ACCOUNT_LIMIT)
            )),
            413,
        ),
        (post("follow?overlay=2").body("[]"), 400),
        (post("history").body("[{}]"), 400),
        (
            post("blocked_word").body("x".repeat(simple_live_exchange::KEYWORD_BYTES + 1)),
            413,
        ),
        (
            post("tag")
                .header("Origin", "http://example.invalid")
                .body("[]"),
            403,
        ),
    ] {
        assert_eq!(request.send().await.unwrap().status(), status);
    }
    assert!(inbox.try_recv().is_err());
    for _ in 0..MAX_PENDING {
        let response = post("blocked_word?overlay=1")
            .body(r#"["abc"]"#)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let body: Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
        assert_eq!(body["status"], true);
    }
    assert_eq!(post("tag").body("[]").send().await.unwrap().status(), 503);
    assert_eq!(inbox.try_iter().count(), MAX_PENDING);
}

#[tokio::test]
async fn lan_v2_exchange_merges_bidirectionally_and_validates_webdav_config() {
    let dir = tempfile::tempdir().unwrap();
    let server_db = Arc::new(Mutex::new(
        Store::open(dir.path().join("server.db")).unwrap(),
    ));
    let client_db = Mutex::new(Store::open(dir.path().join("client.db")).unwrap());
    server_db
        .lock()
        .unwrap()
        .set_favorite(
            &simple_live_store::Room {
                site: "huya".into(),
                id: "101".into(),
                anchor: "服务端关注".into(),
                ..Default::default()
            },
            true,
        )
        .unwrap();
    client_db
        .lock()
        .unwrap()
        .set_favorite(
            &simple_live_store::Room {
                site: "douyu".into(),
                id: "202".into(),
                anchor: "客户端关注".into(),
                ..Default::default()
            },
            true,
        )
        .unwrap();

    let listener = TcpListener::bind(LOOPBACK).await.unwrap();
    let addr = v4(listener.local_addr().unwrap());
    let (tx, rx) = mpsc::sync_channel(MAX_PENDING);
    let events = Arc::default();
    let approvals = Arc::default();
    let state = server::ServerState {
        id: "srv-v2".into(),
        profile: Profile::default().normalized(),
        inbox: tx,
        store: Some(server_db.clone()),
        ask_before_write: Arc::new(AtomicBool::new(false)),
        events: Arc::clone(&events),
        approvals,
        account_pulls: Arc::default(),
    };
    tokio::spawn(server::listen(listener, state));

    // 校验 WebDAV 配置推送提取与校验
    let valid_cfg = r#"{"url":"http://192.168.1.5:5244/dav/","username":"u","password":"p"}"#;
    let extracted = extract_webdav_config(valid_cfg.as_bytes()).unwrap();
    assert_eq!(
        extracted.url,
        "http://192.168.1.5:5244/dav/simple_live_app/backup.zip"
    );
    assert!(extracted.is_plain_http());
    assert_eq!(extracted.username, "u");
    assert_eq!(extracted.password.as_slice(), b"p");
    // 拒绝公网 HTTP 与用户名密码不配对
    assert!(
        extract_webdav_config(br#"{"url":"http://example.com/","username":"","password":""}"#)
            .is_none()
    );
    assert!(
        extract_webdav_config(br#"{"url":"https://dav.example/","username":"u","password":""}"#)
            .is_none()
    );

    // 通过 HTTP POST 测试 /sync/v2/exchange 真正写入服务端数据库
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let body = json!({
        "version": 1,
        "deviceId": "cli",
        "deviceName": "测试手机",
        "platform": "android",
        "mode": "bidirectional",
        "scope": SyncScope::ALL,
        "bundle": client_db.lock().unwrap().export_sync_bundle().unwrap(),
    });
    let resp = http
        .post(format!("http://{addr}/sync/v2/exchange"))
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let reply: Value = serde_json::from_slice(&resp.bytes().await.unwrap()).unwrap();
    assert_eq!(reply["status"], true);
    let merged: simple_live_store::SyncBundle =
        serde_json::from_value(reply["bundle"].clone()).unwrap();
    assert_eq!(merged.favorites.len(), 2);
    assert_eq!(server_db.lock().unwrap().favorites(0, 10).unwrap().len(), 2);
    assert_eq!(events.lock().unwrap().len(), 1);
    drop(rx);
}

#[tokio::test]
async fn account_pull_requires_approval_and_returns_cookie_once() {
    let listener = TcpListener::bind(LOOPBACK).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, _rx) = mpsc::sync_channel(4);
    let account_pulls: Arc<Mutex<VecDeque<PendingAccountPull>>> = Arc::default();
    let state = server::ServerState {
        id: "srv1".into(),
        profile: Profile {
            name: "测试端".into(),
            platform: "desktop".into(),
            version: "1.2.2".into(),
        },
        inbox: tx,
        store: None,
        ask_before_write: Arc::new(AtomicBool::new(false)),
        events: Arc::default(),
        approvals: Arc::default(),
        account_pulls: account_pulls.clone(),
    };
    let server_task = tokio::spawn(server::listen(listener, state));
    let http = reqwest::Client::builder().no_proxy().build().unwrap();

    // 允许场景：服务端确认后一次性返回凭据。
    let pulls_clone = account_pulls.clone();
    let approver = tokio::spawn(async move {
        for _ in 0..100 {
            let pending = pulls_clone.lock().unwrap().pop_front();
            if let Some(pending) = pending {
                assert_eq!(pending.info.site, "bilibili");
                assert_eq!(pending.info.device_name, "测试手机");
                let _ = pending
                    .respond
                    .send(Some(Zeroizing::new("SESSDATA=fixture".into())));
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("did not receive account pull request");
    });
    let resp = http
        .post(format!("http://{addr}/sync/account/bilibili/pull"))
        .body(json!({"deviceName":"测试手机"}).to_string())
        .send()
        .await
        .unwrap();
    approver.await.unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = serde_json::from_slice(&resp.bytes().await.unwrap()).unwrap();
    assert_eq!(body["status"], true);
    assert_eq!(body["cookie"], "SESSDATA=fixture");

    // 拒绝场景：服务端返回 None -> HTTP 403。
    let pulls_clone = account_pulls.clone();
    let rejector = tokio::spawn(async move {
        for _ in 0..100 {
            let pending = pulls_clone.lock().unwrap().pop_front();
            if let Some(pending) = pending {
                let _ = pending.respond.send(None);
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("did not receive account pull request");
    });
    let resp = http
        .post(format!("http://{addr}/sync/account/douyu/pull"))
        .body(json!({"deviceName":"测试手机"}).to_string())
        .send()
        .await
        .unwrap();
    rejector.await.unwrap();
    assert_eq!(resp.status(), 403);
    server_task.abort();
}
