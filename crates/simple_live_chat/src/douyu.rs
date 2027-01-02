//! 斗鱼公开房间的 STT 访客订阅与 chatmsg，参照 UWP DouyuDanmaku.cs。
use crate::{Error, Message, protocol};

pub(crate) mod voice;

pub(super) fn registration(room: u64) -> [Vec<u8>; 3] {
    [
        packet(&format!("type@=loginreq/roomid@={room}/")),
        packet(&format!("type@=joingroup/rid@={room}/gid@=-9999/")),
        heartbeat(),
    ]
}

pub(super) fn heartbeat() -> Vec<u8> {
    packet("type@=mrkl/")
}

fn packet(body: &str) -> Vec<u8> {
    let length = (9 + body.len()) as u32;
    let mut packet = Vec::with_capacity(length as usize + 4);
    packet.extend_from_slice(&length.to_le_bytes());
    packet.extend_from_slice(&length.to_le_bytes());
    packet.extend_from_slice(&689u16.to_le_bytes());
    packet.extend_from_slice(&[0, 0]);
    packet.extend_from_slice(body.as_bytes());
    packet.push(0);
    packet
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Batch {
    pub registered: bool,
    pub activity: bool,
}

/// 只有服务端 loginres 确认访客握手。处理同一批中该确认之后的弹幕，
/// 不把心跳、其它广播或本端注册命令当登录成功。
pub(super) fn receive(
    input: &[u8],
    room: u64,
    registered: bool,
    mut voices: Option<&mut voice::Voices>,
    mut emit: impl FnMut(Message),
) -> Result<Batch, Error> {
    let mut batch = Batch {
        registered,
        activity: false,
    };
    packets(input, |body| {
        if let Some(message) =
            notification(body, room, &mut batch, voices.as_deref_mut(), &mut emit)?
        {
            emit(message);
        }
        Ok(())
    })?;
    Ok(batch)
}

pub(super) fn packets(
    mut input: &[u8],
    mut read: impl FnMut(&str) -> Result<(), Error>,
) -> Result<(), Error> {
    if input.is_empty() || input.len() > protocol::MAX_WIRE {
        return Err(Error::Protocol);
    }
    let mut count = 0;
    while !input.is_empty() {
        count += 1;
        if count > 2048 || input.len() < 13 || input[..4] != input[4..8] {
            return Err(Error::Protocol);
        }
        let length = u32::from_le_bytes(input[..4].try_into().unwrap()) as usize;
        // 服务端消息类型 690，小端序，两个标志位均为 0。
        if length < 9 || length > input.len() - 4 || input[8..12] != [0xb2, 2, 0, 0] {
            return Err(Error::Protocol);
        }
        let (packet, tail) = input.split_at(4 + length);
        input = tail;
        if packet.last() != Some(&0) {
            return Err(Error::Protocol);
        }
        // 其余广播无需构建树或递归解析 STT。
        if length <= 64 * 1024
            && let Ok(body) = std::str::from_utf8(&packet[12..packet.len() - 1])
        {
            read(body)?;
        }
    }
    Ok(())
}

// 解码一层 STT 后再按字符截断。大字段不再复制两次，@AS 应保留为字面的 @S。
fn unescape(value: &str, limit: usize) -> Option<String> {
    let mut chars = value.trim().chars().peekable();
    let decoded = std::iter::from_fn(|| {
        let c = chars.next()?;
        if c == '@' {
            if chars.next_if_eq(&'S').is_some() {
                return Some('/');
            }
            let _ = chars.next_if_eq(&'A');
        }
        Some(c)
    });
    protocol::clean_chars(decoded, limit)
}

fn notification(
    body: &str,
    room: u64,
    batch: &mut Batch,
    voices: Option<&mut voice::Voices>,
    emit: &mut impl FnMut(Message),
) -> Result<Option<Message>, Error> {
    let mut kind = "";
    let mut nick = "";
    let mut text = "";
    let mut color = "";
    let mut dms = false;
    let mut same_room = true;
    for field in body.split('/') {
        let Some((key, value)) = field.split_once("@=") else {
            continue;
        };
        match key {
            "type" => kind = value,
            "nn" => nick = value,
            "txt" => text = value,
            "col" => color = value,
            "dms" => dms = true,
            // 兼容旧版未附 rid 的推送。若明确给出，则每个字段都必须匹配规范房间号。
            "rid" => same_room &= crate::room_number(value) == Ok(room),
            _ => {}
        }
    }
    if kind == "error" {
        return Err(Error::Denied);
    }
    if matches!(kind, "chatmsg" | "voice_trlt" | "comm_chatmsg") && !same_room {
        return Ok(None);
    }
    if kind == "loginres" {
        batch.registered = true;
    } else if batch.registered && !kind.is_empty() {
        // 心跳或广播也说明推送仍在工作。空包、跳过的坏包和重复注册不续期。
        batch.activity = true;
        if matches!(kind, "comm_chatmsg" | "voice_trlt")
            && let Some(voices) = voices
        {
            voices.push(room, body, crate::client::unix_time(), |card| {
                emit(Message::Pinned(card))
            });
        }
    }
    // 保持 UWP 对缺少 dms 字段的机器人消息的过滤行为。
    if !batch.registered || kind != "chatmsg" || !dms {
        return Ok(None);
    }
    let (Some(user), Some(text)) = (unescape(nick, 64), unescape(text, 256)) else {
        return Ok(None);
    };
    let color = match color {
        "1" => 0xff0000,
        "2" => 0x1e87f0,
        "3" => 0x7ac84b,
        "4" => 0xff7f00,
        "5" => 0x9b39f4,
        "6" => 0xff69b4,
        _ => 0xffffff,
    };
    Ok(Some(Message::Danmaku {
        emotes: Default::default(),
        placement: crate::Placement::Scroll,
        user,
        text,
        color,
    }))
}

#[cfg(test)]
pub(super) fn fixture(body: &str) -> Vec<u8> {
    let mut packet = packet(body);
    packet[8..10].copy_from_slice(&690u16.to_le_bytes());
    packet
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_registration_and_pulse() {
        assert!(matches!(crate::Chat::douyu("-3"), Err(Error::InvalidRoom)));
        let [login, join, pulse] = registration(2);
        assert_eq!(&login[8..12], &[0xb1, 2, 0, 0]);
        assert_eq!(&login[12..], b"type@=loginreq/roomid@=2/\0");
        assert_eq!(&join[12..], b"type@=joingroup/rid@=2/gid@=-9999/\0");
        assert_eq!(&pulse[12..], b"type@=mrkl/\0");
    }

    #[test]
    fn multiple_messages_escapes_colors_and_uwp_filtering() {
        let batch = [
            fixture("type@=loginres/"),
            fixture("type@=chatmsg/nn@=无效/txt@=没有标记/"),
            fixture("type@=chatmsg/nn@=访客@A/txt@=甲@S乙@AS/dms@=1/col@=2/"),
        ]
        .concat();
        let mut received = Vec::new();
        let state = receive(&batch, 2, false, None, |message| received.push(message)).unwrap();
        assert!(state.registered && state.activity);
        assert_eq!(
            received,
            [Message::Danmaku {
                emotes: Default::default(),
                placement: crate::Placement::Scroll,
                user: "访客@".into(),
                text: "甲/乙@S".into(),
                color: 0x1e87f0
            }]
        );
    }

    #[test]
    fn stt_unescaping_is_single_pass_and_bounded_in_unicode_characters() {
        let long = format!(" {}尾 ", "🙂@AS@S".repeat(8000));
        for input in ["@S/@@A", "@A@S", "@A@AS", " @A🙂@S@S ", "@@@", " @", &long] {
            let previous = input.replace("@S", "/").replace("@A", "@");
            for limit in [1, 2, 64, 256] {
                assert_eq!(unescape(input, limit), protocol::clean(&previous, limit));
            }
        }
    }

    #[test]
    fn wrong_room_broadcast_cannot_keep_a_dead_subscription_alive() {
        let other = fixture("type@=chatmsg/rid@=7/dms@=1/nn@=模拟/txt@=消息/");
        let batch = receive(&other, 8, true, None, |_| unreachable!()).unwrap();
        assert!(!batch.activity);
    }

    #[test]
    fn skipped_bodies_and_duplicate_login_do_not_refresh_push_deadline() {
        let mut invalid_utf8 = fixture("type@=mrkl/");
        invalid_utf8[12] = 0xff;
        let skipped = [invalid_utf8, fixture("type@=loginres/"), fixture("")].concat();
        let batch = receive(&skipped, 2, true, None, |_| unreachable!()).unwrap();
        assert!(batch.registered && !batch.activity);
        let pulse = fixture("type@=mrkl/");
        assert!(
            receive(&pulse, 2, true, None, |_| unreachable!())
                .unwrap()
                .activity
        );
        assert!(
            !receive(&pulse, 2, false, None, |_| unreachable!())
                .unwrap()
                .activity
        );
    }

    #[test]
    fn explicit_denial_truncation_and_inconsistent_sizes() {
        assert_eq!(
            receive(&fixture("type@=error/"), 2, false, None, |_| unreachable!()),
            Err(Error::Denied)
        );
        let mut mismatch = fixture("type@=loginres/");
        mismatch[4] ^= 1;
        let mut truncated = fixture("type@=mrkl/");
        truncated.pop();
        for malformed in [
            vec![],
            vec![0; 13],
            mismatch,
            truncated,
            packet("type@=loginres/"),
        ] {
            assert_eq!(
                receive(&malformed, 2, false, None, |_| unreachable!()),
                Err(Error::Protocol)
            );
        }
    }
}
