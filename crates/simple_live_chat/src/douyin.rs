//! 抖音只读互动。字段号来自 AllLive.Core/Danmaku/Proto/douyin.proto。
//! 仅消费官方提供的访客端点，不访问旧版第三方签名服务，不读取浏览器凭据。
use crate::{Error, Message, protocol};
use flate2::read::GzDecoder;

mod fetch;
mod rich;
pub(super) use fetch::follow;

// 同一类型供站点解析和连接器使用，避免两处 URL 校验规则漂移。
pub(super) use simple_live_sites::DouyinChat as Endpoint;

// PushFrame.payloadType = "hb"，建立连接时立即发送，此后沿用 UWP 的 10 秒周期。
pub(super) const HEARTBEAT: &[u8] = b"\x3a\x02hb";

/// 仅返回处理计数和服务端的确认标记，不发送 ACK，不导出内部参数。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FrameInfo {
    pub delivered: usize,
    pub needs_ack: bool,
}

/// 解码有界的 PushFrame，支持明文及 gzip Response。
pub fn decode_frame(frame: &[u8], emit: impl FnMut(Message)) -> Result<FrameInfo, Error> {
    receive(frame, emit).map(|(summary, _)| summary)
}

pub(super) fn receive(
    frame: &[u8],
    mut emit: impl FnMut(Message),
) -> Result<(FrameInfo, Option<Vec<u8>>), Error> {
    if frame.len() > protocol::MAX_WIRE {
        return Err(Error::Protocol);
    }
    let mut fields = Fields(frame);
    let mut log_id = 0;
    let mut payload = None;
    let mut encoding = None;
    let mut kind = None;
    while let Some((tag, value)) = fields.next()? {
        match (tag, value) {
            (2, Value::Number(id)) => log_id = id,
            (6, Value::Bytes(value)) => encoding = Some(value),
            (7, Value::Bytes(value)) => kind = Some(value),
            (8, Value::Bytes(data)) => payload = Some(data),
            _ => {}
        }
    }
    if kind == Some(b"hb".as_slice()) && payload.is_none_or(<[u8]>::is_empty) {
        return Ok((FrameInfo::default(), None));
    }
    let raw = payload.filter(|v| !v.is_empty()).ok_or(Error::Protocol)?;
    let inflated;
    let response = if raw.starts_with(&[0x1f, 0x8b]) {
        inflated = protocol::inflate(GzDecoder::new(raw), protocol::MAX_INFLATED)?;
        inflated.as_slice()
    } else if matches!(
        encoding,
        None | Some(b"" | b"identity" | b"protobuf" | b"pb")
    ) {
        raw
    } else {
        return Err(Error::Protocol);
    };
    let batch = Batch::parse(response)?;
    let mut summary = FrameInfo {
        needs_ack: batch.ack,
        delivered: 0,
    };
    let ack = if summary.needs_ack {
        Some(acknowledge(log_id, batch.extension)?)
    } else {
        None
    };
    // 一个缺少用户信息的消息不应阻断同批次其它消息或对端回执。
    for envelope in batch.entries {
        if let Ok(Some(message)) = decode_message(envelope) {
            emit(message);
            summary.delivered += 1;
        }
    }
    Ok((summary, ack))
}

#[derive(Default)]
struct Batch<'a> {
    entries: Vec<&'a [u8]>,
    cursor: &'a [u8],
    interval_ms: u64,
    extension: &'a [u8],
    ack: bool,
}

impl<'a> Batch<'a> {
    fn parse(response: &'a [u8]) -> Result<Self, Error> {
        if response.len() > protocol::MAX_INFLATED {
            return Err(Error::Protocol);
        }
        let mut fields = Fields(response);
        let mut batch = Self::default();
        while let Some((tag, value)) = fields.next()? {
            match (tag, value) {
                (1, Value::Bytes(envelope)) => {
                    if batch.entries.len() == 2048 {
                        return Err(Error::Protocol);
                    }
                    batch.entries.push(envelope);
                }
                (2, Value::Bytes(bytes)) => batch.cursor = bytes,
                (3, Value::Number(ms)) => batch.interval_ms = ms,
                (5, Value::Bytes(bytes)) => batch.extension = bytes,
                (9, Value::Number(flag)) => batch.ack = flag != 0,
                _ => {}
            }
        }
        Ok(batch)
    }
}

fn acknowledge(log_id: u64, extension: &[u8]) -> Result<Vec<u8>, Error> {
    if extension.len() > 4096 || std::str::from_utf8(extension).is_err() {
        return Err(Error::Protocol);
    }
    // 分开写入 logId、payloadType 和 payload。旧代码的第二次 payloadType 赋值
    // 会覆盖 "ack"。internalExt 仅原样回送给本连接，不用于路由或显示。
    let mut out = Vec::with_capacity(20 + extension.len());
    out.push(2 << 3);
    put_varint(&mut out, log_id);
    out.extend_from_slice(b"\x3a\x03ack\x42");
    put_varint(&mut out, extension.len() as u64);
    out.extend_from_slice(extension);
    Ok(out)
}

fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 128 {
        out.push((value as u8 & 127) | 128);
        value >>= 7;
    }
    out.push(value as u8);
}

fn decode_message(envelope: &[u8]) -> Result<Option<Message>, Error> {
    match bytes(envelope, 1)? {
        b"WebcastChatMessage" => {
            let data = bytes(envelope, 2)?;
            let user = text(bytes(data, 2)?, 3, 64)?;
            let (content, emotes) = rich::content(data)?;
            Ok(Some(Message::Danmaku {
                emotes,
                placement: crate::Placement::Scroll,
                user,
                text: content,
                color: 0xffffff,
            }))
        }
        b"WebcastRoomUserSeqMessage" => {
            let mut fields = Fields(bytes(envelope, 2)?);
            let mut total = None;
            while let Some((tag, value)) = fields.next()? {
                match (tag, value) {
                    (3, Value::Number(users)) => {
                        return Ok(users.try_into().ok().map(Message::Popularity));
                    }
                    (7, Value::Number(users)) => total = users.try_into().ok(),
                    _ => {}
                }
            }
            Ok(total.map(Message::Popularity))
        }
        _ => Ok(None),
    }
}

fn text(data: &[u8], tag: u32, max: usize) -> Result<String, Error> {
    let s = std::str::from_utf8(bytes(data, tag)?).map_err(|_| Error::Protocol)?;
    protocol::clean(s, max).ok_or(Error::Protocol)
}

fn bytes(data: &[u8], tag: u32) -> Result<&[u8], Error> {
    let mut fields = Fields(data);
    while let Some((key, value)) = fields.next()? {
        if key == tag
            && let Value::Bytes(bytes) = value
        {
            return Ok(bytes);
        }
    }
    Err(Error::Protocol)
}

// 仅扫描所需的 proto3 字段，不递归构建无关的用户、礼物和图片对象。
enum Value<'a> {
    Number(u64),
    Bytes(&'a [u8]),
    Fixed,
}

struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, size: usize) -> Result<&'a [u8], Error> {
        let (value, rest) = self.0.split_at_checked(size).ok_or(Error::Protocol)?;
        self.0 = rest;
        Ok(value)
    }

    fn varint(&mut self) -> Result<u64, Error> {
        let mut n = 0;
        for shift in (0..64).step_by(7) {
            let b = self.take(1)?[0];
            if shift == 63 && b > 1 {
                return Err(Error::Protocol);
            }
            n |= u64::from(b & 127) << shift;
            if b < 128 {
                return Ok(n);
            }
        }
        Err(Error::Protocol)
    }

    fn next(&mut self) -> Result<Option<(u32, Value<'a>)>, Error> {
        if self.0.is_empty() {
            return Ok(None);
        }
        let key = u32::try_from(self.varint()?).map_err(|_| Error::Protocol)?;
        let tag = key >> 3;
        if tag == 0 {
            return Err(Error::Protocol);
        }
        let value = match key & 7 {
            0 => Value::Number(self.varint()?),
            1 => {
                self.take(8)?;
                Value::Fixed
            }
            2 => {
                let len = usize::try_from(self.varint()?).map_err(|_| Error::Protocol)?;
                Value::Bytes(self.take(len)?)
            }
            5 => {
                self.take(4)?;
                Value::Fixed
            }
            _ => return Err(Error::Protocol),
        };
        Ok(Some((tag, value)))
    }
}

#[cfg(test)]
pub(super) mod fixtures {
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    pub(crate) fn blob(tag: u8, data: &[u8]) -> Vec<u8> {
        let mut out = vec![];
        super::put_varint(&mut out, u64::from(tag) * 8 + 2);
        let mut n = data.len();
        while n > 127 {
            out.push((n as u8 & 127) | 128);
            n >>= 7;
        }
        out.push(n as u8);
        out.extend_from_slice(data);
        out
    }

    pub(crate) fn frame(response: &[u8]) -> Vec<u8> {
        let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
        gzip.write_all(response).unwrap();
        blob(8, &gzip.finish().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        fixtures::{blob, frame},
        *,
    };

    #[test]
    #[ignore = "公开房间匿名互动短测，可指定 SIMPLE_LIVE_DESKTOP_DOUYIN_ROOM，缺省取推荐页活跃房间"]
    fn online_public_room_handshake() {
        use crate::{Chat, State};
        use simple_live_sites::{Douyin, LiveSite};
        use std::{
            sync::atomic::AtomicBool,
            time::{Duration, Instant},
        };
        let id = std::env::var("SIMPLE_LIVE_DESKTOP_DOUYIN_ROOM").unwrap_or_else(|_| {
            Douyin::GUEST
                .recommend(1, &AtomicBool::new(false))
                .unwrap()
                .rooms
                .into_iter()
                .max_by_key(|room| room.online)
                .expect("empty directory")
                .id
        });
        let (_, endpoint) = Douyin::GUEST
            .start_with_interaction(&id, &AtomicBool::new(false))
            .unwrap_or_else(|e| panic!("playback={}", e.kind()));
        let chat = match endpoint {
            Some(simple_live_sites::Interaction::Douyin(endpoint)) => Chat::douyin_guest(&endpoint),
            Some(simple_live_sites::Interaction::DouyinFetch(guest)) => Chat::douyin_fetch(&guest),
            _ => panic!("interaction_endpoint=unavailable"),
        };
        let chat = chat.expect("无法启动匿名互动连接");
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut connected = false;
        let mut comments = 0;
        let mut popularity = 0;
        while Instant::now() < deadline {
            match chat.state() {
                State::Connected => connected = true,
                State::Failed(e) => panic!("handshake={e}"),
                _ => {}
            }
            for _ in 0..64 {
                match chat.try_recv() {
                    Some(Message::Danmaku { .. }) => comments += 1,
                    Some(Message::Popularity(_)) => popularity += 1,
                    Some(Message::SuperChat { .. } | Message::Pinned(_)) => {}
                    None => break,
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        eprintln!("connected={connected} comments={comments} popularity_updates={popularity}");
        assert!(connected, "未收到可验证的握手帧");
        assert!(comments > 0, "观察期内未收到普通聊天");
    }

    #[test]
    fn only_direct_room_bound_guest_endpoints() {
        let host = "webcast3-ws-web-lq.douyin.com";
        let endpoint = format!("wss://{host}/webcast/im/push/v2/?room_id=7");
        for invalid in [
            endpoint.replace("wss:", "ws:"),
            endpoint.replace(host, &format!("{host}.example")),
            endpoint.replace(host, &format!("name@{host}")),
            endpoint.replace(host, &format!("{host}:8443")),
            endpoint.replace("push", "other"),
            endpoint.replace("room_id", "web_rid"),
            endpoint.replace("room_id", "room%5fid"),
            endpoint.replace("=7", "=8"),
            format!("{endpoint}&room_id=7"),
            format!("{endpoint}&sessionId=x"),
            format!("{endpoint}#fragment"),
            format!("{endpoint}&x=\r\n"),
            format!("{endpoint}&x={}", "0".repeat(8192)),
        ] {
            assert!(Endpoint::new("7", &invalid).is_err());
        }
        assert!(Endpoint::new("7", &endpoint).is_ok());
        assert!(
            Endpoint::new(
                "7",
                &endpoint.replace(host, "webcast5-ws-web-lf.douyin.com")
            )
            .is_ok()
        );
    }

    #[test]
    fn receipt_echoes_only_the_matching_log_and_bounded_utf8_extension() {
        let ext = "测试".repeat(30);
        let response = [blob(5, ext.as_bytes()), vec![72, 1]].concat();
        let mut push = vec![0x10];
        push.extend([0xff; 9]);
        push.push(1);
        push.extend(frame(&response));
        let (_, ack) = receive(&push, |_| unreachable!()).unwrap();
        let ack = ack.unwrap();
        assert_eq!(ack[..11], push[..11]);
        assert_eq!(bytes(&ack, 7).unwrap(), b"ack");
        assert_eq!(bytes(&ack, 8).unwrap(), ext.as_bytes());
        let (_, ack) = receive(&frame(&blob(5, b"ignored")), |_| unreachable!()).unwrap();
        assert!(ack.is_none());
        for invalid in [vec![0xff], vec![0; 4097]] {
            let body = [blob(5, &invalid), vec![72, 1]].concat();
            assert!(matches!(
                receive(&frame(&body), |_| unreachable!()),
                Err(Error::Protocol)
            ));
        }
    }

    #[test]
    fn rich_chat_keeps_adjacent_images_and_ignores_body_urls() {
        let img = [
            blob(1, b"https://p3.douyinpic.com/emoji.png"),
            blob(8, &blob(4, "[笑]".as_bytes())),
        ]
        .concat();
        let piece = blob(4, &blob(8, &blob(1, &img)));
        let rtf = [
            blob(4, &blob(3, "甲🙂".as_bytes())),
            piece.clone(),
            piece,
            blob(4, &blob(3, "尾".as_bytes())),
        ]
        .concat();
        let (content, emotes) = rich::content(&blob(22, &rtf)).unwrap();
        assert_eq!(content, "甲🙂[笑][笑]尾");
        assert!(emotes.has_markers() && !emotes.blockable);
        let plain = blob(3, b"https://p3.douyinpic.com/emoji.png");
        assert!(
            !rich::content(&[plain, blob(22, &[255])].concat())
                .unwrap()
                .1
                .has_markers()
        );
    }
    #[test]
    fn decode_public_chat_and_room_count_from_local_data() {
        let user = blob(3, "测试".as_bytes());
        let content = [blob(2, &user), blob(3, "样本".as_bytes())].concat();
        let message = [blob(1, b"WebcastChatMessage"), blob(2, &content)].concat();
        let stats = [
            blob(1, b"WebcastRoomUserSeqMessage"),
            blob(2, &[56, 0xac, 2]),
        ]
        .concat();
        let response = [
            blob(1, &blob(1, b"WebcastChatMessage")),
            blob(1, &message),
            blob(1, &stats),
            blob(1, &blob(1, b"Unknown")),
            vec![72, 1],
        ]
        .concat();
        let mut messages = Vec::new();
        let summary = decode_frame(&frame(&response), |m| messages.push(m)).unwrap();
        assert_eq!(
            summary,
            FrameInfo {
                delivered: 2,
                needs_ack: true
            }
        );
        assert_eq!(
            messages,
            [
                Message::Danmaku {
                    emotes: Default::default(),
                    placement: crate::Placement::Scroll,
                    user: "测试".into(),
                    text: "样本".into(),
                    color: 0xffffff
                },
                Message::Popularity(300),
            ]
        );
    }

    #[test]
    fn plain_push_uses_current_count_and_ack() {
        let stats = [
            blob(1, b"WebcastRoomUserSeqMessage"),
            blob(2, &[56, 100, 24, 7]),
        ]
        .concat();
        let data = [blob(1, &stats), blob(5, b"context"), vec![72, 1]].concat();
        let push = [blob(6, b"protobuf"), blob(8, &data)].concat();
        let mut out = Vec::new();
        let (summary, ack) = receive(&push, |m| out.push(m)).unwrap();
        assert_eq!(out, [Message::Popularity(7)]);
        assert!(summary.needs_ack);
        assert_eq!(bytes(&ack.unwrap(), 8).unwrap(), b"context");
    }

    #[test]
    fn reject_bad_varint_lengths_and_gzip_expansion() {
        for data in [
            vec![0xff; 10],
            vec![66, 3, 0],
            blob(8, b"not-gzip"),
            frame(&[10, 0xff]),
            frame(&[10, 0].repeat(2049)),
            frame(&vec![0; protocol::MAX_INFLATED + 1]),
        ] {
            assert_eq!(
                decode_frame(&data, |_| unreachable!()),
                Err(Error::Protocol)
            );
        }
    }
}
