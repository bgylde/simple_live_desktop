use super::*;
use serde_json::json;

fn connected(room: u64) -> Voices {
    let mut voices = Voices::new(room);
    let queue = voices.connect();
    voices.finish(&queue, None, 1000, |_| panic!()).unwrap();
    voices
}

const COMM: &str = "type@=comm_chatmsg/btype@=voiceDanmu/rid@=7/vrid@=41/chatmsg@=nn@A=甲@Stxt@A=精彩@AS继续@S/cprice@=3000/cet@=45/danmucr@=2/";
const VOICE: &str =
    "type@=voice_trlt/mtype@=2/list@=vrId@A=41@Sun@A=乙@SrealPrice@A=0@SetimeV2@A=1050@S/";

#[test]
fn voice_and_broadcast_upgrade_once_with_original_expiry() {
    let mut session = connected(7);
    let mut cards = vec![];
    for (now, body) in [(1000, VOICE), (1010, COMM), (1020, VOICE), (1030, COMM)] {
        session.push(7, body, now, |c| cards.push(c));
    }
    assert_eq!(cards.len(), 2);
    assert!(cards[0].placeholder && !cards[1].placeholder);
    assert_eq!(cards[0].text, PLACEHOLDER);
    assert_eq!(cards[1].text, "精彩/继续");
    assert_eq!(cards[1].user, "乙");
    assert_eq!(cards[1].amount.label(), "免费");
    assert_eq!(
        (cards[1].display_from, cards[1].end_time),
        (1000, Some(1050))
    );
    assert!(session.take_due(Instant::now()).is_none());
}

#[test]
fn invalid_input_does_not_reserve_id_and_room_sessions_are_isolated() {
    let mut session = connected(7);
    for body in [
        COMM.replace("rid@=7/", ""),
        COMM.replace("rid@=7/", "rid@=8/"),
        COMM.replace("rid@=7/", "rid@=07/"),
        format!("rid@=8/{COMM}"),
        COMM.replace("voiceDanmu", "other"),
        COMM.replace("精彩@AS继续", "  "),
        COMM.replace("comm_chatmsg", "chatmsg"),
        VOICE.replace("mtype@=2", "mtype@=1"),
        VOICE.replace("mtype@=2", "mtype@=3"),
        format!("rid@=8/{VOICE}"),
        VOICE.replace("un@A=乙", "rid@A=8"),
    ] {
        session.push(7, &body, 1000, |_| panic!());
    }
    for mut room in [session, connected(7)] {
        let mut cards = vec![];
        room.push(7, COMM, 1000, |c| cards.push(c));
        room.push(7, VOICE, 1001, |_| panic!());
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].id.as_deref(), Some("41"));
        assert_eq!(cards[0].amount.label(), "¥30");
        assert_eq!(cards[0].bottom_color, 0xd64545);
        assert_eq!(cards[0].end_time, Some(1045));
    }
}

#[test]
fn reconnect_queue_fills_gaps_without_extending_duplicates() {
    let mut room = connected(7);
    let mut cards = vec![];
    room.push(7, COMM, 1000, |c| cards.push(c));
    let response = json!({"error":0,"data":[
        "bad", {"voiceRecordId":41, "content":"重复"}, {"content":"缺少ID"},
        {"voiceRecordId":42, "rid":"8", "content":"串房"},
        {"voiceRecordId":42, "content":"   "},
        json!({"voiceRecordId":"42", "userNick":"乙", "content":"补录", "expireV2At":1010, "hoverTime":90}).to_string(),
        {"voiceRecordId":43, "content":"已过期", "price":99, "expireV2At":999}
    ]});
    for now in [1002, 1005] {
        let queue = room.connect();
        room.finish(&queue, Some(&response), now, |c| cards.push(c))
            .unwrap();
    }
    assert_eq!(cards.len(), 3);
    assert_eq!(cards[1].text, "补录");
    assert_eq!(cards[1].amount.label(), "高能留言");
    assert_eq!(cards[1].end_time, Some(1010));
    assert_eq!(cards[2].end_time, Some(999));
    assert_eq!(cards[2].amount.label(), "¥0.99");
    let queue = room.connect();
    assert_eq!(
        room.finish(&queue, Some(&json!({"error":-1})), 1005, |_| panic!()),
        Err(Error::Denied)
    );
    let queue = room.connect();
    room.finish(
        &queue,
        Some(&json!({"error":"0","data":[]})),
        1005,
        |_| panic!(),
    )
    .unwrap();
}

#[test]
fn detail_matches_requested_id_and_room_and_preserves_source_fields() {
    let mut room = connected(7);
    let mut cards = vec![];
    let queue = json!({"error":0,"data":[{"voiceRecordId":"41", "content":"", "userNick":"队列昵称", "hoverTime":60}, {"voiceRecordId":42}]});
    let snapshot = room.connect();
    room.finish(&snapshot, Some(&queue), 1000, |c| cards.push(c))
        .unwrap();
    let batch = room.take_due(Instant::now()).unwrap();
    assert_eq!(batch.ids, ["41", "42"]);
    assert!(room.take_due(Instant::now()).is_none());
    let response = json!({"error":0,"data":{"recordList":[
        {"voiceRecordId":41, "content":"其它房间", "rid":8},
        {"vrId":43, "content":"批次外"},
        {"voiceRecordId":"41", "rid":7,"content":"转写", "userNick":"详情昵称", "realPrice":3050}
    ]}});
    room.push(7, &VOICE.replace("41", "43"), 1000, |_| {});
    room.finish(&batch, Some(&response), 1001, |c| cards.push(c))
        .unwrap();
    assert_eq!(
        room.finish(&batch, Some(&response), 1002, |_| panic!()),
        Err(Error::Cancelled)
    );
    assert_eq!(cards.len(), 3);
    assert_eq!(cards[2].text, "转写");
    assert_eq!(cards[2].user, "队列昵称");
    assert_eq!(cards[2].amount.label(), "¥30.5");
    assert_eq!(
        (cards[2].display_from, cards[2].end_time),
        (1000, Some(1060))
    );
    assert_eq!(cards[2].bottom_color, cards[0].bottom_color);
}

#[test]
fn retries_stop_until_update_and_late_detail_cannot_replace_transcript() {
    let mut room = connected(7);
    room.push(7, VOICE, 1000, |_| {});
    for _ in 0..4 {
        let batch = room
            .take_due(Instant::now() + Duration::from_secs(6))
            .unwrap();
        assert_eq!(batch.ids, ["41"]);
        room.finish(&batch, None, 1001, |_| panic!()).unwrap();
    }
    assert!(
        room.take_due(Instant::now() + Duration::from_secs(6))
            .is_none()
    );
    room.push(
        7,
        &VOICE.replace("mtype@=2", "mtype@=3"),
        1010,
        |_| panic!(),
    );
    let batch = room.take_due(Instant::now()).unwrap();
    assert_eq!(batch.ids, ["41"]);
    let mut cards = vec![];
    let items = json!([{"vrId":41,"content":"转写完成"}]).to_string();
    let body = format!("type@=voice_trlt/mtype@=3/list@={}/", json!(items));
    room.push(7, &body, 1011, |c| cards.push(c));
    room.finish(
        &batch,
        Some(&json!({"error":0,"data":{"recordList":[{"vrId":41,"content":"迟到"}]}})),
        1012,
        |_| panic!(),
    )
    .unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].text, "转写完成");
    assert_eq!(cards[0].end_time, Some(1050));
}

#[test]
fn missing_live_ids_are_independent_and_memory_is_bounded() {
    let mut room = connected(7);
    let mut count = 0;
    for _ in 0..2 {
        room.push(7, &COMM.replace("vrid@=41/", ""), 1000, |c| {
            assert!(c.id.is_none());
            count += 1;
        });
    }
    assert_eq!(count, 2);
    for id in 1..=MAX_IDS + 1 {
        room.push(7, &VOICE.replace("41", &id.to_string()), 1000, |_| {});
    }
    assert_eq!(room.seen.len(), MAX_IDS);
    assert!(!room.seen.contains_key("1"));
    room.prune(Instant::now() + WINDOW);
    assert!(room.seen.is_empty() && room.order.is_empty());
}

#[test]
fn host_room_binding_and_opaque_ids_are_checked_before_deduplication() {
    let mut room = connected(7);
    let mut cards = vec![];
    room.push(8, VOICE, 1000, |_| panic!());
    room.push(8, COMM, 1000, |_| panic!());
    room.push(7, "type@=voice_trlt/list@=[{}]/", 1000, |_| panic!());
    for id in ["41", "041", "voice-41", "18446744073709551616", "41"] {
        room.push(7, &COMM.replace("41", id), 1000, |c| cards.push(c));
    }
    let queue = json!({"error":0, "data":[{"voiceRecordId":"voice-41","content":"精彩/继续"}]});
    let snapshot = room.connect();
    room.finish(&snapshot, Some(&queue), 1001, |_| panic!())
        .unwrap();
    assert_eq!(
        cards
            .iter()
            .map(|c| c.id.as_deref().unwrap())
            .collect::<Vec<_>>(),
        ["41", "041", "voice-41", "18446744073709551616"]
    );
    assert!(cards.iter().all(|c| c.active(1044) && !c.active(1045)));
}

#[test]
fn recovery_is_bound_to_the_connection_and_only_one_batch_can_run() {
    let mut room = Voices::new(7);
    let old = room.connect();
    let queue = room.connect();
    let data = json!({"error":0, "data":(1..=61).map(|id| json!({"voiceRecordId":id})).collect::<Vec<_>>()});
    for stale in [old, Voices::new(8).connect(), Voices::new(7).connect()] {
        assert_eq!(
            room.finish(&stale, Some(&data), 1000, |_| panic!()),
            Err(Error::Cancelled)
        );
    }
    let mut count = 0;
    room.finish(&queue, Some(&data), 1000, |_| count += 1)
        .unwrap();
    assert_eq!(count, 61);
    assert_eq!(
        room.finish(&queue, Some(&data), 1001, |_| panic!()),
        Err(Error::Cancelled)
    );
    let first = room.take_due(Instant::now()).unwrap();
    assert_eq!(first.ids.len(), 60);
    assert_eq!(first.room, 7);
    assert!(room.next_due().is_none());
    assert!(room.take_due(Instant::now()).is_none());
    room.disconnect();
    let reply = json!({"error":0,"data":{"recordList":[{"vrId":1,"content":"旧正文"}]}});
    assert_eq!(
        room.finish(&first, Some(&reply), 1002, |_| panic!()),
        Err(Error::Cancelled)
    );
    room.push(7, COMM, 1002, |_| panic!());
    assert!(room.next_due().is_none());
    let reconnect = room.connect();
    room.finish(&reconnect, Some(&data), 1003, |_| panic!())
        .unwrap();
    let retry = room.take_due(Instant::now()).unwrap();
    assert_eq!(retry.ids, first.ids);
    assert_eq!(
        room.finish(&first, Some(&reply), 1004, |_| panic!()),
        Err(Error::Cancelled)
    );
    room.finish(&retry, None, 1005, |_| panic!()).unwrap();
    let last = room.take_due(room.next_due().unwrap()).unwrap();
    assert_eq!(last.ids, ["61"]);
}

#[test]
fn missing_and_invalid_expiry_do_not_create_a_countdown() {
    let mut room = connected(7);
    let mut cards = vec![];
    room.push(7, &COMM.replace("cet@=45/", ""), 1000, |c| cards.push(c));
    let queue = room.connect();
    let data = json!({"error":0,"data":[
        {"voiceRecordId":42,"hoverTime":0},
        {"voiceRecordId":43,"expireV2At":1_800_000_000_000_u64,"hoverTime":60},
        {"voiceRecordId":44,"hoverTime":u64::MAX},
        {"voiceRecordId":45,"price":u64::MAX}
    ]});
    room.finish(&queue, Some(&data), 1000, |c| cards.push(c))
        .unwrap();
    assert_eq!(cards.len(), 5);
    assert!(
        cards
            .iter()
            .all(|c| c.end_time.is_none() && !c.active(1000))
    );
    assert_eq!(cards[4].amount.label(), "¥184467440737095516.15");
}
