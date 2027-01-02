//! 虎牙注册握手回环与两站独立公开短测。公网用例仅显式运行，不读写账号、房间或消息记录。
use super::*;
use crate::Chat;
use simple_live_sites::{Bilibili, Huya, LiveSite};
use std::sync::atomic::AtomicBool;
use tokio::net::TcpListener;
use tungstenite::protocol::Role;

async fn pair() -> (Socket, WebSocketStream<TcpStream>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (peer, _) = listener.accept().await.unwrap();
    let remote = WebSocketStream::from_raw_socket(peer, Role::Server, None).await;
    let ws =
        WebSocketStream::from_raw_socket(MaybeTlsStream::Plain(stream), Role::Client, None).await;
    (ws, remote)
}

#[tokio::test(flavor = "current_thread")]
async fn bili_fragmentation_and_interleaved_pings_do_not_split_or_duplicate_notifications() {
    use tungstenite::protocol::frame::{
        Frame,
        coding::{Data, OpCode},
    };
    timeout(Duration::from_secs(2), async {
        let (mut ws, mut peer) = pair().await;
        let (chat, events, _cancel) = Chat::channel();
        let mut decoder = Decoder::default();
        let combined = [
            protocol::packet(8, br#"{"code":0}"#),
            protocol::packet(3, &42_u32.to_be_bytes()),
            protocol::packet(5, br#"{"cmd":"DANMU_MSG","info":[[],"demo",[0,"test"]]}"#),
        ]
        .concat();
        let (head, tail) = combined.split_at(9);
        peer.send(Message::Frame(Frame::message(
            head.to_vec(),
            OpCode::Data(Data::Binary),
            false,
        )))
        .await
        .unwrap();
        peer.send(Message::Ping(vec![1].into())).await.unwrap();
        assert!(!receive(&mut ws, &mut decoder, &events).await.unwrap());
        assert!(!decoder.authenticated && chat.try_recv().is_none());
        assert_eq!(
            peer.next().await.unwrap().unwrap(),
            Message::Pong(vec![1].into())
        );
        peer.send(Message::Frame(Frame::message(
            tail.to_vec(),
            OpCode::Data(Data::Continue),
            true,
        )))
        .await
        .unwrap();
        assert!(receive(&mut ws, &mut decoder, &events).await.unwrap());
        assert!(decoder.authenticated);
        assert_eq!(chat.try_recv(), Some(crate::Message::Popularity(42)));
        assert!(
            matches!(chat.try_recv(), Some(crate::Message::Danmaku { text, .. }) if text == "demo")
        );
        assert!(chat.try_recv().is_none());
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn huya_waits_for_registration_then_pulses_and_receives() {
    timeout(Duration::from_secs(2), async {
        let (mut ws, mut peer) = pair().await;
        let (chat, events, cancel) = Chat::channel();
        let task = tokio::spawn(until_cancelled(cancel, async move {
            open_huya(&mut ws, vec![0, 1]).await.unwrap();
            let mut recovery = Recovery::with_loader(|_| panic!("无 lp 时不应请求头条面板"));
            recovery.huya(None);
            assert!(recovery.headlines.is_none());
            events.state.send_replace(State::Connected);
            let error = push_loop(
                &mut ws,
                &events,
                &Push::Huya,
                Duration::from_millis(100),
                Message::binary(huya::HEARTBEAT),
                &mut Activity::new(),
                &mut recovery,
            )
            .await;
            panic!("连接提前关闭 {error}");
        }));
        assert_eq!(
            peer.next().await.unwrap().unwrap(),
            Message::binary(vec![0, 1])
        );
        peer.send(Message::binary(vec![0, 21])).await.unwrap();
        peer.send(Message::Ping(vec![1].into())).await.unwrap();
        assert_eq!(
            peer.next().await.unwrap().unwrap(),
            Message::Pong(vec![1].into())
        );
        assert_eq!(chat.state(), State::Connecting);
        peer.send(Message::binary(vec![0, 2, 0x1d, 0, 0, 1, 0x0c]))
            .await
            .unwrap();
        assert_eq!(
            peer.next().await.unwrap().unwrap(),
            Message::binary(huya::HEARTBEAT)
        );
        assert_eq!(chat.state(), State::Connected);
        // 8006 人气推送，值为 12。
        peer.send(Message::binary(vec![
            0, 7, 0x1d, 0, 0, 10, 0x0c, 0x11, 0x1f, 0x46, 0x2d, 0, 0, 2, 0, 12,
        ]))
        .await
        .unwrap();
        loop {
            if let Some(event) = chat.try_recv() {
                assert_eq!(event, crate::Message::Popularity(12));
                break;
            }
            tokio::task::yield_now().await;
        }
        drop(chat);
        task.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn huya_headlines_share_the_registered_push_loop_and_expire_while_idle() {
    use crate::huya::headline::tests::{push_frame, snapshot};
    timeout(Duration::from_secs(2), async {
        let (mut ws, mut peer) = pair().await;
        let (chat, events, cancel) = Chat::channel();
        let task = tokio::spawn(until_cancelled(cancel, async move {
            let mut recovery = Recovery::with_loader(|query| {
                Box::pin(async move {
                    assert!(matches!(query, pinned::Query::Headline(_)));
                    Ok(snapshot())
                })
            });
            open_huya(&mut ws, huya::join([123, 111, 222]).unwrap())
                .await
                .unwrap();
            recovery.huya(Some(42));
            let error = listen_push(
                &mut ws,
                &events,
                &Push::Huya,
                &mut Activity::new(),
                &mut recovery,
            )
            .await;
            panic!("意外关闭 {error}");
        }));
        assert_eq!(
            peer.next().await.unwrap().unwrap(),
            Message::binary(huya::join([123, 111, 222]).unwrap())
        );
        peer.send(Message::binary(vec![0, 2, 0x1d, 0, 0, 1, 0x0c]))
            .await
            .unwrap();
        let mut board = huya::headline::Headlines::new(42).unwrap();
        assert_eq!(
            peer.next().await.unwrap().unwrap(),
            Message::binary(board.subscription())
        );
        for packet in [
            push_frame(7, b"live:42", 0),
            push_frame(7, b"live:123", 1),
            push_frame(7, b"live:42", 1),
            push_frame(22, b"live:42", 2),
        ] {
            peer.send(Message::binary(packet)).await.unwrap();
        }
        let mut cards = Vec::new();
        loop {
            match chat.try_recv() {
                Some(crate::Message::Pinned(card)) => cards.push(card),
                Some(crate::Message::Popularity(12)) => break,
                Some(other) => panic!("{other:?}"),
                None => tokio::task::yield_now().await,
            }
        }
        assert_eq!(cards.len(), 3);
        assert_eq!(cards[0].text, "面板");
        assert_eq!(cards[0].amount.label(), "1.5虎牙币");
        assert_ne!(cards[1].id, cards[2].id);
        assert_eq!(cards[1].text, cards[2].text);
        let deadline = cards[0].end_time.unwrap();
        assert!(cards[0].active(deadline - 1));
        assert!(!cards[0].active(deadline));
        drop(chat);
        task.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn huya_denied_or_silent_peers_never_report_success() {
    let (mut ws, mut peer) = pair().await;
    peer.send(Message::binary(vec![0, 2, 0x1d, 0, 0, 2, 0, 1]))
        .await
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(1), open_huya(&mut ws, vec![0, 1]))
            .await
            .unwrap(),
        Err(Error::Denied)
    );
    let (mut ws, _peer) = pair().await;
    assert!(
        timeout(Duration::from_millis(80), open_huya(&mut ws, vec![0, 1]))
            .await
            .is_err()
    );
}

// 只取一页公开目录、一次订阅。显式启用时挑选该页热度最高的在播项。
pub(super) fn public_room(site: &dyn LiveSite, index: usize) -> simple_live_sites::Room {
    let page = site.recommend(1, &AtomicBool::new(false)).unwrap();
    let mut rooms = page.rooms;
    if std::env::var("SIMPLE_LIVE_DESKTOP_CHAT_ACTIVE").as_deref() == Ok("1") {
        rooms.sort_by_key(|r| std::cmp::Reverse(r.online));
    }
    rooms
        .into_iter()
        .filter(|r| r.live)
        .nth(index)
        .expect("没有公开直播")
}

// 使用与播放器一致的握手和解码，但仅允许一次连接。注册确认和真实弹幕分开断言。
fn observe(site: &dyn LiveSite, target: fn(u64) -> Target, index: usize) {
    let first = public_room(site, index);
    let mut target = target(first.id.parse().unwrap());
    let (chat, events, _cancel) = Chat::channel();
    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let http = public_client().unwrap();
        let mut recovery = Recovery::new(Some(http.clone()));
        let (mut ws, mut feed) = timeout(
            OPEN,
            connect(
                &http,
                &mut target,
                &events,
                &mut BiliHosts::default(),
                &mut recovery,
            ),
        )
        .await
        .expect("握手超时")
        .unwrap();
        let observation = async {
            let mut activity = Activity::new();
            match &mut feed {
                Feed::Bilibili(decoder) => listen(&mut ws, decoder, &events, &mut activity).await,
                Feed::Push(site) => {
                    listen_push(&mut ws, &events, site, &mut activity, &mut recovery).await
                }
            }
        };
        if let Ok(error) = timeout(Duration::from_secs(4), observation).await {
            panic!("收取提前结束 {error}");
        }
        if let Feed::Bilibili(decoder) = &feed {
            eprintln!("{:?}", decoder.counts);
        }
    });
    let (mut normal, mut popularity, mut paid) = (0usize, 0usize, 0usize);
    while let Some(message) = chat.try_recv() {
        match message {
            crate::Message::Danmaku { .. } => normal += 1,
            crate::Message::Popularity(_) => popularity += 1,
            crate::Message::SuperChat { .. } | crate::Message::Pinned(_) => paid += 1,
        }
    }
    eprintln!(
        "confirmed=true danmaku={normal} popularity={popularity} paid={paid} dropped={}",
        chat.dropped()
    );
    if matches!(target, Target::Bilibili(..)) {
        assert!(popularity > 0, "未收到心跳确认");
    }
    assert!(normal > 0, "没有可展示弹幕");
}

#[test]
#[ignore = "虎牙推荐首间复用播放页频道，要求一次注册成功和四秒内非空弹幕"]
fn public_huya_messages() {
    observe(
        &Huya,
        |id| {
            let (playback, interaction) = Huya
                .start_with_interaction(&id.to_string(), &AtomicBool::new(false))
                .unwrap();
            let (channel, presenter) = match interaction {
                Some(simple_live_sites::Interaction::Huya(channel)) => (channel, None),
                Some(simple_live_sites::Interaction::HuyaWithPresenter { channel, presenter }) => {
                    (channel, Some(presenter))
                }
                _ => panic!("本次播放缺少虎牙互动频道"),
            };
            assert!(playback.room.id == id.to_string() && !playback.sources.is_empty());
            Target::Huya(
                id,
                Some(huya::Registration {
                    packet: huya::join(channel).unwrap(),
                    presenter,
                }),
            )
        },
        0,
    )
}

fn bili_search_room() -> Result<u64, Error> {
    let stop = AtomicBool::new(false);
    let mut page = Bilibili.search("英雄联盟", 1, &stop).unwrap();
    page.rooms.retain(|r| r.live);
    page.rooms.sort_by_key(|r| std::cmp::Reverse(r.online));
    let index =
        usize::from(std::env::var("SIMPLE_LIVE_DESKTOP_BILIBILI_SECOND").as_deref() == Ok("1"));
    let selected = page.rooms.get(index).expect("没有公开直播");
    let room = Bilibili.room_detail(&selected.id, &stop).unwrap();
    eprintln!(
        "active={} rank={} canonicalized={} live={}",
        page.rooms.len(),
        index + 1,
        room.id != selected.id,
        room.live
    );
    assert!(room.live);
    crate::room_number(&room.id)
}

#[test]
#[ignore = "B 站公开搜索首批的在播房间，核对正式房号后仅订阅一次，限五秒并要求非空"]
fn public_bilibili_search_messages() -> Result<(), Error> {
    let id = bili_search_room()?;
    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    let sample = rt.block_on(observe_bili(
        id,
        "current",
        protocol::Wire::Current,
        &mut BiliHosts::default(),
    ))?;
    assert!(sample.delivered > 0, "没有可展示弹幕");
    Ok(())
}

#[test]
#[ignore = "B 站同房对照两条官方访客推送，固定当前协议，每条只观察五秒，不重试"]
fn public_bilibili_host_comparison() -> Result<(), Error> {
    let id = bili_search_room()?;
    let mut first = BiliHosts {
        prefer_first: true,
        ..Default::default()
    };
    let mut current = BiliHosts::default();
    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    let (baseline, candidate) = rt.block_on(async {
        tokio::try_join!(
            observe_bili(id, "first", protocol::Wire::Current, &mut first),
            observe_bili(id, "last", protocol::Wire::Current, &mut current)
        )
    })?;
    let distinct = !first.recent[0].eq_ignore_ascii_case(&current.recent[0]);
    let overlap = baseline
        .end
        .min(candidate.end)
        .saturating_duration_since(baseline.start.max(candidate.start));
    eprintln!(
        "distinct_hosts={distinct} overlap_ms={} first={} last={}",
        overlap.as_millis(),
        baseline.delivered,
        candidate.delivered
    );
    assert!(
        distinct && overlap >= Duration::from_secs(4),
        "未获得同房有效对照"
    );
    assert!(candidate.delivered > 0, "末项未收到普通弹幕");
    Ok(())
}

#[test]
#[ignore = "B 站公开推荐第一或第二间，要求一次认证成功、心跳回应和四秒内非空弹幕"]
fn public_bilibili_messages() {
    let index =
        usize::from(std::env::var("SIMPLE_LIVE_DESKTOP_BILIBILI_SECOND").as_deref() == Ok("1"));
    observe(&Bilibili, |id| Target::Bilibili(id, None), index)
}

// 仅限手工复验，先确认当前握手及心跳，再在同一间公开直播对照 UWP
// 的包头和压缩声明。拒绝、超时和断线都立即停止，不走生产重连。
#[test]
#[ignore = "同一推荐房，现版和 UWP 版本各一次访客订阅、各五秒，要求两次均非空"]
fn public_bilibili_wire_comparison() -> Result<(), Error> {
    let first = public_room(&Bilibili, 0);
    let room = crate::room_number(&first.id)?;
    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    let mut nonempty = 0;
    for (mode, wire) in [
        ("current", protocol::Wire::Current),
        ("uwp", protocol::Wire::Uwp),
    ] {
        let result = rt.block_on(observe_bili(room, mode, wire, &mut BiliHosts::default()));
        if let Err(error) = result {
            eprintln!("bili_wire={mode} error={error:?}");
        }
        nonempty += usize::from(result?.delivered > 0);
    }
    eprintln!("bili_nonempty={nonempty} required=2");
    assert_eq!(nonempty, 2, "两种协议版本均需收到可展示弹幕");
    Ok(())
}

struct Sample {
    start: Instant,
    end: Instant,
    delivered: usize,
}

async fn observe_bili(
    room: u64,
    mode: &str,
    wire: protocol::Wire,
    hosts: &mut BiliHosts,
) -> Result<Sample, Error> {
    let (chat, events, _cancel) = Chat::channel();
    let http = public_client()?;
    let (mut ws, Feed::Bilibili(mut decoder)) = timeout(
        OPEN,
        connect_bilibili(&http, room, None, &events, hosts, wire),
    )
    .await
    .map_err(|_| Error::Timeout)??
    else {
        return Err(Error::Protocol);
    };
    let start = Instant::now();
    let result = timeout(
        Duration::from_secs(5),
        listen(&mut ws, &mut decoder, &events, &mut Activity::new()),
    )
    .await;
    let end = Instant::now();
    let (mut normal, mut popularity, mut paid) = (0usize, 0usize, 0usize);
    while let Some(message) = chat.try_recv() {
        match message {
            crate::Message::Danmaku { .. } => normal += 1,
            crate::Message::Popularity(_) => popularity += 1,
            crate::Message::SuperChat { .. } | crate::Message::Pinned(_) => paid += 1,
        }
    }
    eprintln!(
        "bili_wire={mode} confirmed=true delivered={normal} popularity={popularity} paid={paid} dropped={} {:?}",
        chat.dropped(),
        decoder.counts
    );
    if let Ok(error) = result {
        return Err(error);
    }
    if popularity == 0 {
        return Err(Error::Timeout);
    }
    Ok(Sample {
        start,
        end,
        delivered: normal,
    })
}
