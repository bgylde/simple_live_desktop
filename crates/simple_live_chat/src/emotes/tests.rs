use super::*;
use catalog::Directory;
use serde_json::json;
fn resolve(site: Site, text: &str, table: &Catalog) -> Emotes {
    let mut result = Emotes::default();
    result.resolve(site, text, table);
    result
}
#[test]
fn bili_room_scope_and_wire_metadata() {
    let room =
        json!({"emoji":"笑","emoticon_unique":"room_42_3","url":"//i0.hdslb.com/bfs/live/a.png"});
    let global = json!({"emoji":"[好]","url":"https://i1.hdslb.com/bfs/live/b.png"});
    let mut catalog = Catalog::new(Site::Bili, 42);
    catalog.merge(
        Directory::Bili.parse(&json!({"code":0,"data":{"data":[{"emoticons":[room,global]}]}})),
    );
    for (text, blockable) in [
        ("笑", true),
        ("[笑][笑]", true),
        ("[好]", false),
        ("[好][笑]", false),
        ("笑一笑", false),
    ] {
        assert_eq!(resolve(Site::Bili, text, &catalog).blockable, blockable);
    }
    assert!(
        resolve(Site::Bili, "[笑]", &Catalog::new(Site::Bili, 42))
            .pending
            .is_empty()
    );
    let mut head = vec![Value::Null; 16];
    head[15] = json!({"extra":json!({"emots":{"[好]":global}}).to_string()});
    let text = "🙂[好][笑]尾";
    let mut wire = bilibili(&json!(head), text);
    wire.resolve(Site::Bili, text, &catalog);
    assert_eq!(
        wire.pending
            .iter()
            .map(|m| &text[m.range.clone()])
            .collect::<Vec<_>>(),
        ["[好]", "[笑]"]
    );
    assert!(!wire.blockable);
    head[13] = room;
    let mut wire = bilibili(&json!(head), "笑");
    assert!(wire.blockable);
    wire.resolve(Site::Bili, "笑", &Catalog::new(Site::Bili, 17));
    assert!(!wire.has_markers() && !wire.blockable);
}
#[test]
fn douyu_namespaces_and_room_switches() {
    let mut catalog = Catalog::new(Site::Douyu, 42);
    let item = json!({"eid":"r:跳舞","pic":"https://img.douyucdn.cn/demo.webp"});
    for show in [0, 1] {
        catalog.merge(Directory::Room.parse(&json!({"data":{"show":show,"emoList":[item]}})));
        assert_eq!(catalog.get("r:跳舞").is_some(), show == 1);
    }
    assert!(catalog.get("emot:dyr:跳舞").is_none());
    assert!(resolve(Site::Douyu, "[emot:dy比心] [r:跳舞]", &catalog).blockable);
    assert!(!resolve(Site::Douyu, "甲[比心]乙", &catalog).blockable);
    assert!(Catalog::new(Site::Douyu, 42).get("r:跳舞").is_none());
}
#[test]
fn huya_adjacent_escapes_and_limits() {
    let catalog = Catalog::new(Site::Huya, 42);
    let emotes = resolve(Site::Huya, "/{dx/{dx}[大笑]", &catalog);
    assert!(emotes.blockable);
    assert_eq!(emotes.pending.len(), 3);
    assert_eq!(
        resolve(Site::Huya, &"[大笑]".repeat(40), &catalog)
            .pending
            .len(),
        MAX_MARKERS
    );
    assert!(
        resolve(Site::Huya, "/{dxabc[未知]", &catalog)
            .pending
            .is_empty()
    );
}
#[test]
fn cdn_and_bitmap_limits() {
    for bad in [
        "https://i0.hdslb.com.example/bfs/x",
        "https://i0.hdslb.com:8080/bfs/x",
        "https://i0.hdslb.com@localhost/bfs/x",
        "https://i0.hdslb.com/other",
    ] {
        assert!(Site::Bili.asset(bad).is_none());
    }
    assert!(loader::decode(vec![0; 128]).is_none());
    for (width, ok) in [(100, true), (1025, false)] {
        let mut data = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(width, 80)
            .write_to(&mut data, image::ImageFormat::Png)
            .unwrap();
        let decoded = loader::decode(data.into_inner());
        assert_eq!(decoded.is_some(), ok);
        if let Some(img) = decoded {
            assert_eq!(img.width, 64);
        }
    }
}

// 合成一帧连包，走收包、订阅队列和渲染器；只替换网络端点。
async fn render_bili(
    texts: &[&str],
    catalog: Catalog,
    fetch: impl AsyncFn(Arc<str>) -> Option<InlineImage>,
) -> Vec<Emotes> {
    use crate::protocol::{Decoder, packet};
    use std::time::Duration;
    let (chat, mut events, _cancel) = crate::Chat::channel();
    let (send, receive) = tokio::sync::mpsc::channel(crate::QUEUE);
    events.renderer = Some(send);
    let mut frame = packet(8, br#"{"code":0}"#);
    for text in texts {
        let value = json!({"cmd":"DANMU_MSG","info":[[],text,[0,"访客"]]});
        frame.extend(packet(5, value.to_string().as_bytes()));
    }
    Decoder::default()
        .receive(&frame, |msg| events.publish(msg))
        .unwrap();
    let render = loader::run(Site::Bili, catalog, &events, receive, drop, |url| {
        let result = fetch(url.clone());
        async move { (url, result.await) }
    });
    let collect = async {
        let mut results = Vec::new();
        while results.len() < texts.len() {
            if let Some(msg) = chat.try_recv() {
                let Message::Danmaku { text, emotes, .. } = msg else {
                    panic!("unexpected message")
                };
                assert_eq!(text, texts[results.len()].trim());
                results.push(emotes);
            } else {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
        results
    };
    tokio::select! {
        _=render=>panic!("renderer closed early"),
        result=tokio::time::timeout(Duration::from_secs(2),collect)=>result.unwrap(),
    }
}

fn bili_catalog() -> Catalog {
    let mut catalog = Catalog::new(Site::Bili, 42);
    catalog.merge(
        Directory::Bili.parse(&json!({"code":0,"data":{"data":[{"emoticons":[
            {"emoji":"[笑]","emoticon_unique":"room_42_3","url":"//i0.hdslb.com/bfs/live/a.png"},
            {"emoji":"[好]","url":"//i1.hdslb.com/bfs/live/b.png"},
            {"emoji":"[别处]","emoticon_unique":"room_17_1","url":"//i0.hdslb.com/bfs/live/c.png"}
        ]}]}})),
    );
    catalog
}

#[tokio::test(flavor = "current_thread")]
async fn loaded_room_recognizes_bare_name_without_wire_markers() {
    let image = InlineImage {
        range: 0..0,
        id: 42,
        width: 1,
        height: 1,
        rgba: Arc::from([255; 4]),
    };
    let results = render_bili(
        &["  笑  ", "笑一笑", "好", "🙂", "别处"],
        bili_catalog(),
        async |_| Some(image.clone()),
    )
    .await;
    assert!(results[0].blockable);
    assert_eq!(results[0].images.as_ref().unwrap()[0].range, 0.."笑".len());
    assert!(
        results[1..]
            .iter()
            .all(|e| e.images.is_none() && !e.blockable)
    );
    let other = render_bili(&["笑"], Catalog::new(Site::Bili, 17), async |_| {
        panic!("wrong room")
    })
    .await;
    assert!(other[0].images.is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn repeated_images_share_requests_and_unavailable_images_keep_text_order() {
    let requests = std::cell::Cell::new(0);
    let results = render_bili(
        &["🙂[笑][笑]尾", "[笑]", "[好]", "原文"],
        bili_catalog(),
        async |url| {
            requests.set(requests.get() + 1);
            url.ends_with("a.png").then(|| InlineImage {
                range: 0..0,
                id: 42,
                width: 1,
                height: 1,
                rgba: Arc::from([255; 4]),
            })
        },
    )
    .await;
    assert_eq!(requests.get(), 2);
    let images = results[0].images.as_ref().unwrap();
    assert_eq!(images.len(), 2);
    assert_eq!(images[0].range.end, images[1].range.start);
    assert_eq!(images[0].id, results[1].images.as_ref().unwrap()[0].id);
    assert!(results[2..].iter().all(|e| e.images.is_none()));
}

#[tokio::test(flavor = "current_thread")]
async fn pending_download_times_out_without_reordering_or_blocking_plain_text() {
    let requests = std::cell::Cell::new(0);
    let results = render_bili(
        &["普通文字", "[好]", "[好]", "后续文字"],
        bili_catalog(),
        async |_| {
            requests.set(requests.get() + 1);
            std::future::pending().await
        },
    )
    .await;
    assert_eq!(requests.get(), 1);
    assert!(results.iter().all(|e| e.images.is_none()));
}

fn sample_message(text: &str) -> Message {
    Message::Danmaku {
        emotes: Default::default(),
        user: "访客".into(),
        text: text.into(),
        color: 0xffffff,
        placement: Default::default(),
    }
}

fn sample_image(id: u64) -> InlineImage {
    InlineImage {
        range: 0..0,
        id,
        width: 1,
        height: 1,
        rgba: Arc::from([255; 4]),
    }
}

async fn next_line(chat: &crate::Chat, expected: &str) -> Emotes {
    use tokio::time::{Duration, sleep, timeout};
    timeout(Duration::from_secs(1), async {
        loop {
            if let Some(Message::Danmaku { text, emotes, .. }) = chat.try_recv() {
                assert_eq!(text, expected);
                return emotes;
            }
            sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn mixed_douyu_waits_for_the_room_catalog() {
    use tokio::time::{Duration, sleep};
    let (chat, mut events, _cancel) = crate::Chat::channel();
    let (send, receive) = tokio::sync::mpsc::channel(crate::QUEUE);
    events.renderer = Some(send);
    let mixed = "[emot:dy比心][r:跳舞]";
    let frames = [mixed, "后续🙂"]
        .map(|text| {
            crate::douyu::fixture(&format!(
                "type@=chatmsg/rid@=42/nn@=访客/txt@={text}/dms@=1/"
            ))
        })
        .concat();
    crate::douyu::receive(&frames, 42, true, None, |msg| events.publish(msg)).unwrap();
    let catalog = Catalog::new(Site::Douyu, 42);
    let render = loader::run(
        Site::Douyu,
        catalog,
        &events,
        receive,
        |send| {
            tokio::spawn(async move {
                sleep(Duration::from_millis(50)).await;
                let table = Directory::Room.parse(&json!({"data":{"show":1,"emoList":[
                    {"eid":"r:跳舞","pic":"https://img.douyucdn.cn/demo.webp"}
                ]}}));
                let _ = send.send(table).await;
            });
        },
        |url| async move {
            sleep(Duration::from_millis(10)).await;
            let id = if url.ends_with("demo.webp") { 2 } else { 1 };
            (url, Some(sample_image(id)))
        },
    );
    let check = async {
        let first = next_line(&chat, mixed).await;
        let images = first.images.unwrap();
        assert_eq!(images.len(), 2);
        assert_eq!((images[0].id, images[1].id), (1, 2));
        assert!(first.blockable);
        assert!(next_line(&chat, "后续🙂").await.images.is_none());
    };
    tokio::select! { _ = render => panic!("renderer closed early"), _ = check => {} }
}

#[tokio::test(flavor = "current_thread")]
async fn stalled_directory_keeps_known_images_and_plain_messages_in_order() {
    let (chat, mut events, _cancel) = crate::Chat::channel();
    let (send, receive) = tokio::sync::mpsc::channel(crate::QUEUE);
    events.renderer = Some(send);
    let directory = std::cell::OnceCell::new();
    let render = loader::run(
        Site::Douyu,
        Catalog::new(Site::Douyu, 42),
        &events,
        receive,
        |send| {
            assert!(directory.set(send).is_ok());
        },
        |url| async move { (url, Some(sample_image(1))) },
    );
    let check = async {
        events.publish(sample_message("普通消息"));
        assert!(next_line(&chat, "普通消息").await.images.is_none());
        assert!(directory.get().is_none());
        let mixed = "[比心][r:未知]";
        events.publish(sample_message(mixed));
        events.publish(sample_message("后续"));
        let line = next_line(&chat, mixed).await;
        assert!(directory.get().is_some());
        assert!(!line.blockable);
        assert_eq!(line.images.unwrap()[0].range, 0.."[比心]".len());
        assert!(next_line(&chat, "后续").await.images.is_none());
    };
    tokio::select! { _ = render => panic!("renderer closed early"), _ = check => {} }
}

#[tokio::test(flavor = "current_thread")]
async fn failed_image_recovers_after_cooldown() {
    use tokio::time::{Duration, sleep};
    let (chat, mut events, _cancel) = crate::Chat::channel();
    let (send, receive) = tokio::sync::mpsc::channel(crate::QUEUE);
    events.renderer = Some(send);
    let requests = std::cell::Cell::new(0);
    let render = loader::run(Site::Bili, bili_catalog(), &events, receive, drop, |url| {
        let attempt = requests.get() + 1;
        requests.set(attempt);
        async move { (url, (attempt > 1).then(|| sample_image(2))) }
    });
    let check = async {
        let text = "[笑][笑]";
        for _ in 0..2 {
            events.publish(sample_message(text));
            assert!(next_line(&chat, text).await.images.is_none());
        }
        assert_eq!(requests.get(), 1);
        sleep(Duration::from_millis(2100)).await;
        events.publish(sample_message(text));
        let result = next_line(&chat, text).await;
        assert_eq!(requests.get(), 2);
        assert_eq!(result.images.unwrap().len(), 2);
    };
    tokio::select! { _ = render => panic!("renderer closed early"), _ = check => {} }
}

#[tokio::test(flavor = "current_thread")]
async fn partial_douyin_rtf_keeps_plain_text_and_aligns_images() {
    use crate::douyin::{
        decode_frame,
        fixtures::{blob, frame},
    };
    let image = [
        blob(1, b"https://p3.douyinpic.com/emoji.png"),
        blob(8, &blob(4, "[笑]".as_bytes())),
    ]
    .concat();
    let piece = blob(4, &blob(8, &blob(1, &image)));
    for (plain, count, expected) in [
        ("甲[笑]尾", 1, vec![(3, 8)]),
        ("甲[笑]中[笑]尾", 2, vec![(3, 8), (11, 16)]),
        ("[其他]", 1, vec![]),
        ("正文🙂", 1, vec![]),
    ] {
        let data = [
            blob(2, &blob(3, "访客".as_bytes())),
            blob(3, plain.as_bytes()),
            blob(22, &piece.repeat(count)),
        ]
        .concat();
        let msg = [blob(1, b"WebcastChatMessage"), blob(2, &data)].concat();
        let (chat, mut events, _cancel) = crate::Chat::channel();
        let (send, receive) = tokio::sync::mpsc::channel(crate::QUEUE);
        events.renderer = Some(send);
        let info = decode_frame(&frame(&blob(1, &msg)), |msg| {
            let Message::Danmaku { text, emotes, .. } = &msg else {
                panic!()
            };
            assert_eq!(text, plain);
            assert_eq!(
                emotes
                    .pending
                    .iter()
                    .map(|m| (m.range.start, m.range.end))
                    .collect::<Vec<_>>(),
                expected
            );
            events.publish(msg);
        })
        .unwrap();
        assert_eq!(info.delivered, 1);
        let run = loader::run(
            Site::Douyin,
            Catalog::new(Site::Douyin, 0),
            &events,
            receive,
            drop,
            |url| async move { (url, None) },
        );
        tokio::select! { _ = run => panic!(), result = next_line(&chat,plain) => assert!(result.images.is_none()) }
    }
}
