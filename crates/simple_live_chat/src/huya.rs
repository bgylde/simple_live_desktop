//! 仅实现 UWP HuyaDanmaku.JoinData、心跳和 HYDanmaku 的 7 / 22 推送。
//! Tars 字段号参见 AllLive.Core/Models/Tars/HYDanmaku.cs。
use crate::{Error, Message, protocol};
use simple_live_sites::SiteError;
pub(crate) mod headline;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) const HEARTBEAT: &[u8] = &[0, 20, 29, 0, 12, 44, 54, 0, 76];

/// 复用站点层的公开房间查询。异步操作超时或会话销毁时也取消阻塞适配器。
pub(super) async fn registration(room: u64) -> Result<Registration, Error> {
    struct Stop(Arc<AtomicBool>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }
    let stop = Stop(Arc::new(AtomicBool::new(false)));
    let cancel = stop.0.clone();
    let (ids, presenter) = tokio::task::spawn_blocking(move || {
        simple_live_sites::Huya::chat_channel(&room.to_string(), &cancel)
    })
    .await
    .map_err(|_| Error::Unavailable)?
    .map_err(|error| match error {
        SiteError::Network => Error::Network,
        SiteError::Timeout => Error::Timeout,
        SiteError::Forbidden | SiteError::RateLimited => Error::Denied,
        SiteError::NotFound | SiteError::Offline | SiteError::InvalidInput => Error::InvalidRoom,
        _ => Error::Protocol,
    })?;
    Ok(Registration {
        packet: join(ids)?,
        presenter,
    })
}

pub(super) struct Registration {
    pub packet: Vec<u8>,
    pub presenter: Option<u64>,
}

// 与 TarsOutputStream 一样选择能容纳正整数的最小有符号宽度。
fn integer(bytes: &mut Vec<u8>, tag: u8, n: u64) {
    let (ty, width) = match n {
        0 => (12, 0),
        1..=127 => (0, 1),
        128..=32767 => (1, 2),
        32768..=2147483647 => (2, 4),
        _ => (3, 8),
    };
    bytes.push((tag << 4) | ty);
    bytes.extend_from_slice(&n.to_be_bytes()[8 - width..]);
}

pub(super) fn join(ids: [u64; 3]) -> Result<Vec<u8>, Error> {
    if ids.iter().any(|&id| id == 0 || id > i64::MAX as u64) {
        return Err(Error::InvalidRoom);
    }
    let [presenter, channel, sub_channel] = ids;
    let mut body = Vec::with_capacity(36);
    integer(&mut body, 0, presenter);
    integer(&mut body, 1, 1);
    body.extend_from_slice(&[0x26, 0, 0x36, 0]);
    integer(&mut body, 4, channel);
    integer(&mut body, 5, sub_channel);
    integer(&mut body, 6, 0);
    integer(&mut body, 7, 0);
    let mut packet = vec![0, 1, 0x1d, 0];
    integer(&mut packet, 0, body.len() as u64);
    packet.extend(body);
    Ok(packet)
}

// 字段在输入切片中借用，遇到容器时先核对长度、深度，不按消息指定的长度申请内存。
enum Field<'a> {
    Integer(i64),
    Bytes(&'a [u8]),
    Record(&'a [u8]),
    List(&'a [u8]),
    Map(&'a [u8]),
    End,
    Other,
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (value, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(value)
    }

    fn header(&mut self) -> Option<(u8, u8)> {
        let b = self.take(1)?[0];
        let tag = if b >> 4 == 15 {
            self.take(1)?[0]
        } else {
            b >> 4
        };
        Some((tag, b & 15))
    }

    fn number(&mut self, ty: u8) -> Option<i64> {
        Some(match ty {
            0 => i64::from(self.take(1)?[0] as i8),
            1 => i64::from(i16::from_be_bytes(self.take(2)?.try_into().ok()?)),
            2 => i64::from(i32::from_be_bytes(self.take(4)?.try_into().ok()?)),
            3 => i64::from_be_bytes(self.take(8)?.try_into().ok()?),
            12 => 0,
            _ => return None,
        })
    }

    fn length(&mut self) -> Option<usize> {
        let (0, ty) = self.header()? else { return None };
        usize::try_from(self.number(ty)?).ok()
    }

    fn field(&mut self, depth: u8) -> Option<(u8, Field<'a>)> {
        if depth >= 12 {
            return None;
        }
        let (tag, ty) = self.header()?;
        let value = match ty {
            0..=3 | 12 => Field::Integer(self.number(ty)?),
            4 | 5 => {
                self.take(if ty == 4 { 4 } else { 8 })?;
                Field::Other
            }
            6 | 7 => {
                let size = if ty == 6 {
                    self.take(1)?[0] as usize
                } else {
                    u32::from_be_bytes(self.take(4)?.try_into().ok()?) as usize
                };
                Field::Bytes(self.take(size)?)
            }
            8 | 9 => {
                let count = self.length()?;
                if count > 1024 {
                    return None;
                }
                let values = self.0;
                let fields = if ty == 8 { count * 2 } else { count };
                for _ in 0..fields {
                    self.field(depth + 1)?;
                }
                if ty == 9 {
                    Field::List(&values[..values.len() - self.0.len()])
                } else {
                    Field::Map(&values[..values.len() - self.0.len()])
                }
            }
            10 => {
                let start = self.0;
                loop {
                    let len = start.len() - self.0.len();
                    if matches!(self.field(depth + 1)?.1, Field::End) {
                        break Field::Record(&start[..len]);
                    }
                }
            }
            11 => Field::End,
            13 => {
                if self.header()? != (0, 0) {
                    return None;
                }
                let size = self.length()?;
                Field::Bytes(self.take(size)?)
            }
            _ => return None,
        };
        Some((tag, value))
    }

    fn find(mut self, tag: u8) -> Option<Field<'a>> {
        loop {
            let (current, value) = self.field(0)?;
            if current == tag {
                return Some(value);
            }
            if current > tag || matches!(value, Field::End) {
                return None;
            }
        }
    }

    fn int(self, tag: u8) -> Option<i64> {
        match self.find(tag)? {
            Field::Integer(n) => Some(n),
            _ => None,
        }
    }

    fn bytes(self, tag: u8) -> Option<&'a [u8]> {
        match self.find(tag)? {
            Field::Bytes(bytes) => Some(bytes),
            _ => None,
        }
    }
}

mod emoticons;
pub(super) use emoticons::{emoticon_request, emoticons};

fn message(uri: i64, body: &[u8]) -> Option<Message> {
    match uri {
        1400 => {
            let Field::Record(sender) = Reader(body).find(0)? else {
                return None;
            };
            let color = match Reader(body).find(6) {
                Some(Field::Record(format)) => Reader(format).int(0),
                _ => None,
            }
            .filter(|n| (1..=0xffffff).contains(n))
            .unwrap_or(0xffffff);
            let user = std::str::from_utf8(Reader(sender).bytes(2)?).ok()?;
            let content = std::str::from_utf8(Reader(body).bytes(3)?).ok()?;
            Some(Message::Danmaku {
                emotes: Default::default(),
                placement: crate::Placement::Scroll,
                user: protocol::clean(user, 64)?,
                text: protocol::clean(content, 256)?,
                color: color as u32,
            })
        }
        8006 => Some(Message::Popularity(Reader(body).int(0)?.try_into().ok()?)),
        _ => None,
    }
}

fn command(input: &[u8]) -> Result<i64, Error> {
    if input.len() > protocol::MAX_WIRE {
        return Err(Error::Protocol);
    }
    let kind = Reader(input).int(0).ok_or(Error::Protocol)?;
    if kind == 2 {
        // WSRegisterRsp 内层 tag 0 是返回码，Tars 的 ZERO_TAG 也表示 0。
        let code = Reader(input)
            .bytes(1)
            .and_then(|body| Reader(body).int(0))
            .ok_or(Error::Protocol)?;
        if code != 0 {
            return Err(Error::Denied);
        }
    }
    Ok(kind)
}

pub(super) fn registered(input: &[u8]) -> Result<bool, Error> {
    Ok(command(input)? == 2)
}

pub(super) fn receive(
    input: &[u8],
    mut headlines: Option<&mut headline::Headlines>,
    mut emit: impl FnMut(Message),
) -> Result<(), Error> {
    let kind = command(input)?;
    if !matches!(kind, 7 | 22) {
        return Ok(());
    }
    let push = Reader(input).bytes(1).ok_or(Error::Protocol)?;
    let mut dispatch = |uri, data: &[u8]| {
        if let Some(item) = message(uri, data) {
            emit(item);
        } else if uri == headline::URI
            && let Some(board) = headlines.as_deref_mut()
        {
            board.push(kind, push, uri, data, crate::client::unix_time(), |card| {
                emit(Message::Pinned(card))
            });
        }
    };
    if kind == 7 {
        let uri = Reader(push).int(1).ok_or(Error::Protocol)?;
        let data = Reader(push).bytes(2).ok_or(Error::Protocol)?;
        dispatch(uri, data);
    } else {
        let Some(Field::List(items)) = Reader(push).find(1) else {
            return Err(Error::Protocol);
        };
        let mut reader = Reader(items);
        while !reader.0.is_empty() {
            let Some((_, Field::Record(item))) = reader.field(0) else {
                return Err(Error::Protocol);
            };
            if let (Some(uri), Some(data)) = (Reader(item).int(0), Reader(item).bytes(1)) {
                dispatch(uri, data);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blob(bytes: &mut Vec<u8>, tag: u8, data: &[u8]) {
        bytes.extend_from_slice(&[(tag << 4) | 13, 0, 0, data.len() as u8]);
        bytes.extend_from_slice(data);
    }

    fn push(kind: u8, data: &[u8]) -> Vec<u8> {
        let mut packet = vec![0, kind];
        blob(&mut packet, 1, data);
        packet
    }

    #[test]
    fn join_uses_compact_integers_zero_tags_and_empty_guest_fields() {
        assert_eq!(
            join([7, 300, 99]).unwrap(),
            [
                0, 1, 0x1d, 0, 0, 15, 0, 7, 0x10, 1, 0x26, 0, 0x36, 0, 0x41, 1, 44, 0x50, 99, 0x6c,
                0x7c
            ]
        );
        assert_eq!(join([0, 300, 99]), Err(Error::InvalidRoom));
        assert_eq!(join([1, u64::MAX, 99]), Err(Error::InvalidRoom));
        assert!(matches!(crate::Chat::huya("bad"), Err(Error::InvalidRoom)));
        for (room, channel) in [("bad", [7, 300, 99]), ("2", [7, 0, 99]), ("2", [7, 300, 0])] {
            assert!(matches!(
                crate::Chat::huya_channel(room, channel),
                Err(Error::InvalidRoom)
            ));
        }
    }

    #[test]
    fn registration_requires_an_explicit_success_code() {
        assert_eq!(registered(&push(2, &[0x0c])), Ok(true));
        assert_eq!(registered(&push(2, &[0, 0])), Ok(true));
        for kind in [1, 7, 21, 22] {
            assert_eq!(registered(&push(kind, &[0x0c])), Ok(false));
        }
        assert_eq!(registered(&push(2, &[0, 1])), Err(Error::Denied));
        assert_eq!(registered(&push(2, &[0, 255])), Err(Error::Denied));
        assert_eq!(registered(&push(2, &[0x1c])), Err(Error::Protocol));
        assert_eq!(registered(&[0, 2]), Err(Error::Protocol));
        assert_eq!(
            receive(&push(2, &[0, 1]), None, |_| unreachable!()),
            Err(Error::Denied)
        );
    }

    #[test]
    fn push_and_batched_items_decode_to_the_same_public_events() {
        // 纯本地样本，HYSender.NickName、Content、HYBulletFormat.FontColor。
        let notice = [
            0x0a, 0x0c, 0x1c, 0x26, 1, b'n', 0x0b, 0x36, 2, b'h', b'i', 0x6a, 2, 0, 0x11, 0x22,
            0x33, 0x0b,
        ];
        let mut packet = vec![0x0c, 0x11, 0x05, 0x78];
        blob(&mut packet, 2, &notice);
        let mut batch = vec![0x06, 0, 0x19, 0, 2, 0x0a, 1, 0x05, 0x78];
        blob(&mut batch, 1, &notice);
        batch.extend_from_slice(&[0x0b, 0x0a, 1, 0x1f, 0x46]);
        blob(&mut batch, 1, &[0, 12]);
        batch.push(0x0b);
        let mut events = Vec::new();
        receive(&push(7, &packet), None, |m| events.push(m)).unwrap();
        receive(&push(22, &batch), None, |m| events.push(m)).unwrap();
        let msg = Message::Danmaku {
            emotes: Default::default(),
            placement: crate::Placement::Scroll,
            user: "n".into(),
            text: "hi".into(),
            color: 0x112233,
        };
        assert_eq!(events, [msg.clone(), msg, Message::Popularity(12)]);
    }

    #[test]
    fn untrusted_tars_bounds() {
        for packet in [
            vec![],
            vec![0, 7, 0x1d, 0, 2, 0x7f, 0xff, 0xff, 0xff],
            push(22, &[0x19, 1, 0x7f, 0xff]),
            push(22, &[0x19, 0, 1, 0x0a]),
            push(22, &[0x0a; 128]),
        ] {
            assert_eq!(
                receive(&packet, None, |_| unreachable!()),
                Err(Error::Protocol)
            );
        }
    }
}
