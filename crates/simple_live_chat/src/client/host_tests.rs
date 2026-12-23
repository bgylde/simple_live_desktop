use super::host::{Action, DouyuHost};
use crate::{Chat, Error, Message, State, douyu};

fn open(host: &DouyuHost, expected: i64) {
    assert!(matches!(host.next_action(), Some(Action::Open(id)) if id == expected));
    host.opened(expected);
    for frame in douyu::registration(7) {
        assert!(
            matches!(host.next_action(), Some(Action::Send(id, bytes)) if id == expected && bytes == frame)
        );
    }
}

#[test]
fn host_douyu_reuses_guest_handshake_filters_and_rejects_old_socket() {
    let (chat, host) = Chat::douyu_host("7").unwrap();
    open(&host, 1);
    let login = douyu::fixture("type@=loginres/");
    let right = douyu::fixture("type@=chatmsg/nn@=模拟/txt@=样本/rid@=7/dms@=1/");
    let wrong = douyu::fixture("type@=chatmsg/nn@=模拟/txt@=过期/rid@=8/dms@=1/");
    host.binary(1, right.clone());
    host.closed(1, 1006);
    assert!(matches!(host.next_action(), Some(Action::Close(1))));
    open(&host, 2);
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
fn cancelling_subscription_wakes_blocking_host_and_receiver() {
    let (chat, host) = Chat::douyu_host("7").unwrap();
    open(&host, 1);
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
            open(&host, 1);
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
