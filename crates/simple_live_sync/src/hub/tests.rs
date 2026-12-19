use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

type Server = WebSocketStream<TcpStream>;
const ROOM: &str = "TEST17";
const FAVORITE: &str = r#"[{"siteId":"huya","id":"huya_001","roomId":"001","userName":"甲","face":"","addTime":"2026-12-17 13:14:15.12"}]"#;
const HISTORY: &str = r#"[{"siteId":"douyu","id":"douyu_1","roomId":"1","userName":"乙","face":"","updateTime":"2026-11-07T03:04:05.678Z"}]"#;

#[test]
fn validate_address_and_negotiate_without_contacting_any_server() {
    for invalid in [
        "http://example.invalid/sync",
        "http://localhost/sync",
        "https://a:b@example.invalid",
        "https://@example.invalid/",
        "https://example.invalid#",
        "https://example.invalid?a",
        "wss://example.invalid",
        "https:///x",
        "https://x\\y",
    ] {
        assert!(endpoint(invalid).is_err());
    }
    assert!(room_code("a \nb").is_err());
    let base = endpoint("https://sync.invalid/hub").unwrap();
    let mut hello = json!({"connectionId":"old","negotiateVersion":1,"connectionToken":"a+/=",
        "availableTransports":[{"transport":"WebSockets","transferFormats":["Text"]}]});
    let ws = websocket_url(base.clone(), &hello).unwrap();
    assert!(ws.scheme() == "wss" && ws.query_pairs().next().unwrap().1 == "a+/=");
    hello["negotiateVersion"] = 0.into();
    assert!(websocket_url(base.clone(), &hello).unwrap().query() == Some("id=old"));
    hello["url"] = "https://redirect.invalid".into();
    assert!(websocket_url(base, &hello).is_err());
}

#[test]
fn roster_keeps_only_scoped_aliases_and_known_application_metadata() {
    let mask = PeerMask::new(&json!({"connectionId": "local-id", "connectionToken": "transport"}));
    let peers = json!([[
        {"ConnectionId": "local-id", "ShortId": "private", "App": "AllLive Rust", "Version":"1.2.3", "IsCreator":true},
        {"connectionId": "transport", "shortId": "private", "app":"unknown", "version":"1.2.3", "isCurrentUser":true},
        {"app":"Simple Live", "version":"1.2.3\nprivate"},
        {"app":"聚合直播", "version":"127.0.0.1"},
        {"app":"simple_live_desktop"},
        {"app":"AllLive"},
    ]]);
    let list = mask.participants(&peers).unwrap();
    assert_eq!(list.len(), 6);
    assert_eq!(list[0].app, "AllLive Rust");
    assert_eq!(list[4].app, "simple_live_desktop");
    assert_eq!(list[5].app, "聚合直播");
    assert!(list[0].is_current && list[0].is_creator);
    assert!(list[0].short_id.len() == 8 && list[0].short_id.bytes().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(list[0].version.as_deref(), Some("1.2.3"));
    assert_eq!(list[1].app, "其他设备");
    assert!(
        list[1..]
            .iter()
            .all(|p| !p.is_current && p.version.is_none())
    );
    assert_eq!(
        list[0].short_id,
        mask.participants(&peers).unwrap()[0].short_id
    );
    assert!(mask.participants(&json!([vec![json!({}); 129]])).is_err());
    assert!(mask.participants(&json!([[1]])).is_err());
}

#[test]
fn shield_words_are_typed_and_cannot_carry_account_objects() {
    assert_eq!(
        content(br#"["a","  a ","b"]"#, List::Keywords).unwrap(),
        r#"["a","b"]"#
    );
    for invalid in [r#"{"cookie":"no"}"#, "[]", r#"[""]"#, FAVORITE, HISTORY] {
        assert!(content(invalid.as_bytes(), List::Keywords).is_err());
    }
    for list in [List::History, List::Favorites] {
        assert!(content(br#"["word"]"#, list).is_err());
    }
}

#[test]
fn allow_only_exchange_fields_and_never_queue_credentials() {
    assert!(decode(br#"["a,\"[",{"t":"ok"}]"#, 3).is_ok());
    assert!(decode(br#"[0,0,0,0]"#, 3).is_err());
    assert!(content(HISTORY.as_bytes(), List::Favorites).is_err());
    assert!(content(&vec![0; DATA_LIMIT + 1], List::History).is_err());
    assert!(content(b"[]", List::Favorites).is_err());
    let mut data: Value = serde_json::from_str(FAVORITE).unwrap();
    data[0]["face"] = "https://images.invalid/a.png?q=1#x".into();
    let cleaned = content(data.to_string().as_bytes(), List::Favorites).unwrap();
    assert!(!cleaned.contains('?') && !cleaned.contains('#'));
    data[0]["cookie"] = "not-a-real-account".into();
    assert!(content(data.to_string().as_bytes(), List::Favorites).is_err());
    let (tx, rx) = mpsc::sync_channel(1);
    let mut feed = Feed { tx, revision: 0 };
    let mut users = 1;
    notification(
        &json!({"target":"onBiliAccountReceived","arguments":[true,"ignored"]}),
        &PeerMask::default(),
        &mut users,
        &mut feed,
    )
    .unwrap();
    assert!(rx.try_recv().is_err());
    feed.emit(Event::Users(1)).unwrap();
    assert!(feed.emit(Event::Users(2)).is_err());
}

async fn server(room: Option<&str>) -> (Hub, TcpListener, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/sync", listener.local_addr().unwrap());
    let hub = Hub::connect(&endpoint, room).unwrap();
    let (mut stream, _) = listener.accept().await.unwrap();
    let mut http = Vec::new();
    while !http.ends_with(b"\r\n\r\n") {
        assert!(http.len() < 8192);
        http.push(stream.read_u8().await.unwrap());
    }
    assert!(http.starts_with(b"POST /sync/negotiate?negotiateVersion=1 HTTP/1.1\r\n"));
    (hub, listener, stream)
}

async fn receive(ws: &mut Server) -> Value {
    let text = ws.next().await.unwrap().unwrap().into_text().unwrap();
    serde_json::from_str(text.strip_suffix(RS).unwrap()).unwrap()
}

async fn call(ws: &mut Server) -> Value {
    loop {
        let row = receive(ws).await;
        if row["type"] != 6 {
            return row;
        }
    }
}

async fn send(ws: &mut Server, text: String) {
    ws.send(Message::Text(text.into())).await.unwrap();
}

async fn barrier(ws: &mut Server) {
    ws.send(Message::Ping(b"barrier".as_slice().into()))
        .await
        .unwrap();
    loop {
        let frame = ws.next().await.unwrap().unwrap();
        if matches!(&frame, Message::Pong(b) if b.as_ref()==b"barrier") {
            return;
        }
        assert!(
            frame
                .into_text()
                .is_ok_and(|s| s.as_str() == "{\"type\":6}\u{1e}")
        );
    }
}

async fn event(hub: &mut Hub) -> Event {
    loop {
        if let Some(event) = hub.poll() {
            return event;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

async fn upgrade(room: Option<&str>) -> (Hub, TcpListener, TcpStream) {
    let (hub, listener, mut stream) = server(room).await;
    let reply = json!({"negotiateVersion":1,"connectionId":"test","connectionToken":"transport",
        "availableTransports":[{"transport":"WebSockets","transferFormats":["Text"]}]})
    .to_string();
    let headers = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        reply.len()
    );
    stream.write_all(headers.as_bytes()).await.unwrap();
    stream.write_all(reply.as_bytes()).await.unwrap();
    drop(stream);
    let (stream, _) = listener.accept().await.unwrap();
    (hub, listener, stream)
}

async fn entering(room: Option<&str>) -> (Hub, Server, Value, String) {
    let (hub, _listener, stream) = upgrade(room).await;
    let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
    let hello = receive(&mut ws).await;
    assert!(hello == json!({"protocol":"json","version":1}));
    send(&mut ws, format!("{{}}{RS}{{\"type\":6}}{RS}")).await;
    let cmd = call(&mut ws).await;
    assert!(cmd["type"] == 1 && cmd["invocationId"] == "1");
    let mut args = json!([
        "simple_live_desktop",
        std::env::consts::OS,
        env!("CARGO_PKG_VERSION")
    ]);
    let response = if room.is_some() {
        assert!(cmd["target"] == "JoinRoom");
        args.as_array_mut().unwrap().insert(0, ROOM.into());
        json!({"IsSuccess":true,"Data":1})
    } else {
        assert!(cmd["target"] == "CreateRoom");
        json!({"isSuccess":true,"data":ROOM})
    };
    assert!(cmd["arguments"] == args);
    let users = json!({"type":1,"target":"onUserUpdated","arguments":[[
        {"connectionId":"test", "app":"AllLive Rust"}, {"app":"Simple Live"}
    ]]});
    let accepted = json!({"type":3,"invocationId":"1","result":response}).to_string();
    (hub, ws, users, accepted)
}

async fn open(room: Option<&str>) -> (Hub, Server) {
    let (mut hub, mut ws, users, accepted) = entering(room).await;
    // 先收到用户更新，后收到合在同一帧且跨帧分割的入房确认。
    send(&mut ws, format!("{users}{RS}{}", &accepted[..8])).await;
    send(&mut ws, format!("{}{RS}", &accepted[8..])).await;
    assert!(
        matches!(event(&mut hub).await,Event::Connected{room_id,creator}
        if room_id==ROOM && creator==room.is_none())
    );
    assert!(hub.participants().is_empty());
    assert!(matches!(event(&mut hub).await, Event::Users(2)));
    assert_eq!(hub.participants().len(), 2);
    assert!(hub.participants()[0].is_current);
    assert!(!hub.participants()[1].is_current);
    assert_eq!(hub.participants()[1].app, "Simple Live");
    (hub, ws)
}

#[tokio::test]
async fn early_pushes_wait_for_join_and_keep_order_without_forwarding_accounts() {
    timeout(Duration::from_secs(3), async {
        let (mut hub, mut ws, users, accepted) = entering(Some("test17")).await;
        let account =
            json!({"type":1,"target":"onBiliAccountReceived","arguments":[true,"ignored"]});
        let favorite = json!({"type":1,"target":"onFavoriteReceived","arguments":[false,FAVORITE]});
        let history = json!({"type":1,"target":"onHistoryReceived","arguments":[true,HISTORY]});
        let words = json!({"type":1,"target":"onShieldWordReceived","arguments":[true,"[\"甲\"]"]});
        send(
            &mut ws,
            format!("{users}{RS}{account}{RS}{favorite}{RS}{history}{RS}{words}{RS}"),
        )
        .await;
        // 等待接收端处理完前面的记录，不能靠短暂 sleep 推断尚未发生回调。
        ws.send(Message::Ping(vec![1].into())).await.unwrap();
        assert!(matches!(
            ws.next().await.unwrap().unwrap(),
            Message::Pong(_)
        ));
        assert!(hub.poll().is_none());
        send(&mut ws, format!("{accepted}{RS}")).await;
        assert!(matches!(
            event(&mut hub).await,
            Event::Connected { creator: false, .. }
        ));
        assert!(matches!(event(&mut hub).await, Event::Users(2)));
        for (expected, replace, payload) in [
            (List::Favorites, false, FAVORITE),
            (List::History, true, HISTORY),
            (List::Keywords, true, r#"["甲"]"#),
        ] {
            let Event::Incoming {
                list,
                overlay,
                data,
            } = event(&mut hub).await
            else {
                panic!("未按顺序转交首批同步数据");
            };
            assert_eq!((list, overlay), (expected, replace));
            assert_eq!(
                serde_json::from_slice::<Value>(&data).unwrap(),
                serde_json::from_str::<Value>(payload).unwrap()
            );
        }
        assert!(hub.poll().is_none());
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn rejected_or_overloaded_join_does_not_expose_any_previews() {
    timeout(Duration::from_secs(3), async {
        let favorite = json!({"type":1,"target":"onFavoriteReceived","arguments":[true,FAVORITE]});
        let rejected = json!({"type":3,"invocationId":"1","result":{"isSuccess":false}});
        let destroyed = json!({"type":1,"target":"onRoomDestroyed","arguments":[ROOM]});
        for (count, reply, reason) in [
            (1, rejected.to_string(), "创建或加入同步房间失败"),
            (1, destroyed.to_string(), "同步房间已关闭"),
            (EARLY_LIMIT + 1, String::new(), BACKLOG),
        ] {
            let (mut hub, mut ws, users, _) = entering(Some("test17")).await;
            let pushes = format!("{favorite}{RS}").repeat(count);
            send(&mut ws, format!("{users}{RS}{pushes}{reply}{RS}")).await;
            assert!(matches!(event(&mut hub).await, Event::Closed(error) if error == reason));
            assert!(hub.participants().is_empty() && hub.poll().is_none());
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn invalid_uwp_history_never_gets_sent_or_offered_for_replacement() {
    timeout(Duration::from_secs(3), async {
        let (mut hub, mut ws) = open(None).await;
        let malformed = HISTORY.replace("2026-11-07", "2026-02-29");
        assert_eq!(
            crate::webdav::list_len(malformed.as_bytes(), List::History),
            None
        );
        let notice = json!({"type":1, "target":"onHistoryReceived", "arguments":[true,malformed]});
        send(&mut ws, format!("{notice}{RS}")).await;
        assert!(matches!(event(&mut hub).await, Event::Failed(INVALID_DATA)));
        hub.send(List::History, true, malformed.into_bytes())
            .unwrap();
        assert!(matches!(event(&mut hub).await, Event::Failed(INVALID_DATA)));
        hub.send(List::History, false, HISTORY.as_bytes().to_vec())
            .unwrap();
        let sent = call(&mut ws).await;
        assert!(sent["invocationId"] == "2" && sent["arguments"][1] == false);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn loopback_send_receive_three_uwp_formats_and_heartbeat() {
    timeout(Duration::from_secs(3), async {
        let (mut hub, mut ws) = open(None).await;
        assert!(receive(&mut ws).await["type"] == 6);
        for (list, method, target, payload) in [
            (
                List::Favorites,
                "SendFavorite",
                "onFavoriteReceived",
                FAVORITE,
            ),
            (List::History, "SendHistory", "onHistoryReceived", HISTORY),
            (
                List::Keywords,
                "SendShieldWord",
                "onShieldWordReceived",
                r#"["屏蔽词", "abc"]"#,
            ),
        ] {
            hub.send(list, false, payload.as_bytes().to_vec()).unwrap();
            let cmd = call(&mut ws).await;
            assert!(
                cmd["target"] == method
                    && cmd["arguments"][0] == ROOM
                    && cmd["arguments"][1] == false
            );
            let data: Value = serde_json::from_str(cmd["arguments"][2].as_str().unwrap()).unwrap();
            assert!(data == serde_json::from_str::<Value>(payload).unwrap());
            let confirmed = json!({"type":3,"invocationId":cmd["invocationId"],
                "result":{"isSuccess":true,"data":1}});
            let notice = json!({"type":1,"target":target,"arguments":[true,payload]});
            send(&mut ws, format!("{confirmed}{RS}{notice}{RS}")).await;
            assert!(matches!(event(&mut hub).await, Event::Sent{list:h} if h==list));
            assert!(
                matches!(event(&mut hub).await, Event::Incoming{list:h,overlay:true,data:d}
                if h==list && serde_json::from_slice::<Value>(&d).unwrap()==data)
            );
        }
        let destroyed = json!({"type":1,"target":"onRoomDestroyed","arguments":[ROOM]});
        send(&mut ws, format!("{destroyed}{RS}")).await;
        assert!(matches!(
            event(&mut hub).await,
            Event::Closed("同步房间已关闭")
        ));
        assert!(hub.poll().is_none());
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn shield_words_round_trip_requires_local_consent_and_supports_undo() {
    use simple_live_store::Store;
    let folder = tempfile::tempdir().unwrap();
    let from = Store::open(folder.path().join("from.db")).unwrap();
    let mut to = Store::open(folder.path().join("to.db")).unwrap();
    let words = List::Keywords;
    from.save_player_settings(
        json!({"keywords":["甲","beta"],"volume":4}),
        &from.player_defaults().unwrap(),
    )
    .unwrap();
    to.save_player_settings(
        json!({"keywords":["乙"],"volume":12}),
        &to.player_defaults().unwrap(),
    )
    .unwrap();
    timeout(Duration::from_secs(3), async {
        let (mut hub, mut ws) = open(None).await;
        hub.send(words, false, from.export_list(words).unwrap())
            .unwrap();
        let packet = call(&mut ws).await;
        assert_eq!(packet["target"], "SendShieldWord");
        let payload = &packet["arguments"][2];
        assert_eq!(payload, r#"["甲","beta"]"#);
        let notice = json!({"type":1,"target":"onShieldWordReceived","arguments":[true,payload]});
        send(&mut ws, format!("{notice}{RS}")).await;
        let Event::Incoming {
            list,
            overlay: true,
            data,
        } = event(&mut hub).await
        else {
            panic!("missing shield words");
        };
        assert_eq!(list, words);
        let original = to.export_list(words).unwrap();
        let preview = to.preview_list(&data, list).unwrap();
        assert_eq!(to.export_list(words).unwrap(), original);
        assert_eq!(to.apply_exchange(preview, false).unwrap(), 2);
        assert_eq!(
            to.export_list(words).unwrap(),
            r#"["乙","甲","beta"]"#.as_bytes()
        );
        assert_eq!(to.undo_exchange().unwrap(), 2);
        assert_eq!(to.export_list(words).unwrap(), original);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn oversized_outbound_does_not_split_close_or_limit_incoming() {
    timeout(Duration::from_secs(3), async {
        let (mut hub, mut ws) = open(None).await;
        let rows: Vec<_> = (0..300)
            .map(|n| {
                let mut row: Value = serde_json::from_str(HISTORY).unwrap();
                row[0]["roomId"] = n.to_string().into();
                row[0]["id"] = format!("douyu_{n}").into();
                row[0].take()
            })
            .collect();
        let data = serde_json::to_string(&rows).unwrap();
        assert!((INVOCATION_LIMIT + 1..DATA_LIMIT).contains(&data.len()));
        hub.send(List::History, true, data.as_bytes().to_vec())
            .unwrap();
        assert!(matches!(event(&mut hub).await, Event::Failed(OVERSIZE)));
        let notice = json!({"type":1,"target":"onHistoryReceived","arguments":[true,data]});
        send(&mut ws, format!("{notice}{RS}")).await;
        assert!(matches!(event(&mut hub).await, Event::Incoming{
            list:List::History,overlay:true,data:received
        } if data.as_bytes() == received));
        hub.send(List::Favorites, false, FAVORITE.as_bytes().to_vec())
            .unwrap();
        let sent = call(&mut ws).await;
        assert!(sent["invocationId"] == "2" && sent["target"] == "SendFavorite");
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn loopback_partial_roster_blocks_stale_transfer_but_not_heartbeat_or_cancel() {
    timeout(Duration::from_secs(3), async {
        let (mut hub, mut ws) = open(None).await;
        let update = json!({"type":1, "target":"onUserUpdated", "arguments":[[
            {"connectionId":"test"}, {"connectionId":"other"}
        ]]})
        .to_string();
        // 最后一个字节和 RS 在下一帧。Pong 确保上一帧已被客户端读取。
        let prefix = update[..update.len() - 1].to_owned();
        send(&mut ws, prefix.clone()).await;
        barrier(&mut ws).await;
        hub.send(List::Favorites, true, FAVORITE.as_bytes().to_vec())
            .unwrap();
        for _ in 0..2 {
            assert!(receive(&mut ws).await["type"] == 6, "成员未确认即已发出");
        }
        send(&mut ws, format!("}}{RS}")).await;
        assert!(matches!(event(&mut hub).await, Event::Users(2)));
        assert!(matches!(
            event(&mut hub).await,
            Event::Failed(MEMBERS_CHANGED)
        ));
        // 非成员更新的分段记录补全后，允许新的确认通过。
        send(&mut ws, r#"{"type":6}"#.into()).await;
        barrier(&mut ws).await;
        hub.send(List::History, false, HISTORY.as_bytes().to_vec())
            .unwrap();
        assert!(receive(&mut ws).await["type"] == 6);
        send(&mut ws, RS.to_string()).await;
        let sent = call(&mut ws).await;
        assert!(sent["invocationId"] == "2" && sent["target"] == "SendHistory");
        let ack = json!({"type":3,"invocationId":"2","result":{"isSuccess":true,"data":1}});
        send(&mut ws, format!("{ack}{RS}{prefix}")).await;
        assert!(matches!(
            event(&mut hub).await,
            Event::Sent {
                list: List::History
            }
        ));
        barrier(&mut ws).await;
        hub.send(List::Favorites, false, FAVORITE.as_bytes().to_vec())
            .unwrap();
        assert!(receive(&mut ws).await["type"] == 6);
        drop(hub);
        while let Some(Ok(frame)) = ws.next().await {
            assert!(
                frame
                    .into_text()
                    .is_ok_and(|s| s.as_str() == "{\"type\":6}\u{1e}")
            );
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn loopback_reject_unobserved_recipient_changes_even_at_same_count() {
    timeout(Duration::from_secs(3), async {
        let (mut hub, mut ws) = open(None).await;
        for count in [2, 3] {
            let clients = (1..=count)
                .map(|n| json!({"connectionId": format!("fixture-{n}")}))
                .collect::<Vec<_>>();
            let changed = json!({"type":1, "target":"onUserUpdated", "arguments":[clients]});
            send(&mut ws, format!("{changed}{RS}")).await;
            // Pong 保证接收线程已处理上一条成员变化，刻意不让 UI poll 该通知。
            barrier(&mut ws).await;
            hub.send(List::Favorites, false, FAVORITE.as_bytes().to_vec())
                .unwrap();
            assert!(matches!(event(&mut hub).await, Event::Users(n) if n == count));
            assert_eq!(hub.participants().len(), count);
            assert!(matches!(
                event(&mut hub).await,
                Event::Failed(MEMBERS_CHANGED)
            ));
        }
        // 读到新名单后重新操作，服务端接收的第一条业务调用必须是这次历史发送。
        hub.send(List::History, false, HISTORY.as_bytes().to_vec())
            .unwrap();
        let sent = call(&mut ws).await;
        assert!(sent["target"] == "SendHistory" && sent["invocationId"] == "2");
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn loopback_join_rejection_user_change_and_drop_close() {
    timeout(Duration::from_secs(3), async {
        let (mut hub, mut ws) = open(Some("test17")).await;
        hub.send(List::Favorites, false, FAVORITE.as_bytes().to_vec())
            .unwrap();
        let sent = call(&mut ws).await;
        let rejection =
            json!({"type":3,"invocationId":sent["invocationId"],"error":"remote message"});
        let users = json!({"type":1,"target":"onUserUpdated","arguments":[[{}]]});
        send(&mut ws, format!("{rejection}{RS}{users}{RS}")).await;
        assert!(matches!(
            event(&mut hub).await,
            Event::Failed("服务器拒绝本次同步")
        ));
        assert!(matches!(event(&mut hub).await, Event::Users(1)));
        hub.send(List::Favorites, false, FAVORITE.as_bytes().to_vec())
            .unwrap();
        assert!(matches!(
            event(&mut hub).await,
            Event::Failed("没有其他设备在线")
        ));
        drop(hub);
        while let Some(Ok(msg)) = ws.next().await {
            assert!(
                msg.into_text()
                    .is_ok_and(|s| s.as_str() == "{\"type\":6}\u{1e}")
            );
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn loopback_refuse_redirect_and_cancel_pending_http() {
    timeout(Duration::from_secs(3), async {
        let (mut hub, listener, mut stream) = server(None).await;
        assert!(
            hub.send(List::Favorites, false, FAVORITE.as_bytes().to_vec())
                .is_err()
        );
        redirect(&mut stream).await;
        assert!(matches!(event(&mut hub).await, Event::Closed(_)));
        assert!(
            timeout(Duration::from_millis(30), listener.accept())
                .await
                .is_err()
        );
        let (hub, _listener, mut stream) = server(None).await;
        drop(hub);
        let mut buf = [0; 10];
        assert!(matches!(stream.read(&mut buf).await, Ok(0) | Err(_)));
    })
    .await
    .unwrap();
}

async fn redirect(stream: &mut TcpStream) {
    let response = b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /unexpected\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
    stream.write_all(response).await.unwrap();
}

#[tokio::test]
async fn loopback_websocket_uses_negotiated_id_without_following_redirect() {
    timeout(Duration::from_secs(3), async {
        let (mut hub, listener, mut stream) = upgrade(None).await;
        let mut http = Vec::new();
        while !http.ends_with(b"\r\n\r\n") {
            assert!(http.len() < 8192);
            http.push(stream.read_u8().await.unwrap());
        }
        assert!(http.starts_with(b"GET /sync?id=transport HTTP/1.1\r\n"));
        redirect(&mut stream).await;
        assert!(matches!(event(&mut hub).await, Event::Closed(_)));
        assert!(
            timeout(Duration::from_millis(30), listener.accept())
                .await
                .is_err()
        );
    })
    .await
    .unwrap();
}
