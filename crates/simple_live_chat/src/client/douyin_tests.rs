//! 只在回环地址交换合成帧。实际执行 HTTP Upgrade，不查 DNS 或访问站点。
use super::*;
use crate::{
    Chat,
    douyin::fixtures::{blob, frame},
};
use tokio::net::TcpListener;
use tokio_tungstenite::{accept_async, client_async};

async fn loopback() -> (Socket, WebSocketStream<TcpStream>) {
    let host = "webcast3-ws-web-lq.douyin.com";
    let url = format!("wss://{host}/webcast/im/push/v2/?room_id=7");
    let endpoint = douyin::Endpoint::new("7", &url).unwrap();
    let request = socket_request(endpoint.as_str(), Some("https://live.douyin.com")).unwrap();
    assert_eq!(request.headers()["Origin"], "https://live.douyin.com");
    assert!(!request.headers().contains_key("Cookie"));
    assert!(!request.headers().contains_key("Authorization"));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (peer, _) = listener.accept().await.unwrap();
    let (client, server) = tokio::join!(
        client_async(request, MaybeTlsStream::Plain(stream)),
        accept_async(peer),
    );
    let (ws, response) = client.unwrap();
    assert_eq!(response.status(), 101);
    (ws, server.unwrap())
}

fn sample() -> Message {
    let body = [blob(2, &blob(3, b"demo")), blob(3, b"test")].concat();
    let envelope = [blob(1, b"WebcastChatMessage"), blob(2, &body)].concat();
    let response = [blob(1, &envelope), blob(5, b"ext"), vec![72, 1]].concat();
    let data = [vec![0x10, 0xac, 2], frame(&response)].concat();
    Message::binary(data)
}

#[tokio::test(flavor = "current_thread")]
async fn upgrade_heartbeat_delivery_ack_and_cancel() {
    timeout(Duration::from_secs(2), async {
        let (mut ws, mut peer) = loopback().await;
        let (chat, events, cancel) = Chat::channel();
        let task = tokio::spawn(until_cancelled(cancel, async move {
            open_douyin(&mut ws, &events).await.unwrap();
            let error = listen_push(
                &mut ws,
                &events,
                &Push::Douyin,
                &mut Activity::new(),
                &mut Recovery::default(),
            )
            .await;
            panic!("连接意外退出 {error}");
        }));
        let pulse = peer.next().await.unwrap().unwrap();
        assert_eq!(pulse, Message::binary([0x3a, 2, b'h', b'b'].to_vec()));
        peer.send(Message::Ping(vec![1].into())).await.unwrap();
        assert_eq!(
            peer.next().await.unwrap().unwrap(),
            Message::Pong(vec![1].into())
        );

        // 首帧和后续推送均应确认，消息交付不受对端影响。
        for _ in 0..2 {
            peer.send(sample()).await.unwrap();
            let ack = peer.next().await.unwrap().unwrap();
            assert_eq!(
                ack,
                Message::binary(b"\x10\xac\x02\x3a\x03ack\x42\x03ext".to_vec())
            );
            assert_eq!(
                chat.try_recv(),
                Some(crate::Message::Danmaku {
                    emotes: Default::default(),
                    placement: crate::Placement::Scroll,
                    user: "demo".into(),
                    text: "test".into(),
                    color: 0xffffff,
                })
            );
        }
        assert_eq!(chat.try_recv(), None);
        drop(chat);
        task.await.unwrap();
        assert!(!matches!(peer.next().await, Some(Ok(_))));
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn silent_peer_gets_periodic_pulse_then_times_out() {
    timeout(Duration::from_secs(2), async {
        let (mut ws, mut peer) = loopback().await;
        let (_chat, events, _cancel) = Chat::channel();
        // 只有测试缩短心跳周期。
        let error = push_loop(
            &mut ws,
            &events,
            &Push::Douyin,
            Duration::from_millis(100),
            Message::Binary(douyin::HEARTBEAT.into()),
            &mut Activity::new(),
            &mut Recovery::default(),
        )
        .await;
        assert_eq!(error, Error::Timeout);
        assert_eq!(
            peer.next().await.unwrap().unwrap(),
            Message::Binary(douyin::HEARTBEAT.into())
        );
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn upgrade_without_valid_push_does_not_establish_chat() {
    timeout(Duration::from_secs(2), async {
        let (mut ws, mut peer) = loopback().await;
        let (_chat, events, _cancel) = Chat::channel();
        peer.send(Message::binary(vec![0xff])).await.unwrap();
        assert_eq!(open_douyin(&mut ws, &events).await, Err(Error::Protocol));
    })
    .await
    .unwrap();
}
