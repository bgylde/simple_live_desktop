//! B 站直播间二进制协议。单个 WebSocket 消息可串联多个变长包。
use crate::{Error, Message};
use serde_json::Value;
use std::io::Read;

const HEADER: usize = 16;
pub(super) const MAX_WIRE: usize = 1024 * 1024;
pub(super) const MAX_INFLATED: usize = 2 * MAX_WIRE;
const MAX_JSON: usize = 64 * 1024;
const MAX_PACKETS: usize = 2048;

/// 客户端声明的压缩格式与包头版本是两个独立字段。收包仍按实际帧头解析。
#[derive(Default, Clone, Copy)]
pub(super) enum Wire {
    #[default]
    Current,
    #[cfg(test)]
    Uwp,
}

impl Wire {
    fn header(self) -> u16 {
        match self {
            Self::Current => 1,
            #[cfg(test)]
            Self::Uwp => 0,
        }
    }

    pub(super) fn registration(self, room: u64, uid: u64, key: &str, buvid: &str) -> Vec<u8> {
        let compression = match self {
            Self::Current => 3,
            #[cfg(test)]
            Self::Uwp => 2,
        };
        let auth = serde_json::json!({
            "uid": uid, "roomid": room, "protover": compression,
            "key": key, "platform": "web", "type": 2, "buvid": buvid,
        });
        encode(self.header(), 7, auth.to_string().as_bytes())
    }
}

#[cfg(test)]
pub(super) fn packet(op: u32, body: &[u8]) -> Vec<u8> {
    encode(1, op, body)
}

fn encode(version: u16, op: u32, body: &[u8]) -> Vec<u8> {
    let len = HEADER + body.len();
    let mut bytes = Vec::with_capacity(len);
    bytes.extend_from_slice(&(len as u32).to_be_bytes());
    bytes.extend_from_slice(&(HEADER as u16).to_be_bytes());
    bytes.extend_from_slice(&version.to_be_bytes());
    bytes.extend_from_slice(&op.to_be_bytes());
    bytes.extend_from_slice(&1_u32.to_be_bytes());
    bytes.extend_from_slice(body);
    bytes
}

#[derive(Default)]
pub(super) struct Decoder {
    wire: Wire,
    pub(super) authenticated: bool,
    heartbeat: bool,
    remaining: usize,
    packets: usize,
    #[cfg(test)]
    pub(super) counts: NotificationCounts,
}

// 仅测试版使用。区分无推送、缺少弹幕和无法解析，不保留上游命令、字段或文本。
#[cfg(test)]
#[derive(Debug, Default)]
pub(super) struct NotificationCounts {
    binary: usize,
    auth: usize,
    pulses: usize,
    zlib: usize,
    brotli: usize,
    unknown_ops: usize,
    total: usize,
    invalid_json: usize,
    danmaku: usize,
    invalid_user: usize,
    invalid_text: usize,
    extended_cmd: usize,
    interaction: usize,
    statistics: usize,
    dm_v2: usize,
    other_dm: usize,
    info_arrays: usize,
}

#[cfg(test)]
impl NotificationCounts {
    fn record(&mut self, notification: Option<&Value>) {
        self.total += 1;
        let Some(object) = notification else {
            self.invalid_json += 1;
            return;
        };
        let command = object["cmd"].as_str().unwrap_or_default();
        self.dm_v2 += usize::from(object["dm_v2"].is_string());
        self.info_arrays += usize::from(object["info"].is_array());
        match command.split(':').next().unwrap_or_default() {
            "DANMU_MSG" => {
                self.danmaku += 1;
                self.invalid_user += usize::from(label(&object["info"][2][1], 64).is_none());
                self.invalid_text += usize::from(label(&object["info"][1], 256).is_none());
            }
            _ if command.contains("DANMU_MSG") => self.extended_cmd += 1,
            _ if command.contains("DANMU") || command.starts_with("DM_") => self.other_dm += 1,
            "INTERACT_WORD" | "INTERACT_WORD_V2" | "SEND_GIFT" | "LIKE_INFO_V3_CLICK" => {
                self.interaction += 1
            }
            "ONLINE_RANK_COUNT"
            | "WATCHED_CHANGE"
            | "LIKE_INFO_V3_UPDATE"
            | "ROOM_REAL_TIME_MESSAGE_UPDATE" => self.statistics += 1,
            _ => {}
        }
    }
}

#[cfg(test)]
#[test]
fn notification_diagnostics_distinguish_empty_from_unreadable_without_text() {
    use serde_json::json;
    let mut counts = NotificationCounts::default();
    counts.record(None);
    counts.record(Some(&json!({"cmd":"OTHER"})));
    counts.record(Some(
        &json!({"cmd":"DANMU_MSG:5","info":[[],"手写测试内容",[]]}),
    ));
    counts.record(Some(
        &json!({"cmd":"DANMU_MSG","info":[[],"",[0,"合成昵称"]]}),
    ));
    assert_eq!(
        (counts.total, counts.invalid_json, counts.danmaku),
        (4, 1, 2)
    );
    assert_eq!((counts.invalid_user, counts.invalid_text), (1, 1));
    assert!(!format!("{counts:?}").contains("合成昵称"));
}

impl Decoder {
    pub(super) fn new(wire: Wire) -> Self {
        Self {
            wire,
            ..Self::default()
        }
    }

    pub(super) fn pulse(&self) -> Vec<u8> {
        encode(self.wire.header(), 2, &[])
    }

    /// 返回本次是否收到心跳回应。只接受一层压缩，共享解压预算和包数上限。
    pub(super) fn receive(
        &mut self,
        bytes: &[u8],
        mut emit: impl FnMut(Message),
    ) -> Result<bool, Error> {
        if bytes.len() > MAX_WIRE {
            return Err(Error::Protocol);
        }
        #[cfg(test)]
        {
            self.counts.binary += 1;
        }
        self.heartbeat = false;
        self.remaining = MAX_INFLATED;
        self.packets = 0;
        self.parse(bytes, false, &mut emit)?;
        Ok(self.heartbeat)
    }

    fn parse(
        &mut self,
        mut bytes: &[u8],
        inflated: bool,
        emit: &mut impl FnMut(Message),
    ) -> Result<(), Error> {
        if bytes.is_empty() {
            return Err(Error::Protocol);
        }
        while !bytes.is_empty() {
            self.packets += 1;
            if self.packets > MAX_PACKETS || bytes.len() < HEADER {
                return Err(Error::Protocol);
            }
            let size = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
            let offset = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
            let version = u16::from_be_bytes([bytes[6], bytes[7]]);
            let op = u32::from_be_bytes(bytes[8..12].try_into().unwrap());
            #[cfg(test)]
            match (op, version) {
                (8, _) => self.counts.auth += 1,
                (3, _) => self.counts.pulses += 1,
                (5, 2) => self.counts.zlib += 1,
                (5, 3) => self.counts.brotli += 1,
                (5, _) => {}
                _ => self.counts.unknown_ops += 1,
            }
            if offset < HEADER || offset > size || size > bytes.len() {
                return Err(Error::Protocol);
            }
            let body = &bytes[offset..size];
            bytes = &bytes[size..];
            match (op, version) {
                (8, 0 | 1) => {
                    let reply = json(body).ok_or(Error::Protocol)?;
                    if reply["code"].as_i64() != Some(0) {
                        return Err(Error::Denied);
                    }
                    self.authenticated = true;
                }
                (3, 0 | 1) if self.authenticated => {
                    let count = u32::from_be_bytes(body.try_into().map_err(|_| Error::Protocol)?);
                    self.heartbeat = true;
                    emit(Message::Popularity(count));
                }
                (5, 0 | 1) => {
                    // 站点有时把通知与认证结果放在同一批。仅丢弃确认前的通知，
                    // 保留后续认证包和确认后的真实弹幕。
                    if self.authenticated {
                        self.notifications(body, emit)?;
                    }
                }
                (5, 2 | 3) if !inflated => {
                    let out = if version == 2 {
                        inflate(flate2::read::ZlibDecoder::new(body), self.remaining)?
                    } else {
                        // 禁止 Brotli 的大窗口扩展及 WBITS > 22，避免小包要求巨大字典。
                        let first = *body.first().ok_or(Error::Protocol)?;
                        if first == 0x11 || matches!(first & 0x0f, 0x0d | 0x0f) {
                            return Err(Error::Protocol);
                        }
                        inflate(
                            brotli_decompressor::Decompressor::new(body, 4096),
                            self.remaining,
                        )?
                    };
                    self.remaining -= out.len();
                    // UWP 同样支持解压后直接是 JSON 文本的通知。
                    // 合法内层包不超过 2 MiB，因此大端长度的首字节只可能是 0。
                    let text = out.trim_ascii_start();
                    if text.first() == Some(&b'{') {
                        if self.authenticated {
                            self.notifications(text, emit)?;
                        }
                    } else {
                        self.parse(&out, true, emit)?;
                    }
                }
                (5, _) => return Err(Error::Protocol),
                _ => {}
            }
        }
        Ok(())
    }

    fn notifications(
        &mut self,
        mut body: &[u8],
        emit: &mut impl FnMut(Message),
    ) -> Result<(), Error> {
        // 换行、缩进可以在 JSON 内部出现，不能逐行把嵌套对象当成顶层命令。
        // 每条都在固定窗口内读取完整 JSON，第二条起计入外层的同一包数预算。
        let mut first = true;
        while let Some(start) = body.iter().position(|b| *b > 0x20) {
            body = &body[start..];
            if !first {
                self.packets += 1;
                if self.packets > MAX_PACKETS {
                    return Err(Error::Protocol);
                }
            }
            first = false;
            let window = &body[..body.len().min(MAX_JSON)];
            let mut values = serde_json::Deserializer::from_slice(window).into_iter::<Value>();
            let value = values.next().and_then(Result::ok);
            let tail = &body[values.byte_offset()..];
            if value.is_some() && tail.iter().find(|b| **b != b' ').is_none_or(|b| *b < 0x20) {
                self.deliver(value.as_ref(), emit);
                body = tail;
                continue;
            }
            // 损坏或超限的对象只能在不可能属于合法 JSON 的控制字符后重新同步。
            // 纯文本坏行则仍能按 UWP 的换行分隔恢复后续通知。
            self.deliver(None, emit);
            let structured = matches!(body[0], b'{' | b'[');
            let Some(end) = body
                .iter()
                .position(|b| *b < 0x20 && !(structured && b.is_ascii_whitespace()))
            else {
                break;
            };
            body = &body[end + 1..];
        }
        Ok(())
    }

    fn deliver(&mut self, value: Option<&Value>, emit: &mut impl FnMut(Message)) {
        #[cfg(test)]
        self.counts.record(value);
        if let Some(message) = value.and_then(notification) {
            emit(message);
        }
    }
}

pub(super) fn inflate(reader: impl Read, limit: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| Error::Protocol)?;
    if out.len() > limit {
        return Err(Error::Protocol);
    }
    Ok(out)
}

fn json(bytes: &[u8]) -> Option<Value> {
    if bytes.len() > MAX_JSON {
        return None;
    }
    serde_json::from_slice(bytes).ok()
}

fn label(value: &Value, max: usize) -> Option<String> {
    clean(value.as_str()?, max)
}

pub(super) fn clean(value: &str, max: usize) -> Option<String> {
    clean_chars(value.trim().chars(), max)
}

pub(super) fn clean_chars(chars: impl Iterator<Item = char>, max: usize) -> Option<String> {
    let mut out = String::new();
    for c in chars.take(max) {
        if !c.is_control() && !matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
            out.push(c);
        }
    }
    (!out.trim().is_empty()).then_some(out)
}

fn number(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn rgb(value: &Value) -> Option<u32> {
    let digits = value.as_str()?.strip_prefix('#')?;
    (digits.len() == 6).then(|| u32::from_str_radix(digits, 16).ok())?
}

/// 直播推送的 data 和进房快照的 data.list[] 使用同一结构。
pub(super) fn super_chat(data: &Value) -> Option<Message> {
    let start_time = number(&data["start_time"])?;
    let end_time = number(&data["end_time"])?;
    // 两个时间均为 Unix 秒。拒绝反序、零值及把毫秒时间当作秒的异常记录。
    if start_time == 0 || end_time <= start_time || end_time > 253_402_300_799 {
        return None;
    }
    Some(Message::SuperChat {
        id: number(&data["id"]).filter(|id| *id > 0),
        avatar: data["user_info"]["face"]
            .as_str()
            .and_then(crate::NoticeAvatar::parse),
        user: label(&data["user_info"]["uname"], 64)?,
        text: label(&data["message"], 512)?,
        price: number(&data["price"])?.try_into().ok()?,
        start_time,
        end_time,
        color: rgb(&data["background_color"]).unwrap_or(0x1565c0),
        bottom_color: rgb(&data["background_bottom_color"]).unwrap_or(0x0d47a1),
    })
}

fn notification(obj: &Value) -> Option<Message> {
    match obj["cmd"].as_str()?.split(':').next()? {
        "DANMU_MSG" => {
            let info = &obj["info"];
            let color = number(&info[0][3])
                .filter(|n| (1..=0xffffff).contains(n))
                .unwrap_or(0xffffff);
            let text = label(&info[1], 256)?;
            Some(Message::Danmaku {
                emotes: crate::emotes::bilibili(&info[0], &text),
                placement: match number(&info[0][1]) {
                    Some(4) => crate::Placement::Bottom,
                    Some(5) => crate::Placement::Top,
                    _ => crate::Placement::Scroll,
                },
                user: label(&info[2][1], 64)?,
                text,
                color: color as u32,
            })
        }
        "SUPER_CHAT_MESSAGE" => super_chat(&obj["data"]),
        _ => None,
    }
}
