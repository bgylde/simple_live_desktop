use super::*;

const GROUP: &[u8] = b"\x46\x07live:42";
const ID: u64 = 2_100_000_000_000_000_001;

fn panel(id: u64, text: &str, remaining: i8, cost: Option<i32>) -> Vec<u8> {
    let mut row = vec![0x19, 0, 1, 0x0a, 0x0a];
    string(&mut row, 1, "观众 &amp; 朋友".as_bytes());
    integer(&mut row, 3, 999);
    row.push(0x0b);
    string(&mut row, 1, text.as_bytes());
    integer(&mut row, 2, 99999);
    integer(&mut row, 4, 60);
    row.extend([0x50, remaining as u8]);
    integer(&mut row, 9, id);
    integer(&mut row, 11, 2);
    if let Some(cost) = cost {
        row.push(0xc2);
        row.extend(cost.to_be_bytes());
    }
    row.extend([0xd0, 0xff, 0x0b]);
    row
}

fn response(panel: &[u8], code: &[u8]) -> Vec<u8> {
    // 真实 WUP 样例有两个参数，空键返回值在 tRsp 之前。
    let mut args = vec![0x08, 0, 2, 6, 0];
    blob(&mut args, 1, &[0x0c]);
    string(&mut args, 0, b"tRsp");
    let mut body = vec![0x0a, 0x1a];
    body.extend_from_slice(panel);
    body.extend([0x0b, 0x0b]);
    blob(&mut args, 1, &body);
    let mut bytes = vec![0, 0, 0, 0, 0x10, 3, 0x2c, 0x3c, 0x40, 1];
    string(&mut bytes, 5, b"wupui");
    string(&mut bytes, 6, METHOD);
    blob(&mut bytes, 7, &args);
    bytes.extend([0x8c, 0x98, 0x0c, 0xa8, 0, 1]);
    string(&mut bytes, 0, b"STATUS_RESULT_CODE");
    string(&mut bytes, 1, code);
    let size = bytes.len() as u32;
    bytes[..4].copy_from_slice(&size.to_be_bytes());
    bytes
}

pub(crate) fn snapshot() -> Vec<u8> {
    response(&panel(ID, "面板", 12, Some(150)), b"0")
}

pub(crate) fn push_frame(command: u8, group: &[u8], offset: u64) -> Vec<u8> {
    let data = panel(ID + offset, "实时", 25, None);
    let mut push = Vec::new();
    if command == 7 {
        integer(&mut push, 1, URI as u64);
        blob(&mut push, 2, &data);
        string(&mut push, 4, group);
    } else {
        string(&mut push, 0, group);
        push.extend([0x19, 0, 2, 0x0a]);
        integer(&mut push, 0, URI as u64);
        blob(&mut push, 1, &data);
        push.extend([0x0b, 0x0a]);
        integer(&mut push, 0, 8006);
        blob(&mut push, 1, &[0, 12]);
        push.push(0x0b);
    }
    let mut packet = vec![0, command];
    blob(&mut packet, 1, &push);
    packet
}

#[test]
fn request_is_anonymous_and_group_uses_only_the_presenter() {
    assert!(Headlines::new(0).is_none());
    assert!(Headlines::new(u64::MAX).is_none());
    let mut room = Headlines::new(7_654_321_090).unwrap();
    let packet = room.request();
    assert_eq!(
        u32::from_be_bytes(packet[..4].try_into().unwrap()) as usize,
        packet.len()
    );
    let req = &packet[4..];
    assert_eq!(Reader(req).int(1), Some(3));
    assert_eq!(Reader(req).int(8), Some(8000));
    assert_eq!(Reader(req).bytes(6).unwrap(), b"getHeadLineMessageBoard");
    let args = Reader(req).bytes(7).unwrap();
    let encoded = map_value(Reader(args), 0, b"tReq").unwrap().unwrap();
    let Some(Field::Record(body)) = Reader(encoded).find(0) else {
        panic!()
    };
    assert_eq!(Reader(body).int(0), Some(7_654_321_090));
    assert_eq!(Reader(body).int(3), Some(0));
    assert_eq!(Reader(body).int(4), Some(10));
    let Some(Field::Record(user)) = Reader(body).find(2) else {
        panic!()
    };
    assert_eq!(Reader(user).int(0), Some(0));
    assert_eq!(Reader(user).bytes(3).unwrap(), b"webh5&0.1.0&websocket");
    assert_eq!(Reader(user).bytes(4).unwrap(), b"");
    let frame = room.subscription();
    assert_eq!(Reader(&frame).int(0), Some(16));
    let groups = Reader(&frame).bytes(1).unwrap();
    let Some(Field::List(list)) = Reader(groups).find(0) else {
        panic!()
    };
    let mut list = Reader(list);
    assert!(matches!(
        list.field(0),
        Some((0, Field::Bytes(b"live:7654321090")))
    ));
    assert!(list.0.is_empty());
}

#[test]
fn snapshot_and_push_share_ids_but_other_rooms_and_empty_panels_do_not_consume_them() {
    let panel = panel(ID, "加油 &lt;3 &#x21;", 12, Some(150));
    let good = response(&panel, b"0");
    let mut room = Headlines::new(42).unwrap();
    room.subscription();
    let mut cards = vec![];
    for group in [None, Some(b"live:43".as_slice()), Some(b"chat:42")] {
        let mut push = vec![];
        if let Some(group) = group {
            string(&mut push, 4, group);
        }
        room.push(7, &push, URI, &panel, 1000, |_| panic!());
    }
    room.push(7, GROUP, 1400, &panel, 1000, |_| panic!());
    let other = Headlines::new(43).unwrap().request();
    let request = room.request();
    assert_eq!(
        room.initial(&other, &good, 1000, |_| panic!()),
        Err(Error::Cancelled)
    );
    assert!(
        room.initial(&request, &response(&panel, b"-1"), 1000, |_| panic!())
            .is_err()
    );
    let request = room.request();
    assert!(
        room.initial(&request, &good[1..], 1000, |_| panic!())
            .is_err()
    );
    let request = room.request();
    room.initial(&request, &good, 1000, |c| cards.push(c))
        .unwrap();
    room.push(7, GROUP, URI, &[0x19, 0x0c, 0x2c], 1001, |_| panic!());
    room.push(7, GROUP, URI, &panel, 1011, |_| panic!());
    assert_eq!(cards.len(), 1);
    let card = &cards[0];
    assert_eq!(card.id, Some(ID.to_string()));
    assert_eq!(card.user, "观众 & 朋友");
    assert_eq!(card.text, "加油 <3 !");
    assert_eq!(card.amount.label(), "1.5虎牙币");
    assert_eq!((card.display_from, card.end_time), (952, Some(1012)));
    assert_eq!(card.bottom_color, 0x7c3aed);
    assert!(card.active(1011));
    assert!(!card.active(1012));
    room.disconnect();
    room.subscription();
    let retry = room.request();
    room.initial(&retry, &good, 1013, |_| panic!()).unwrap();
    let mut next = Headlines::new(42).unwrap();
    next.subscription();
    next.push(7, GROUP, URI, &panel, 1001, |c| cards.push(c));
    let request = next.request();
    next.initial(&request, &good, 1002, |_| panic!()).unwrap();
    assert_eq!(cards.len(), 2);
}

#[test]
fn expired_invalid_and_missing_amounts_are_distinct() {
    let mut room = Headlines::new(42).unwrap();
    room.subscription();
    for invalid in [
        panel(0, "内容", 12, None),
        panel(ID, " ", 12, None),
        panel(ID, "内容", 0, None),
        panel(ID, "内容", -1, None),
        vec![0x19, 0, 1, 0x0a],
    ] {
        room.push(7, GROUP, URI, &invalid, 1000, |_| panic!());
    }
    let mut cards = vec![];
    for (index, cost) in [None, Some(-1), Some(0), Some(101), Some(100)]
        .into_iter()
        .enumerate()
    {
        let row = panel(ID + index as u64, "内容", 90, cost);
        room.push(7, GROUP, URI, &row, 1000, |c| cards.push(c));
    }
    assert!(
        cards
            .iter()
            .all(|c| c.display_from == 1000 && c.end_time == Some(1060))
    );
    assert_eq!(
        cards.iter().map(|c| c.amount.label()).collect::<Vec<_>>(),
        ["上头条", "上头条", "0虎牙币", "1.01虎牙币", "1虎牙币"]
    );
}

#[test]
fn single_and_batched_push_route_by_outer_group_and_keep_distinct_ids() {
    let mut room = Headlines::new(42).unwrap();
    room.subscription();
    let mut cards = vec![];
    let mut single = vec![0x0c];
    let first = panel(ID, "相同内容", 30, None);
    integer(&mut single, 1, URI as u64);
    blob(&mut single, 2, &first);
    string(&mut single, 4, b"live:42");
    room.push(22, &single, URI, &first, 1000, |_| panic!());
    room.push(7, &single, URI, &first, 1000, |c| cards.push(c));

    let mut batch = Vec::new();
    string(&mut batch, 0, b"live:42");
    batch.extend([0x19, 0, 3]);
    for payload in [vec![0x19], first, panel(ID + 1, "相同内容", 12, None)] {
        batch.push(0x0a);
        integer(&mut batch, 0, URI as u64);
        blob(&mut batch, 1, &payload);
        batch.push(0x0b);
    }
    let Some(Field::List(items)) = Reader(&batch).find(1) else {
        panic!()
    };
    let mut rows = Reader(items);
    while !rows.0.is_empty() {
        let Some((_, Field::Record(item))) = rows.field(0) else {
            panic!()
        };
        let uri = Reader(item).int(0).unwrap();
        let payload = Reader(item).bytes(1).unwrap();
        room.push(7, &batch, uri, payload, 1001, |_| panic!());
        room.push(22, &batch, uri, payload, 1001, |c| cards.push(c));
    }
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0].id, Some(ID.to_string()));
    assert_eq!(cards[1].id, Some((ID + 1).to_string()));
    assert_eq!(
        (cards[0].end_time, cards[1].end_time),
        (Some(1030), Some(1013))
    );
}

#[test]
fn wup_is_bound_to_one_connection_even_for_the_same_presenter() {
    let mut room = Headlines::new(42).unwrap();
    room.subscription();
    let old = room.request();
    let reply = response(&panel(ID, "当前头条", 12, None), b"0");
    room.disconnect();
    assert_eq!(
        room.initial(&old, &reply, 1001, |_| panic!()),
        Err(Error::Cancelled)
    );
    room.push(
        7,
        GROUP,
        URI,
        &panel(ID, "关闭后", 12, None),
        1001,
        |_| panic!(),
    );
    room.subscription();
    let active = room.request();
    let other_room = Headlines::new(42).unwrap().request();
    for stale in [old, other_room] {
        assert_eq!(active, stale);
        assert_eq!(
            room.initial(&stale, &reply, 1001, |_| panic!()),
            Err(Error::Cancelled)
        );
    }
    let mut cards = vec![];
    room.initial(&active, &reply, 1002, |card| cards.push(card))
        .unwrap();
    assert_eq!(
        room.initial(&active, &reply, 1003, |_| panic!()),
        Err(Error::Cancelled)
    );
    assert_eq!(cards.len(), 1);
    assert!(cards[0].active(1013));
    assert!(!cards[0].active(1014));
}
