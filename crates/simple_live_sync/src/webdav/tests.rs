use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::Instant,
};

#[test]
fn upload_requires_the_exact_list_even_when_loose_preview_skips_rows() {
    let temp = tempfile::tempdir().unwrap();
    let store = simple_live_store::Store::open(temp.path().join("synthetic.db")).unwrap();
    let favorite = serde_json::json!({"siteId":"huya","roomId":"42","id":"huya_42",
        "face":null,"userName":"sample", "addTime":"2024-02-29 10:00:00.2"});
    let history = serde_json::json!({"siteId":"huya","roomId":"42","id":"huya_42",
        "face":"","userName":"sample", "updateTime":"2024-02-29T10:00:00.123+08:00"});
    let old = format!("\u{feff} [ {favorite} ] ");
    assert!(validate(old.as_bytes()).is_ok());
    assert_eq!(list_len(old.as_bytes(), List::Favorites), Some(1));
    let incoming = format!("[{history}]");
    assert_eq!(list_len(incoming.as_bytes(), List::History), Some(1));
    assert_eq!(list_len(incoming.as_bytes(), List::Favorites), None);
    let mixed = format!("[{favorite}, {history}]");
    let plan = store
        .preview_list(mixed.as_bytes(), List::Favorites)
        .unwrap();
    assert_eq!((plan.added, plan.skipped), (1, 1));
    assert_eq!(list_len(mixed.as_bytes(), List::Favorites), None);
    for (key, value) in [
        ("siteId", "unknown"),
        ("extra", "invalid"),
        ("id", "huya_other"),
        ("addTime", "2025-02-29 10:00:00"),
    ] {
        let mut invalid = favorite.clone();
        invalid[key] = value.into();
        assert_eq!(
            list_len(format!("[{invalid}]").as_bytes(), List::Favorites),
            None
        );
    }
    for list in [List::Favorites, List::History, List::Keywords] {
        assert_eq!(list_len(&store.export_list(list).unwrap(), list), Some(0));
    }
    assert_eq!(list_len(br#"["sample"]"#, List::Keywords), Some(1));
    assert_eq!(list_len(br#"["sample"]"#, List::History), None);
}

fn request(socket: &TcpStream) -> String {
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut reader = BufReader::new(socket);
    let mut data = String::new();
    while !data.ends_with("\r\n\r\n") {
        assert!(reader.read_line(&mut data).unwrap() != 0 && data.len() < 8192);
    }
    let len = data
        .to_ascii_lowercase()
        .lines()
        .find_map(|s| s.strip_prefix("content-length: "))
        .map(|n| n.parse::<usize>().unwrap())
        .unwrap_or_default();
    assert!(len < 4096);
    let mut body = vec![0; len];
    reader.read_exact(&mut body).unwrap();
    if body.starts_with(b"PK") {
        assert!(Backup::decode(&body).unwrap().recognized());
        data.push_str("[zip]");
    } else {
        data.push_str(std::str::from_utf8(&body).unwrap());
    }
    data
}

fn server(replies: Vec<String>) -> (Url, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!(
        "http://{}/test.json",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let serve = thread::spawn(move || {
        replies
            .into_iter()
            .map(|response| {
                let (mut socket, _) = listener.accept().unwrap();
                let message = request(&socket);
                socket.write_all(response.as_bytes()).unwrap();
                message
            })
            .collect()
    });
    (url, serve)
}

fn reply(code: u16, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {code} Test\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

fn user(name: &str) -> Credentials {
    Credentials {
        user: Zeroizing::new(name.into()),
        password: Zeroizing::new("pass".into()),
    }
}

#[test]
fn endpoint_and_credential_names_are_bound_to_https_origin() {
    let first = credential_target("https://Dav.Example:443/files/关注.json").unwrap();
    assert_eq!(first, "simple_live_desktop/WebDAV/https://dav.example");
    assert_eq!(
        first,
        credential_target("https://dav.example/second.json").unwrap()
    );
    assert_ne!(
        first,
        credential_target("https://dav.example:8443/files/a.json").unwrap()
    );
    for url in [
        "http://127.0.0.1/f.json",
        "file:///f.json",
        "https://user:pass@dav.example/a",
        "https://@dav.example/a",
        "https://dav.example/a?token",
        "https://dav.example/a#",
        "https://dav.example\\@attacker.example/a",
        "https:////dav.example/a",
        "https://dav.example/\r\nsecret",
        "https://dav.example/folder/",
    ] {
        assert_eq!(credential_target(url), Err(Error::InvalidAddress));
    }
}

#[test]
fn windows_password_decodes_unicode_without_loss() {
    let mut raw: Vec<_> = "a口令🦀"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert_eq!(decode_password(&raw).unwrap().as_str(), "a口令🦀");
    raw.extend_from_slice(&[0, 0]);
    assert_eq!(decode_password(&raw).unwrap().as_str(), "a口令🦀");
    for invalid in [&[][..], &[1], &[0, 216], &[0, 0, 65, 0], &[10, 0]] {
        assert_eq!(decode_password(invalid), Err(Error::Credential));
    }
}

#[test]
fn keychain_requires_the_exact_service_and_valid_account_before_reading() {
    let service = "simple_live_desktop/WebDAV/https://dav.example";
    let attrs = |user: &str| {
        std::collections::HashMap::from([
            ("svce".into(), service.into()),
            ("acct".into(), user.into()),
        ])
    };
    let item = keychain_entry(service, attrs("用户"), |account| {
        assert_eq!(account, "用户");
        Ok("口令:🦀".as_bytes().to_vec())
    })
    .unwrap();
    assert_eq!(item.password.as_str(), "口令:🦀");
    for user in ["", "a:b", "a\nb"] {
        assert!(keychain_entry(service, attrs(user), |_| unreachable!()).is_err());
    }
    assert!(keychain_entry("other", attrs("user"), |_| unreachable!()).is_err());
    for bad in [vec![], vec![0xff], b"pw\0".to_vec()] {
        assert!(keychain_entry(service, attrs("user"), |_| Ok(bad)).is_err());
    }
}

#[test]
fn secret_service_attributes_bind_one_account_to_its_https_origin() {
    let service = credential_target("https://dav.example/files/backup.zip").unwrap();
    let attrs = |user: &str| {
        std::collections::HashMap::from([
            ("service".into(), service.clone()),
            ("username".into(), user.into()),
        ])
    };
    let user = secret_service_user(&service, attrs("用户")).unwrap();
    let auth = utf8_credentials(user, "口令:🦀".as_bytes()).unwrap();
    assert_eq!(auth.user.as_str(), "用户");
    assert_eq!(auth.password.as_str(), "口令:🦀");
    for user in ["", "user:name", "user\n"] {
        assert_eq!(
            secret_service_user(&service, attrs(user)),
            Err(Error::Credential)
        );
    }
    assert!(secret_service_user("other", attrs("用户")).is_err());
    let mut missing = attrs("用户");
    missing.remove("username");
    assert!(secret_service_user(&service, missing).is_err());
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "仅用 sh tools/check-linux-keyring.sh 在隔离的 Secret Service 中运行"]
fn isolated_linux_keyring_webdav() {
    use std::process::{Command, Stdio};
    let dir =
        std::env::var("SIMPLE_LIVE_TEST_KEYRING").expect("请运行 tools/check-linux-keyring.sh");
    assert!(dir.contains("/live-keyring."));
    assert_eq!(std::env::var("HOME").unwrap(), dir);
    assert_eq!(
        std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap(),
        format!("unix:path={dir}/bus")
    );

    let url = endpoint("https://dav.example/backup.zip").unwrap();
    let service = target(&url);
    // 通过实际桌面工具创建条目，密码仅经标准输入传给工具。
    let update = |user: &str, password: Option<&str>| {
        let mut command = Command::new("secret-tool");
        if password.is_some() {
            command.args(["store", "--label=Simple Live WebDAV"]);
        } else {
            command.arg("clear");
        }
        let mut child = command
            .args(["service", &service, "username", user])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        if let Some(value) = password {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(value.as_bytes())
                .unwrap();
        }
        assert!(child.wait().unwrap().success());
    };
    let read = || secret_service_credentials(&url);
    assert!(matches!(read(), Err(Error::Credential)));
    update("用户", Some("fixture"));
    update("用户", Some("口令:🦀"));
    let auth = read().unwrap();
    assert!(auth.user.as_str() == "用户" && auth.password.as_str() == "口令:🦀");
    let other = endpoint("https://dav.example:8443/backup.zip").unwrap();
    assert!(matches!(
        secret_service_credentials(&other),
        Err(Error::Credential)
    ));
    update("另一账号", Some("fixture"));
    assert!(matches!(read(), Err(Error::Credential)));
    update("另一账号", None);
    assert!(read().is_ok());
    update("用户", None);
    assert!(matches!(read(), Err(Error::Credential)));
}

#[test]
fn missing_file_can_only_be_created_once() {
    let (url, worker) = server(vec![reply(404, "", ""), reply(201, "", "")]);
    let cancel = AtomicBool::new(false);
    let first = download(url, None, &cancel).unwrap();
    assert!(first.can_upload());
    assert!(first.bytes().is_none());
    first.upload(br#"{"v":1}"#.to_vec(), &cancel).unwrap();
    let requests = worker.join().unwrap();
    assert!(requests[0].starts_with("GET /test.json HTTP/1.1"));
    assert!(requests[1].starts_with("PUT /test.json HTTP/1.1"));
    assert!(
        requests
            .iter()
            .all(|r| !r.to_lowercase().contains("authorization:"))
    );
    assert!(
        requests[1]
            .to_lowercase()
            .contains("\r\nif-none-match: *\r\n")
    );
    assert!(requests[1].ends_with(r#"{"v":1}"#));
}

#[test]
fn dav_keyword_import_and_conditional_upload_only_exchange_words() {
    use simple_live_store::{List, Store};
    let folder = tempfile::tempdir().unwrap();
    let mut db = Store::open(folder.path().join("local.db")).unwrap();
    db.save_player_settings(
        serde_json::json!({"keyword":"甲","volume":87}),
        &db.player_defaults().unwrap(),
    )
    .unwrap();
    let (url, worker) = server(vec![
        reply(200, "ETag: \"v1\"\r\n", r#"["乙","乙"]"#),
        reply(204, "", ""),
    ]);
    let cancel = AtomicBool::new(false);
    let dav = download(url, None, &cancel).unwrap();
    let list = List::Keywords;
    let preview = db.preview_list(dav.bytes().unwrap(), list).unwrap();
    assert_eq!(db.export_list(list).unwrap(), r#"["甲"]"#.as_bytes());
    assert_eq!(db.apply_exchange(preview, false).unwrap(), 1);
    dav.upload(db.export_list(list).unwrap(), &cancel).unwrap();
    let calls = worker.join().unwrap();
    assert!(calls[1].to_lowercase().contains("\r\nif-match: \"v1\"\r\n"));
    assert_eq!(calls[1].split_once("\r\n\r\n").unwrap().1, r#"["甲","乙"]"#);
    assert_eq!(db.undo_exchange().unwrap(), 1);
    assert_eq!(db.export_list(list).unwrap(), r#"["甲"]"#.as_bytes());
}

#[test]
fn dav_syncvm_room_lists_preview_conflicts_round_trip_and_undo() {
    use serde_json::{Value, json};
    use simple_live_store::{Room, Store};
    let folder = tempfile::tempdir().unwrap();
    let mut db = Store::open(folder.path().join("local.db")).unwrap();
    let old = Room {
        site: "huya".into(),
        id: "007".into(),
        anchor: "原昵称".into(),
        ..Default::default()
    };
    db.set_favorite(&old, true).unwrap();
    db.record_watch(&old).unwrap();
    let favorites = db.favorites(0, 10).unwrap();
    let history = db.history_entries(0, 10).unwrap();
    let cancel = AtomicBool::new(false);
    for (list, date) in [(List::Favorites, "addTime"), (List::History, "updateTime")] {
        let mut items = json!([
            {"siteId":"huya","id":"huya_007","roomId":"007","userName":"更新","face":null},
            {"siteId":"douyu","id":"douyu_007","roomId":"007","userName":"新增","face":""}
        ]);
        items[0][date] = "2026-12-31 20:00:00.12".into();
        items[1][date] = "2024-02-29 12:34:56.2".into();
        let (url, worker) = server(vec![
            reply(200, "ETag: \"v1\"\r\n", &format!("\u{feff}{items}")),
            reply(204, "", ""),
        ]);
        let dav = download(url, None, &cancel).unwrap();
        let bytes = dav.bytes().unwrap();
        assert_eq!(list_len(bytes, list), Some(2));
        let preview = db.preview_list(bytes, list).unwrap();
        assert_eq!(
            (preview.added, preview.conflicts, preview.skipped),
            (1, 1, 0)
        );
        assert_eq!(db.favorites(0, 10).unwrap(), favorites);
        assert_eq!(db.history_entries(0, 10).unwrap(), history);
        assert_eq!(db.apply_exchange(preview, true).unwrap(), 2);
        dav.upload(db.export_list(list).unwrap(), &cancel).unwrap();
        let calls = worker.join().unwrap();
        let (headers, payload) = calls[1].split_once("\r\n\r\n").unwrap();
        assert!(headers.starts_with("PUT /test.json HTTP/1.1"));
        assert!(
            headers
                .to_ascii_lowercase()
                .contains("\r\nif-match: \"v1\"")
        );
        assert_eq!(list_len(payload.as_bytes(), list), Some(2));
        let sent: Vec<Value> = serde_json::from_str(payload).unwrap();
        for expected in items.as_array().unwrap() {
            let row = sent.iter().find(|row| row["id"] == expected["id"]).unwrap();
            assert_eq!(row["roomId"], "007");
            assert_eq!(row["userName"], expected["userName"]);
            if list == List::History {
                assert_eq!(row[date], expected[date]);
            }
        }
        assert_eq!(db.undo_exchange().unwrap(), 2);
        assert_eq!(db.favorites(0, 10).unwrap(), favorites);
        assert_eq!(db.history_entries(0, 10).unwrap(), history);
    }
}

#[test]
fn version_conflict_needs_new_preview_before_replace() {
    let (url, worker) = server(vec![
        reply(200, "ETag: \"R1\"\r\n", "[1]"),
        reply(412, "", "private-data"),
        reply(200, "ETag: \"R2\"\r\n", "[2]"),
        reply(204, "", ""),
    ]);
    let cancel = AtomicBool::new(false);
    let first = download(url.clone(), Some(user("user")), &cancel).unwrap();
    assert_eq!(first.bytes().unwrap(), b"[1]");
    assert_eq!(format!("{first:?}"), "Preview([redacted])");
    let err = first
        .upload_with(b"[]".to_vec(), &cancel, |_| Ok(user("user")))
        .unwrap_err();
    assert_eq!(err, Error::Conflict);
    assert!(!format!("{err:?} {err}").contains("private-data"));
    let second = download(url.clone(), Some(user("user")), &cancel).unwrap();
    assert_eq!(second.bytes().unwrap(), b"[2]");
    second
        .upload_with(b"[3]".to_vec(), &cancel, |to| {
            assert_eq!(to, &url);
            Ok(user("user"))
        })
        .unwrap();
    let requests = worker.join().unwrap();
    assert!(requests.iter().all(|r| r.contains("Basic dXNlcjpwYXNz")));
    assert!(requests[1].contains("if-match: \"R1\"\r\n"));
    assert!(requests[3].contains("if-match: \"R2\"\r\n"));
}

#[test]
fn changed_account_cannot_apply_old_preview() {
    let (url, worker) = server(vec![reply(200, "ETag: \"one\"\r\n", "[]")]);
    let cancel = AtomicBool::new(false);
    let doc = download(url, Some(user("first")), &cancel).unwrap();
    worker.join().unwrap();
    assert_eq!(
        doc.upload_with(b"[]".to_vec(), &cancel, |_| Ok(user("second"))),
        Err(Error::Credential)
    );
}

#[test]
fn weak_missing_and_ambiguous_tags_are_read_only() {
    let headers = [
        "",
        "ETag: W/\"1\"\r\n",
        "ETag: *\r\n",
        "ETag: \"one\", \"two\"\r\n",
        "ETag: \"one\"\r\nETag: \"two\"\r\n",
    ];
    let (url, worker) = server(headers.iter().map(|h| reply(200, h, "[]")).collect());
    let cancel = AtomicBool::new(false);
    for _ in headers {
        let doc = download(url.clone(), None, &cancel).unwrap();
        assert_eq!(doc.bytes().unwrap(), b"[]");
        assert!(!doc.can_upload());
        assert_eq!(
            doc.upload(b"[]".to_vec(), &cancel),
            Err(Error::NoStrongEtag)
        );
    }
    assert_eq!(worker.join().unwrap().len(), headers.len());
}

#[test]
fn errors_never_follow_redirect_or_accept_bad_data() {
    let (url, worker) = server(vec![
        reply(307, "Location: /other\r\n", "not for logs"),
        reply(401, "", "unauthorized"),
        reply(504, "", ""),
        reply(200, "", "[] {}"),
        "HTTP/1.1 200 OK\r\nContent-Length: 8388609\r\n\r\n".into(),
    ]);
    let cancel = AtomicBool::new(false);
    for error in [
        Error::Redirect,
        Error::Unauthorized,
        Error::Timeout,
        Error::InvalidJson,
        Error::TooLarge,
    ] {
        assert_eq!(download(url.clone(), None, &cancel).unwrap_err(), error);
    }
    assert!(
        worker
            .join()
            .unwrap()
            .iter()
            .all(|r| r.starts_with("GET /test.json "))
    );
    assert_eq!(validate(&vec![0; LIMIT + 1]), Err(Error::TooLarge));
    assert_eq!(validate(&[b'"', 255, b'"']), Err(Error::InvalidJson));
}

#[test]
fn cancel_while_waiting_for_headers() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!(
        "http://{}/test.json",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let cancel = AtomicBool::new(false);
    thread::scope(|scope| {
        let client = scope.spawn(|| download(url, None, &cancel));
        let (socket, _) = listener.accept().unwrap();
        request(&socket);
        let start = Instant::now();
        cancel.store(true, Ordering::Release);
        assert_eq!(client.join().unwrap().unwrap_err(), Error::Cancelled);
        assert!(start.elapsed() < Duration::from_secs(2));
    });
}

#[test]
fn flutter_paths_keep_the_configured_root_and_credential_scope() {
    for base in [
        "https://dav.example/dav",
        "https://dav.example/dav/",
        "https://dav.example/dav/simple_live_app/",
        "https://dav.example/dav/simple_live_app/backup.zip",
    ] {
        let url = address(base).unwrap();
        assert_eq!(url, "https://dav.example/dav/simple_live_app/backup.zip");
        assert_eq!(
            credential_target(&url).unwrap(),
            "simple_live_desktop/WebDAV/https://dav.example"
        );
    }
    for url in [
        "https://dav.example/favorite.json",
        "https://dav.example/folder/archive.zip",
    ] {
        assert_eq!(address(url).as_deref(), Ok(url));
    }
    for raw in [
        "https://",
        "https:////dav.example",
        "https://user@dav.example",
        "http://dav.example/path",
        "https://dav.example/p?auth=bad",
        "https://dav.example/p#fragment",
        "https://dav.example\\bad",
    ] {
        assert_eq!(address(raw), Err(Error::InvalidAddress));
    }
}

#[test]
fn zip_creation_requires_preview_then_conditional_put_and_creates_flutter_directory() {
    let cancel = AtomicBool::new(false);
    let (mut url, log) = server(vec![
        reply(404, "", ""),
        reply(201, "", ""),
        reply(201, "", ""),
    ]);
    url.set_path("/dav/simple_live_app/backup.zip");
    let doc = download(url, None, &cancel).unwrap();
    assert!(doc.can_upload() && doc.bytes().is_none());
    let zip = Backup {
        keywords: Some(br#"["sample"]"#.to_vec()),
        ..Default::default()
    }
    .encode()
    .unwrap();
    doc.upload(zip, &cancel).unwrap();
    let requests = log.join().unwrap();
    assert!(requests[0].starts_with("GET /dav/simple_live_app/backup.zip "));
    assert!(requests[1].starts_with("MKCOL /dav/simple_live_app/ "));
    assert!(requests[2].starts_with("PUT /dav/simple_live_app/backup.zip "));
    assert!(
        requests[2]
            .to_ascii_lowercase()
            .contains("content-type: application/zip")
    );
    assert!(
        requests[2]
            .to_ascii_lowercase()
            .contains("if-none-match: *")
    );
    assert!(requests[2].ends_with("[zip]"));
}

#[test]
fn downloads_a_binary_flutter_backup_and_never_overwrites_after_etag_changed() {
    let data = Backup {
        history: Some(b"[]".to_vec()),
        ..Default::default()
    }
    .encode()
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!(
        "http://{}/simple_live_app/backup.zip",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let bytes = data.clone();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        assert!(request(&stream).starts_with("GET "));
        write!(stream,"HTTP/1.1 200 OK\r\nETag: \"backup-1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",bytes.len()).unwrap();
        stream.write_all(&bytes).unwrap();
        drop(stream);
        let (mut stream, _) = listener.accept().unwrap();
        let req = request(&stream);
        assert!(req.starts_with("PUT "));
        assert!(req.to_ascii_lowercase().contains("if-match: \"backup-1\""));
        stream.write_all(reply(412, "", "").as_bytes()).unwrap();
    });
    let cancel = AtomicBool::new(false);
    let doc = download(url, None, &cancel).unwrap();
    assert_eq!(doc.bytes(), Some(data.as_slice()));
    assert_eq!(doc.upload(data, &cancel), Err(Error::Conflict));
    handle.join().unwrap();
}
