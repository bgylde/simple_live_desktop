use super::host::{Action, DouyuHost};
use super::{Recovery, pinned::Query, until_cancelled};
use crate::{Chat, Error, Message, State, douyu};
use std::{sync::mpsc, time::Duration};
use tokio::sync::oneshot;

// 复用生产 Channel 的注册、心跳、重连和发布，仅将匿名 HTTP 换成测试响应。
fn host_session(room: u64, recovery: Recovery) -> (Chat, DouyuHost) {
    let (chat, events, cancel) = Chat::channel();
    let (host, wire) = super::host::pair(false);
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(until_cancelled(cancel, async {
            if let Err(error) = wire.run(room, &events, recovery).await {
                events.set_state(State::Failed(error));
            }
        }));
    });
    (chat, host)
}

fn open(host: &DouyuHost, room: u64, expected: i64) {
    assert!(matches!(host.next_action(), Some(Action::Open(id)) if id == expected));
    host.opened(expected);
    for frame in douyu::registration(room) {
        assert!(
            matches!(host.next_action(), Some(Action::Send(id, bytes)) if id == expected && bytes == frame)
        );
    }
}

#[test]
fn host_douyu_reuses_guest_handshake_filters_and_rejects_old_socket() {
    let (chat, host) = host_session(7, Recovery::default());
    open(&host, 7, 1);
    let login = douyu::fixture("type@=loginres/");
    let right = douyu::fixture("type@=chatmsg/nn@=模拟/txt@=样本/rid@=7/dms@=1/");
    let wrong = douyu::fixture("type@=chatmsg/nn@=模拟/txt@=过期/rid@=8/dms@=1/");
    host.binary(1, right.clone());
    host.closed(1, 1006);
    assert!(matches!(host.next_action(), Some(Action::Close(1))));
    open(&host, 7, 2);
    host.binary(1, login.clone());
    host.binary(2, [right.clone(), login, wrong, right].concat());
    let (subscription, receiver) = chat.into_blocking();
    let message = receiver
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap();
    assert!(matches!(message, Message::Danmaku { text, .. } if text == "样本"));
    host.closed(2, 1008);
    assert!(matches!(host.next_action(), Some(Action::Close(2))));
    assert!(host.next_action().is_none());
    // 传输层退出略早于 run 发布终态，等待消息生产端关闭再检查。
    assert!(receiver.recv().is_err());
    assert_eq!(subscription.state(), State::Failed(Error::Denied));
}

#[test]
fn host_merges_snapshot_push_and_transcript_and_cancels_stale_requests() {
    let (outgoing, requests) = mpsc::channel();
    let (chat, host) = host_session(
        7,
        Recovery::with_loader(move |query| {
            let outgoing = outgoing.clone();
            Box::pin(async move {
                let Query::Voice(batch) = query else { panic!() };
                let (send, receive) = oneshot::channel();
                outgoing.send((batch, send)).unwrap();
                receive.await.unwrap()
            })
        }),
    );
    let (subscription, rows) = chat.into_blocking();
    let wait = Duration::from_secs(2);
    let read = || rows.recv_timeout(wait).unwrap();
    let login = douyu::fixture("type@=loginres/");
    let voice =
        douyu::fixture("type@=voice_trlt/mtype@=2/list@=vrId@A=007@Sun@A=甲@Sstime@A=45@S/");
    let transcript =
        douyu::fixture("type@=voice_trlt/mtype@=3/list@=vrId@A=007@Scontent@A=转写完成@S/");
    let ordinary = douyu::fixture("type@=chatmsg/rid@=7/nn@=乙/txt@=普通/dms@=1/");
    open(&host, 7, 1);
    host.binary(
        1,
        [transcript.clone(), login.clone(), voice.clone()].concat(),
    );
    let Message::Pinned(first) = read() else {
        panic!()
    };
    assert!(first.placeholder && first.id.as_deref() == Some("007"));
    assert_eq!(first.end_time, Some(first.display_from + 45));
    let (queue, respond) = requests.recv_timeout(wait).unwrap();
    assert!(queue.room == 7 && queue.ids.is_empty());
    host.binary(1, ordinary.clone());
    assert!(matches!(read(), Message::Danmaku { text, .. } if text == "普通"));
    let snapshot = serde_json::json!({"error":0,"data":[
        {"voiceRecordId":"007"}, {"voiceRecordId":9,"content":"串房","rid":8},
        {"voiceRecordId":9,"content":"补录","price":125}
    ]})
    .to_string()
    .into_bytes();
    respond.send(Ok(snapshot.clone())).unwrap();
    let Message::Pinned(saved) = read() else {
        panic!()
    };
    assert_eq!(saved.text, "补录");
    assert_eq!(saved.amount.label(), "¥1.25");
    assert!(saved.end_time.is_none());
    let (batch, old_reply) = requests.recv_timeout(wait).unwrap();
    assert_eq!(batch.ids, ["007"]);
    host.binary(1, transcript.clone());
    let Message::Pinned(updated) = read() else {
        panic!()
    };
    assert_eq!(updated.text, "转写完成");
    assert_eq!(updated.id, first.id);
    assert_eq!(updated.end_time, first.end_time);
    assert!(!updated.placeholder);
    host.closed(1, 1006);
    assert!(matches!(host.next_action(), Some(Action::Close(1))));
    assert!(old_reply.send(Ok(vec![])).is_err());
    open(&host, 7, 2);
    host.binary(2, [login, voice, transcript].concat());
    let (queue, reply) = requests.recv_timeout(wait).unwrap();
    assert!(queue.ids.is_empty());
    reply.send(Ok(snapshot)).unwrap();
    let extra = douyu::fixture("type@=voice_trlt/mtype@=2/list@=vrId@A=008@S/");
    host.binary(1, extra.clone());
    host.binary(2, [ordinary, extra].concat());
    assert!(matches!(read(), Message::Danmaku { .. }));
    assert!(matches!(read(), Message::Pinned(c) if c.id.as_deref() == Some("008")));
    let (batch, late) = requests.recv_timeout(wait).unwrap();
    assert_eq!(batch.ids, ["008"]);
    drop(subscription);
    assert!(host.next_action().is_none());
    assert!(rows.recv_timeout(wait).is_err());
    assert!(late.send(Ok(vec![])).is_err());
}

#[test]
fn switching_host_rooms_discards_old_queue_and_keeps_details_after_queue_failure() {
    let wait = Duration::from_secs(2);
    let (started, queue) = mpsc::channel();
    let (old, previous) = host_session(
        7,
        Recovery::with_loader(move |query| {
            let Query::Voice(batch) = query else { panic!() };
            assert!(batch.room == 7 && batch.ids.is_empty());
            let (send, receive) = oneshot::channel();
            started.send(send).unwrap();
            Box::pin(async move { receive.await.unwrap() })
        }),
    );
    let login = douyu::fixture("type@=loginres/");
    let voice = douyu::fixture("type@=voice_trlt/mtype@=2/list@=vrId@A=77@S/");
    open(&previous, 7, 1);
    previous.binary(1, [login.clone(), voice.clone()].concat());
    let stale = queue.recv_timeout(wait).unwrap();
    let (subscription, old_rows) = old.into_blocking();
    assert!(matches!(old_rows.recv_timeout(wait), Ok(Message::Pinned(c)) if c.placeholder));
    drop(subscription);

    let (current, host) = host_session(
        8,
        Recovery::with_loader(|query| {
            Box::pin(async move {
                let Query::Voice(batch) = query else { panic!() };
                assert_eq!(batch.room, 8);
                if batch.ids.is_empty() {
                    return Err(Error::Timeout);
                }
                assert_eq!(batch.ids, ["77"]);
                Ok(serde_json::json!({"error":0,"data":{"recordList":[
                    {"voiceRecordId":77,"rid":8,"content":"本房详情"}
                ]}})
                .to_string()
                .into_bytes())
            })
        }),
    );
    open(&host, 8, 1);
    host.binary(1, [login, voice].concat());
    let (_subscription, rows) = current.into_blocking();
    assert!(matches!(rows.recv_timeout(wait), Ok(Message::Pinned(c)) if c.placeholder));
    assert!(previous.next_action().is_none());
    assert!(matches!(
        old_rows.recv_timeout(wait),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
    assert!(
        stale
            .send(Ok(
                br#"{"error":0,"data":[{"voiceRecordId":77,"content":"stale"}]}"#.to_vec()
            ))
            .is_err()
    );
    previous.binary(
        1,
        douyu::fixture("type@=voice_trlt/mtype@=2/list@=vrId@A=78@S/"),
    );
    assert!(matches!(rows.recv_timeout(wait), Ok(Message::Pinned(c))
        if c.id.as_deref() == Some("77") && c.text == "本房详情" && !c.placeholder));
    host.binary(
        1,
        douyu::fixture("type@=chatmsg/rid@=8/nn@=乙/txt@=普通/dms@=1/"),
    );
    assert!(matches!(rows.recv_timeout(wait), Ok(Message::Danmaku { text, .. }) if text == "普通"));
}

#[test]
fn cancelling_subscription_wakes_blocking_host_and_receiver() {
    let (chat, host) = Chat::douyu_host("7").unwrap();
    open(&host, 7, 1);
    let (subscription, receiver) = chat.into_blocking();
    drop(subscription);
    assert!(host.next_action().is_none());
    assert!(receiver.recv().is_err());
}

#[test]
fn host_rejects_bad_rooms_redirects_tls_failure_and_oversize() {
    assert!(matches!(Chat::douyu_host("00"), Err(Error::InvalidRoom)));
    for error in [Error::Denied, Error::Protocol] {
        let (chat, host) = Chat::douyu_host("7").unwrap();
        if error == Error::Denied {
            assert!(matches!(host.next_action(), Some(Action::Open(1))));
            host.failed(1, 302, false);
        } else {
            open(&host, 7, 1);
            host.binary(1, vec![0; crate::protocol::MAX_WIRE + 1]);
        }
        assert!(matches!(host.next_action(), Some(Action::Close(1))));
        assert!(host.next_action().is_none());
        let (subscription, receiver) = chat.into_blocking();
        assert!(receiver.recv().is_err());
        assert_eq!(subscription.state(), State::Failed(error));
    }
    let (chat, host) = Chat::douyu_host("7").unwrap();
    assert!(matches!(host.next_action(), Some(Action::Open(1))));
    host.failed(1, 0, true);
    assert!(matches!(host.next_action(), Some(Action::Close(1))));
    assert!(host.next_action().is_none());
    let (subscription, receiver) = chat.into_blocking();
    assert!(receiver.recv().is_err());
    assert_eq!(subscription.state(), State::Failed(Error::Protocol));
}
