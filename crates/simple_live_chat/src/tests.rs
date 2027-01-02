use super::{
    Chat, Error, Message, Placement, QUEUE, State,
    protocol::{Decoder, packet},
};
use flate2::{Compression, write::ZlibEncoder};
use serde_json::json;
use std::{
    io::Write,
    time::{Duration, Instant},
};

fn compress(body: &[u8]) -> Vec<u8> {
    let mut zlib = ZlibEncoder::new(Vec::new(), Compression::fast());
    zlib.write_all(body).unwrap();
    let mut bytes = packet(5, &zlib.finish().unwrap());
    bytes[7] = 2;
    bytes
}

fn auth() -> Vec<u8> {
    packet(8, br#"{"code":0}"#)
}

fn notification(body: serde_json::Value) -> Vec<u8> {
    let mut bytes = packet(5, body.to_string().as_bytes());
    bytes[7] = 0;
    bytes
}

#[cfg(target_env = "ohos")]
#[test]
fn douyu_requires_verified_host_transport_on_ohos() {
    assert!(matches!(Chat::douyu("0"), Err(Error::InvalidRoom)));
    assert!(matches!(Chat::douyu("7"), Err(Error::Unavailable)));
}

#[test]
fn authenticated_bili_registration_carries_uid_and_buvid() {
    let auth = super::protocol::Wire::Current.registration(99, 12345, "tok", "buv3");
    let body: serde_json::Value = serde_json::from_slice(&auth[16..]).unwrap();
    assert_eq!(body["uid"], 12345);
    assert_eq!(body["roomid"], 99);
    assert_eq!(body["buvid"], "buv3");
    assert_eq!(body["key"], "tok");
}

#[test]
fn anonymous_bili_frames_match_the_announced_format() {
    use super::protocol::Wire;
    for (wire, version, requested) in [(Wire::Current, 1_u16, 3), (Wire::Uwp, 0, 2)] {
        let auth = wire.registration(7, 0, "demo", "sample");
        let pulse = Decoder::new(wire).pulse();
        for (bytes, op) in [(&auth, 7_u32), (&pulse, 2)] {
            assert_eq!(&bytes[..4], &(bytes.len() as u32).to_be_bytes());
            assert_eq!(&bytes[4..6], &16_u16.to_be_bytes());
            assert_eq!(&bytes[6..8], &version.to_be_bytes());
            assert_eq!(&bytes[8..12], &op.to_be_bytes());
            assert_eq!(&bytes[12..16], &1_u32.to_be_bytes());
        }
        assert_eq!(pulse.len(), 16);
        let body: serde_json::Value = serde_json::from_slice(&auth[16..]).unwrap();
        assert_eq!(
            body,
            json!({
                "uid":0, "roomid":7, "protover":requested, "key":"demo",
                "platform":"web", "type":2, "buvid":"sample"
            })
        );
    }
}

#[test]
fn invalid_room_never_starts_a_request() {
    for room in [
        "",
        "0",
        "07",
        "-1",
        "+1",
        "x",
        "１２",
        "1&x",
        "18446744073709551616",
    ] {
        assert!(matches!(Chat::connect(room), Err(Error::InvalidRoom)));
    }
}

#[test]
fn blocking_receiver_can_be_cancelled_without_waiting_for_a_message() {
    let (chat, events, mut cancel) = Chat::channel();
    let (subscription, receiver) = chat.into_blocking();
    events.publish(Message::Popularity(7));
    assert_eq!(receiver.recv(), Ok(Message::Popularity(7)));
    assert_eq!(subscription.state(), State::Connecting);
    assert_eq!(subscription.dropped(), 0);
    drop(subscription);
    assert_eq!(
        cancel.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    );
    drop(events);
    assert!(receiver.recv().is_err());
}

#[test]
fn mobile_wake_coalesces_without_consuming_message_capacity() {
    let (chat, events, _cancel) = Chat::channel();
    events.publish(Message::Popularity(1));
    let (subscription, messages, wake) = chat.into_updates();
    assert_eq!(messages.try_recv(), Ok(Message::Popularity(1)));
    events.set_state(State::Reconnecting);
    assert_eq!(wake.try_recv(), Ok(()));
    assert_eq!(subscription.state(), State::Reconnecting);
    events.set_state(State::Reconnecting);
    assert!(wake.try_recv().is_err());
    events.set_state(State::Connected);
    for _ in 0..QUEUE + 2 {
        events.publish(Message::Popularity(2));
    }
    assert_eq!(wake.try_recv(), Ok(()));
    assert!(wake.try_recv().is_err());
    assert_eq!(subscription.state(), State::Connected);
    assert_eq!(subscription.dropped(), 2);
    assert_eq!(messages.try_iter().count(), QUEUE);
    drop(events);
    assert!(wake.recv().is_err());
}

#[test]
fn bounded_delivery_and_cancellation_are_room_local() {
    let (first, events, mut cancel) = Chat::channel();
    assert_eq!(first.state(), State::Connecting);
    events.state.send_replace(State::Connected);
    for _ in 0..QUEUE + 3 {
        events.publish(Message::Popularity(7));
    }
    assert_eq!(first.dropped(), 3);
    assert_eq!(first.state(), State::Connected);
    assert_eq!(first.try_recv(), Some(Message::Popularity(7)));
    drop(first);
    assert_eq!(
        cancel.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Closed)
    );
    let (next, _tx, _cancel) = Chat::channel();
    events.publish(Message::Popularity(9));
    assert_eq!(next.dropped(), 0);
    assert_eq!(next.try_recv(), None);
}

#[test]
fn bili_notifications_before_auth_are_ignored_without_losing_later_packets() {
    let stale = json!({"cmd":"DANMU_MSG","info":[[], "old", [0,"test"]]});
    let visible = json!({"cmd":"DANMU_MSG","info":[[], "new", [0,"test"]]});
    let batch = [
        notification(stale.clone()),
        compress(stale.to_string().as_bytes()),
        compress(&notification(stale)),
        auth(),
        notification(visible),
    ]
    .concat();
    let mut decoder = Decoder::default();
    let mut delivered = Vec::new();
    decoder.receive(&batch, |msg| delivered.push(msg)).unwrap();
    assert!(decoder.authenticated);
    assert!(matches!(delivered.as_slice(), [Message::Danmaku { text, .. }] if text == "new"));
}

#[test]
fn zlib_batch_preserves_message_order_and_sc_fields() {
    let chat = notification(json!({
        "cmd":"DANMU_MSG:4:0", "info":[[0,1,2,0x112233], " 甲\n乙 ", [0,"测试\u{202e}"]]
    }));
    let sc = notification(json!({
        "cmd":"SUPER_CHAT_MESSAGE", "data":{
            "id":"7", "message":"样本", "user_info":{"uname":"访客",
             "face":"http://i0.hdslb.com/bfs/face/0123456789abcdef0123456789abcdef01234567.jpg"}, "price":"30",
            "background_color":"#c0ffee", "background_bottom_color":"#AA0000",
            "start_time":1000, "end_time":1060
        }
    }));
    let missing = notification(json!({"cmd":"DANMU_MSG","info":[]}));
    let bytes = [auth(), compress(&[chat, missing, sc].concat())].concat();
    let mut decoder = Decoder::default();
    let mut messages = Vec::new();
    assert!(!decoder.receive(&bytes, |msg| messages.push(msg)).unwrap());
    assert_eq!(
        messages,
        [
            Message::Danmaku {
                emotes: Default::default(),
                placement: crate::Placement::Scroll,
                user: "测试".into(),
                text: "甲乙".into(),
                color: 0x112233
            },
            Message::SuperChat {
                id: Some(7),
                avatar: crate::NoticeAvatar::parse(
                    "https://i0.hdslb.com/bfs/face/0123456789abcdef0123456789abcdef01234567.jpg"
                ),
                user: "访客".into(),
                text: "样本".into(),
                price: 30,
                start_time: 1000,
                end_time: 1060,
                color: 0xc0ffee,
                bottom_color: 0xaa0000
            },
        ]
    );
    assert!(!format!("{messages:?}").contains("样本"));
    assert!(matches!(
        &messages[1],
        Message::SuperChat {
            avatar: Some(_),
            ..
        }
    ));
    assert!(!format!("{messages:?}").contains("hdslb"));
}

#[test]
fn control_delimited_notifications_keep_order_but_not_control_of_the_connection() {
    let mut decoder = Decoder::default();
    let controls = b"{\"code\":0}\0{\"code\":0}";
    assert_eq!(
        decoder.receive(&packet(8, controls), |_| unreachable!()),
        Err(Error::Protocol)
    );
    assert!(!decoder.authenticated);
    let first = json!({"cmd":"DANMU_MSG:2","info":[[], "A\nB", [0,"test"]]}).to_string();
    let second = json!({"cmd":"DANMU_MSG","info":[[], "C", [0,"test"]]});
    let batch = format!("{first}\0\0invalid\r\n{second}\u{1f}");
    let packets = [
        auth(),
        compress(&packet(5, batch.as_bytes())),
        compress(batch.as_bytes()),
        packet(5, serde_json::to_string_pretty(&second).unwrap().as_bytes()),
    ]
    .concat();
    let mut texts = Vec::new();
    assert!(
        !decoder
            .receive(&packets, |msg| match msg {
                Message::Danmaku { text, .. } => texts.push(text),
                _ => unreachable!(),
            })
            .unwrap()
    );
    assert_eq!(texts, ["AB", "C", "AB", "C", "C"]);
    let many = packet(5, &b"{}\0".repeat(2048));
    assert_eq!(
        decoder.receive(&compress(&many), |_| unreachable!()),
        Err(Error::Protocol)
    );
}

#[test]
fn control_delimited_pretty_bili_notifications_do_not_promote_nested_commands() {
    let mut decoder = Decoder::default();
    let real = json!({"cmd":"DANMU_MSG","info":[[], "visible", [0,"test"]]});
    let nested = json!({"cmd":"DANMU_MSG","info":[[], "nested", [0,"test"]]});
    let formatted = serde_json::to_string_pretty(&real).unwrap();
    let body = format!("{{\"cmd\":\"OTHER\",\"data\":\n{nested}\n}}\0{formatted}\n{real}\0");
    let mut texts = Vec::new();
    let mut collect = |message| {
        if let Message::Danmaku { text, .. } = message {
            texts.push(text);
        }
    };
    decoder.receive(&auth(), &mut collect).unwrap();
    decoder
        .receive(&packet(5, body.as_bytes()), &mut collect)
        .unwrap();
    decoder
        .receive(
            &compress(format!("\r\n{formatted}").as_bytes()),
            &mut collect,
        )
        .unwrap();
    assert_eq!(texts, ["visible", "visible", "visible"]);
}

#[test]
fn oversized_bili_notification_cannot_emit_a_nested_command_or_hide_the_next_record() {
    let mut decoder = Decoder::default();
    decoder.receive(&auth(), |_| unreachable!()).unwrap();
    let item = json!({"cmd":"DANMU_MSG","info":[[], "example", [0,"test"]]});
    let long = "x".repeat(65536);
    let body = format!("{{\"extra\":\"{long}\",\"data\":\n{item}\n}}\0{item}");
    let mut delivered = 0;
    decoder
        .receive(&packet(5, body.as_bytes()), |_| delivered += 1)
        .unwrap();
    assert_eq!(delivered, 1);
}

#[test]
fn brotli_heartbeat_and_invalid_authentication() {
    // 仅含本地构造的 packet(3, 73u32.to_be_bytes())，Brotli 质量 4。
    let mut packed = packet(
        5,
        &[
            27, 19, 0, 0, 132, 152, 113, 223, 5, 18, 76, 101, 33, 81, 0, 194, 153, 160, 8, 30,
        ],
    );
    packed[7] = 3;
    let mut decoder = Decoder::default();
    assert_eq!(
        decoder.receive(&packet(8, br#"{"code":-1}"#), |_| unreachable!()),
        Err(Error::Denied)
    );
    assert!(!decoder.authenticated);
    let bytes = [auth(), packed].concat();
    let mut received = None;
    assert!(decoder.receive(&bytes, |msg| received = Some(msg)).unwrap());
    assert_eq!(received, Some(Message::Popularity(73)));
}

#[test]
fn untrusted_frames_have_size_depth_count_and_text_bounds() {
    let mut decoder = Decoder::default();
    let mut extended = packet(3, &[0, 0, 0, 0, 0, 0, 0, 15]);
    extended[5] = 20;
    decoder.receive(&auth(), |_| unreachable!()).unwrap();
    assert!(
        decoder
            .receive(&extended, |msg| assert_eq!(msg, Message::Popularity(15)))
            .unwrap()
    );
    extended[5] = 25;
    let mut short_header = auth();
    short_header[5] = 0;
    let mut zero_size = auth();
    zero_size[..4].fill(0);
    for malformed in [
        vec![],
        vec![0; 15],
        zero_size,
        short_header,
        extended,
        auth()[..17].to_vec(),
        packet(12, &[]).repeat(2049),
        compress(&compress(&auth())),
        compress(&vec![0; 2 * 1024 * 1024 + 1]),
        vec![0; 1024 * 1024 + 1],
    ] {
        assert_eq!(
            decoder.receive(&malformed, |_| unreachable!()),
            Err(Error::Protocol)
        );
    }
    let long = notification(json!({
        "cmd":"DANMU_MSG","info":[[0,0,0,0],"字".repeat(1000),[0,"名".repeat(100)]]
    }));
    let mut received = None;
    decoder.receive(&long, |msg| received = Some(msg)).unwrap();
    assert_eq!(
        received,
        Some(Message::Danmaku {
            emotes: Default::default(),
            placement: crate::Placement::Scroll,
            user: "名".repeat(64),
            text: "字".repeat(256),
            color: 0xffffff
        })
    );
}

#[test]
#[ignore = "仅在获准后手动设置 SIMPLE_LIVE_DESKTOP_CHAT_TEST_ROOM 为公开规范房间号，测试匿名只读握手和首个心跳"]
fn online_guest_heartbeat() {
    let room =
        std::env::var("SIMPLE_LIVE_DESKTOP_CHAT_TEST_ROOM").expect("需要显式提供获准测试的房间号");
    let chat = Chat::connect(&room).unwrap();
    let end = Instant::now() + Duration::from_secs(14);
    while Instant::now() < end {
        if let State::Failed(e) = chat.state() {
            panic!("{e}");
        }
        if matches!(chat.try_recv(), Some(Message::Popularity(_))) {
            assert_eq!(chat.state(), State::Connected);
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("未确认匿名弹幕心跳，状态 {:?}", chat.state());
}

#[test]
#[ignore = "虎牙公开访客，默认使用推荐首间，可用 SIMPLE_LIVE_DESKTOP_HUYA_CHAT_TEST_ROOM 指定公开数字房间号"]
fn online_huya_guest_push() {
    guest_push(
        simple_live_sites::Huya,
        "SIMPLE_LIVE_DESKTOP_HUYA_CHAT_TEST_ROOM",
        Chat::huya,
    );
}

#[test]
#[ignore = "斗鱼公开访客，默认使用推荐首间，可用 SIMPLE_LIVE_DESKTOP_DOUYU_CHAT_TEST_ROOM 指定公开数字房间号"]
fn online_douyu_guest_push() {
    guest_push(
        simple_live_sites::Douyu,
        "SIMPLE_LIVE_DESKTOP_DOUYU_CHAT_TEST_ROOM",
        Chat::douyu,
    );
}

fn guest_push(
    site: impl simple_live_sites::LiveSite + 'static,
    room_var: &str,
    connect: fn(&str) -> Result<Chat, Error>,
) {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    let end = Instant::now() + Duration::from_secs(6);
    let room = std::env::var(room_var).unwrap_or_else(|_| {
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let result = site
                .recommend(1, &cancel)
                .map(|page| page.rooms.into_iter().next().map(|r| r.id));
            let _ = sender.send(result);
        });
        let result = receiver.recv_timeout(end.saturating_duration_since(Instant::now()));
        stop.store(true, Ordering::Release);
        result
            .expect("推荐超时")
            .expect("公开推荐请求失败")
            .expect("无推荐房间")
    });
    let chat = connect(&room).unwrap();
    let (mut normal, mut popularity, mut super_chat) = (0, 0, 0);
    while Instant::now() < end {
        if let State::Failed(e) = chat.state() {
            panic!("{e}");
        }
        match chat.try_recv() {
            Some(Message::Danmaku { .. }) => normal += 1,
            Some(Message::Popularity(_)) => popularity += 1,
            Some(Message::SuperChat { .. } | Message::Pinned(_)) => super_chat += 1,
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    let total = normal + popularity + super_chat;
    eprintln!("danmaku={normal} popularity={popularity} super_chat={super_chat} total={total}");
    assert!(total > 0, "未确认公开推送");
}

#[test]
fn live_message_position_uses_mode_not_font_size_or_cmd_suffix() {
    let mut decoder = Decoder::default();
    decoder.receive(&auth(), |_| unreachable!()).unwrap();
    for (mode, expected) in [
        (json!(1), Placement::Scroll),
        (json!(4), Placement::Bottom),
        (json!("5"), Placement::Top),
        (json!(null), Placement::Scroll),
        (json!(-1), Placement::Scroll),
        (json!(6), Placement::Scroll),
    ] {
        let payload = notification(json!({
            "cmd":"DANMU_MSG:5:4", "info":[[0,mode,4,0x55aaff], "位置", [0,"全角"]]
        }));
        let mut items = Vec::new();
        decoder
            .receive(&compress(&payload), |m| items.push(m))
            .unwrap();
        assert!(
            matches!(items.as_slice(), [Message::Danmaku{placement,color:0x55aaff,..}] if *placement==expected)
        );
    }
}
