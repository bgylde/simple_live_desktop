use super::*;
use crate::{Chat, douyu::fixture as server};
use tokio::net::TcpListener;
use tungstenite::protocol::{
    Role,
    frame::{
        Frame,
        coding::{Data, OpCode},
    },
};

#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", not(target_env = "ohos"))
))]
#[test]
fn native_tls_is_only_used_for_the_douyu_chat_endpoint() {
    use tokio_tungstenite::Connector;
    assert!(matches!(
        chat_tls("danmuproxy.douyu.com"),
        Ok(Connector::NativeTls(_))
    ));
    for host in [
        "danmuproxy.douyu.com.invalid",
        "broadcastlv.chat.bilibili.com",
    ] {
        assert!(matches!(chat_tls(host), Ok(Connector::Rustls(_))));
    }
}

async fn pair() -> (Socket, WebSocketStream<TcpStream>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (peer, _) = listener.accept().await.unwrap();
    let remote = WebSocketStream::from_raw_socket(peer, Role::Server, None).await;
    let ws = WebSocketStream::from_raw_socket(
        MaybeTlsStream::Plain(stream),
        Role::Client,
        Some(ws_config()),
    )
    .await;
    (ws, remote)
}

#[tokio::test(flavor = "current_thread")]
async fn login_before_delivery_batched_messages_pulse_and_cancel() {
    timeout(Duration::from_secs(2), async {
        let (mut ws, mut peer) = pair().await;
        let (chat, events, cancel) = Chat::channel();
        let task = tokio::spawn(until_cancelled(cancel, async move {
            open_douyu(&mut ws, 7, &events, &mut Recovery::default())
                .await
                .unwrap();
            events.state.send_replace(State::Connected);
            let err = push_loop(
                &mut ws,
                &events,
                &Push::Douyu(7),
                Duration::from_millis(100),
                Message::binary(douyu::heartbeat()),
                &mut Activity::new(),
                &mut Recovery::default(),
            )
            .await;
            panic!("提前结束 {err}");
        }));
        for request in douyu::registration(7) {
            assert_eq!(
                peer.next().await.unwrap().unwrap(),
                Message::binary(request)
            );
        }
        let chatmsg = server("type@=chatmsg/nn@=模拟/txt@=样本/dms@=1/");
        peer.send(Message::binary(
            [server("type@=mrkl/"), chatmsg.clone()].concat(),
        ))
        .await
        .unwrap();
        // Pong 确认客户端已经处理前面的帧。此时仍未收到 loginres。
        peer.send(Message::Ping(vec![1].into())).await.unwrap();
        assert_eq!(
            peer.next().await.unwrap().unwrap(),
            Message::Pong(vec![1].into())
        );
        assert_eq!(chat.state(), State::Connecting);
        assert!(chat.try_recv().is_none());
        // TCP 拆包和 WebSocket 续片均不应提前提交半条消息。
        let combined = [server("type@=loginres/"), chatmsg.clone()].concat();
        let (head, tail) = combined.split_at(5);
        peer.send(Message::Frame(Frame::message(
            head.to_vec(),
            OpCode::Data(Data::Binary),
            false,
        )))
        .await
        .unwrap();
        peer.send(Message::Ping(vec![2].into())).await.unwrap();
        assert_eq!(
            peer.next().await.unwrap().unwrap(),
            Message::Pong(vec![2].into())
        );
        assert_eq!(chat.state(), State::Connecting);
        peer.send(Message::Frame(Frame::message(
            tail.to_vec(),
            OpCode::Data(Data::Continue),
            true,
        )))
        .await
        .unwrap();
        assert_eq!(
            peer.next().await.unwrap().unwrap(),
            Message::binary(douyu::heartbeat())
        );
        assert_eq!(chat.state(), State::Connected);
        assert!(matches!(
            chat.try_recv(),
            Some(crate::Message::Danmaku { .. })
        ));
        peer.send(Message::binary([server("type@=mrkl/"), chatmsg].concat()))
            .await
            .unwrap();
        while chat.try_recv().is_none() {
            tokio::task::yield_now().await;
        }
        drop(chat);
        task.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn wire_limit_applies_to_the_entire_fragmented_message() {
    timeout(Duration::from_secs(2), async {
        let (mut ws, mut peer) = pair().await;
        let send = async {
            for (kind, last, len) in [
                (Data::Binary, false, protocol::MAX_WIRE / 2),
                (Data::Continue, true, protocol::MAX_WIRE / 2 + 1),
            ] {
                peer.send(Message::Frame(Frame::message(
                    vec![0; len],
                    OpCode::Data(kind),
                    last,
                )))
                .await
                .unwrap();
            }
        };
        let (received, _) = tokio::join!(payload(&mut ws), send);
        assert_eq!(received, Err(Error::Protocol));
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn policy_close_sends_a_reply_without_triggering_reconnect() {
    use tungstenite::protocol::{CloseFrame, frame::coding::CloseCode};
    timeout(Duration::from_secs(2), async {
        let (mut ws, mut peer) = pair().await;
        let close = Message::Close(Some(CloseFrame {
            code: CloseCode::Policy,
            reason: "test".into(),
        }));
        peer.send(close.clone()).await.unwrap();
        assert_eq!(payload(&mut ws).await, Err(Error::Denied));
        assert_eq!(peer.next().await.unwrap().unwrap(), close);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn registration_and_live_feed_isolate_room_messages() {
    timeout(Duration::from_secs(2), async {
        let (chat, events, _cancel) = Chat::channel();
        let (mut ws, mut peer) = pair().await;
        let mixed = [
            server("type@=chatmsg/rid@=8/nn@=模拟/txt@=其他房间/dms@=1/"),
            server("type@=chatmsg/rid@=+/nn@=模拟/txt@=损坏/dms@=1/"),
            server("type@=chatmsg/rid@=9/rid@=7/nn@=模拟/txt@=矛盾/dms@=1/"),
            server("type@=chatmsg/rid@=7/nn@=模拟/txt@=本房/dms@=1/"),
            server("type@=chatmsg/nn@=模拟/txt@=无房号/dms@=1/"),
        ]
        .concat();
        peer.send(Message::binary(
            [server("type@=loginres/"), mixed.clone()].concat(),
        ))
        .await
        .unwrap();
        open_douyu(&mut ws, 7, &events, &mut Recovery::default())
            .await
            .unwrap();
        peer.send(Message::binary(mixed)).await.unwrap();
        peer.send(Message::Close(None)).await.unwrap();
        assert_eq!(
            listen_push(
                &mut ws,
                &events,
                &Push::Douyu(7),
                &mut Activity::new(),
                &mut Recovery::default()
            )
            .await,
            Error::Network
        );
        let mut values = Vec::new();
        while let Some(crate::Message::Danmaku { text, .. }) = chat.try_recv() {
            values.push(text);
        }
        assert_eq!(values, ["本房", "无房号", "本房", "无房号"]);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn transient_disconnect_requires_a_fresh_guest_registration_before_delivery() {
    timeout(Duration::from_secs(2), async {
        let (chat, events, _cancel) = Chat::channel();
        let (mut ws, mut peer) = pair().await;
        peer.send(Message::binary(server("type@=loginres/")))
            .await
            .unwrap();
        open_douyu(&mut ws, 7, &events, &mut Recovery::default())
            .await
            .unwrap();
        peer.send(Message::binary(server("type@=mrkl/")))
            .await
            .unwrap();
        peer.send(Message::Close(None)).await.unwrap();
        let mut activity = Activity {
            stable_after: Instant::now(),
            stable: false,
        };
        let error = listen_push(
            &mut ws,
            &events,
            &Push::Douyu(7),
            &mut activity,
            &mut Recovery::default(),
        )
        .await;
        assert_eq!(error, Error::Network);
        assert!(activity.stable);
        assert_eq!(backoff(error, 0, 0), Some(Duration::from_millis(500)));

        let (mut ws, mut peer) = pair().await;
        peer.send(Message::binary(
            [
                server("type@=chatmsg/nn@=test/txt@=old/dms@=1/"),
                server("type@=loginres/"),
                server("type@=chatmsg/nn@=test/txt@=new/dms@=1/"),
            ]
            .concat(),
        ))
        .await
        .unwrap();
        open_douyu(&mut ws, 7, &events, &mut Recovery::default())
            .await
            .unwrap();
        for request in douyu::registration(7) {
            assert_eq!(
                peer.next().await.unwrap().unwrap(),
                Message::binary(request)
            );
        }
        assert!(matches!(
            chat.try_recv(),
            Some(crate::Message::Danmaku { text, .. }) if text == "new"
        ));
        assert!(chat.try_recv().is_none());
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn denial_and_silence_do_not_complete_login() {
    let (_chat, events, _cancel) = Chat::channel();
    let (mut ws, peer) = pair().await;
    assert!(
        timeout(
            Duration::from_millis(60),
            open_douyu(&mut ws, 7, &events, &mut Recovery::default())
        )
        .await
        .is_err()
    );
    drop((ws, peer));
    let (mut ws, mut peer) = pair().await;
    peer.send(Message::binary(server("type@=error/")))
        .await
        .unwrap();
    assert_eq!(
        timeout(
            Duration::from_secs(1),
            open_douyu(&mut ws, 7, &events, &mut Recovery::default())
        )
        .await
        .unwrap(),
        Err(Error::Denied)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn transport_pings_cannot_mask_a_silent_stt_feed() {
    let (_chat, events, _cancel) = Chat::channel();
    let (mut ws, mut peer) = pair().await;
    let pings = async {
        loop {
            peer.send(Message::Ping(vec![1].into())).await.unwrap();
            sleep(Duration::from_millis(20)).await;
        }
    };
    let mut activity = Activity {
        stable_after: Instant::now(),
        stable: false,
    };
    let mut recovery = Recovery::default();
    let listen = push_loop(
        &mut ws,
        &events,
        &Push::Douyu(7),
        Duration::from_millis(100),
        Message::binary(douyu::heartbeat()),
        &mut activity,
        &mut recovery,
    );
    tokio::select! {
        outcome = timeout(Duration::from_secs(1), listen) => assert_eq!(outcome.unwrap(), Error::Timeout),
        _ = pings => unreachable!(),
    }
    assert!(!activity.stable);
}

#[derive(Default, Debug)]
struct Counts {
    batches: usize,
    packets: usize,
    login: usize,
    heartbeat: usize,
    chat: usize,
    same_room: usize,
    other_room: usize,
    room_missing: usize,
    dms: usize,
    accepted: usize,
    delivered: usize,
    dropped: u64,
}

// 仅统计协议类型，绝不打印实际字段、昵称、房号或消息。
async fn count_packets(id: u64, counts: &mut Counts) -> Result<(), Error> {
    let (chat, events, _cancel) = Chat::channel();
    let mut ws = socket(DOUYU, None).await?;
    register_douyu(&mut ws, id).await?;
    let mut confirmed = false;
    loop {
        let Some(bytes) = payload(&mut ws).await? else {
            continue;
        };
        counts.batches += 1;
        confirmed = douyu::receive(&bytes, id, confirmed, None, |message| {
            counts.accepted += 1;
            events.publish(message);
        })?
        .registered;
        while let Some(message) = chat.try_recv() {
            if matches!(message, crate::Message::Danmaku { .. }) {
                counts.delivered += 1;
            }
        }
        counts.dropped = chat.dropped();
        douyu::packets(&bytes, |body| {
            counts.packets += 1;
            match body.split('/').find_map(|s| s.strip_prefix("type@=")) {
                Some("loginres") => counts.login += 1,
                Some("mrkl") => counts.heartbeat += 1,
                Some("chatmsg") => {
                    counts.chat += 1;
                    counts.dms += usize::from(body.split('/').any(|s| s.starts_with("dms@=")));
                    match body.split('/').find_map(|s| s.strip_prefix("rid@=")) {
                        Some(rid) if rid.parse() == Ok(id) => counts.same_room += 1,
                        Some(_) => counts.other_room += 1,
                        None => counts.room_missing += 1,
                    }
                }
                _ => {}
            }
            Ok(())
        })?;
    }
}

#[test]
#[ignore = "公开房间，限一次四秒访客订阅，须有握手与非空弹幕"]
fn public_douyu_packets() {
    use simple_live_sites::{Douyu, LiveSite};
    use std::sync::atomic::AtomicBool;
    let index =
        usize::from(std::env::var("SIMPLE_LIVE_DESKTOP_DOUYU_SECOND").as_deref() == Ok("1"));
    let stop = AtomicBool::new(false);
    let selected = if let Ok(room) = std::env::var("SIMPLE_LIVE_DESKTOP_DOUYU_CHAT_TEST_ROOM") {
        crate::room_number(&room).unwrap().to_string()
    } else if std::env::var("SIMPLE_LIVE_DESKTOP_DOUYU_SEARCH").as_deref() == Ok("1") {
        Douyu
            .search("英雄联盟", 1, &stop)
            .unwrap()
            .rooms
            .into_iter()
            .filter(|r| r.live)
            .max_by_key(|r| r.online)
            .expect("没有公开直播")
            .id
    } else {
        super::guest_tests::public_room(&Douyu, index).id
    };
    // 只测互动，不发起播放请求，也不限制站点只能以预览模式打开。
    let room = Douyu.room_detail(&selected, &stop).unwrap();
    assert!(room.live && room.id == selected);
    let id = room.id.parse().unwrap();
    let mut counts = Counts::default();
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let result = runtime
        .block_on(async { timeout(Duration::from_secs(4), count_packets(id, &mut counts)).await });
    eprintln!("{counts:?}");
    if let Ok(Err(error)) = result {
        panic!("访客连接结束 {error}");
    }
    assert!(counts.login > 0 && counts.accepted > 0 && counts.delivered > 0);
}
