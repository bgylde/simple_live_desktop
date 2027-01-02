//! 斗鱼高能广播、语音增量和列表共用的 STT / JSON 字段。
use super::{Amount, Card, Error, PLACEHOLDER};
use crate::protocol;
use serde_json::{Map, Value};

pub(super) fn data(response: &Value) -> Result<&Value, Error> {
    if number(&response["error"]) != Some(0) {
        return Err(Error::Denied);
    }
    response.get("data").ok_or(Error::Protocol)
}

// 每层只解一次，不能把内嵌 chatmsg 中的 @AS 提前解成斜杠。
pub(super) fn stt(body: &str) -> Option<Value> {
    let mut fields = Map::new();
    for part in body.split('/').filter(|s| !s.is_empty()) {
        let (key, value) = part.split_once("@=")?;
        if fields.contains_key(key) || fields.len() >= 256 {
            return None;
        }
        fields.insert(
            key.into(),
            Value::String(value.replace("@S", "/").replace("@A", "@")),
        );
    }
    (!fields.is_empty()).then_some(Value::Object(fields))
}

pub(super) fn entries(raw: &Value) -> Option<Vec<Value>> {
    let mut value = raw.clone();
    for _ in 0..2 {
        let Some(encoded) = value.as_str() else { break };
        let Ok(decoded) = serde_json::from_str(encoded) else {
            break;
        };
        value = decoded;
    }
    let items = match value {
        Value::Array(items) if items.len() <= 256 => items,
        Value::Object(_) | Value::String(_) => vec![value],
        _ => return None,
    };
    let mut result = Vec::new();
    for item in items {
        if result.len() >= 256 {
            return None;
        }
        if item.is_object() {
            result.push(item);
            continue;
        }
        let Some(text) = item.as_str() else { continue };
        if let Ok(row @ Value::Object(_)) = serde_json::from_str(text) {
            result.push(row);
        } else {
            let decoded = if !text.contains("@=") && text.contains("@A=") {
                text.replace("@S", "/").replace("@A", "@")
            } else {
                text.to_owned()
            };
            for row in decoded.split("//").filter_map(stt) {
                if result.len() >= 256 {
                    return None;
                }
                result.push(row);
            }
        }
    }
    Some(result)
}

pub(super) fn number(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

pub(super) fn id_string(value: &Value) -> Option<String> {
    if let Some(n) = value.as_u64() {
        return (n > 0).then(|| n.to_string());
    }
    let id = value.as_str()?;
    // 详情接口使用逗号分隔的 recordIdList，原始 ID 中不能混入分隔符。
    (!id.is_empty()
        && id != "0"
        && id != "null"
        && id.len() <= 128
        && !id.contains([',', '/', '&', '='])
        && !id.chars().any(|c| c.is_control() || c.is_whitespace()))
    .then(|| id.to_owned())
}

pub(super) fn record_id(item: &Value) -> Option<String> {
    id_string(item.get("voiceRecordId").unwrap_or(&item["vrId"]))
}

pub(super) fn belongs(item: &Value, room: u64) -> bool {
    match &item["rid"] {
        Value::Null => true,
        Value::String(id) => id.is_empty() || crate::room_number(id) == Ok(room),
        value => value.as_u64() == Some(room),
    }
}

pub(super) fn label(item: &Value, keys: &[&str], limit: usize) -> Option<String> {
    keys.iter()
        .find_map(|key| protocol::clean(item[*key].as_str()?, limit).filter(|s| s != "null"))
}

pub(super) fn user(item: &Value) -> String {
    label(item, &["un", "nn", "userNick", "nickname", "name"], 64)
        .unwrap_or_else(|| "神秘人".into())
}

pub(super) fn voice_text(item: &Value) -> Option<String> {
    label(item, &["content", "txt", "text", "msg", "danmu", "dn"], 512)
}

pub(super) fn price(item: &Value, real: &str, listed: &str) -> Option<u64> {
    if item[real].is_null() {
        number(&item[listed])
    } else {
        number(&item[real])
    }
}

pub(super) fn deadline(now: u64, absolute: Option<u64>, seconds: Option<u64>) -> Option<u64> {
    let end = match absolute {
        Some(end) if end > 0 => end,
        _ => now.checked_add(seconds.filter(|s| *s > 0)?)?,
    };
    // 已过期的增量仍可进历史，不能回退到默认时长重新悬浮。
    (end <= 253_402_300_799).then_some(end)
}

pub(super) fn voice_card(item: &Value, id: Option<String>, now: u64, queue: bool) -> Option<Card> {
    if queue
        && item["content"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.trim().is_empty())
    {
        return None;
    }
    let text = match voice_text(item) {
        Some(text) => text,
        None if id.is_some() => PLACEHOLDER.into(),
        None => return None,
    };
    let expires = if queue {
        number(&item["expireV2At"])
    } else {
        None
    };
    let stay = number(&item["stime"]);
    let hover = number(&item["hoverTime"]);
    let seconds = if queue {
        hover.or(stay)
    } else {
        stay.or(hover)
    };
    let end = deadline(now, expires.or_else(|| number(&item["etimeV2"])), seconds);
    Some(make_card(
        item,
        id,
        text,
        price(item, "realPrice", "price"),
        now,
        end,
        None,
    ))
}

pub(super) fn make_card(
    item: &Value,
    id: Option<String>,
    text: String,
    cents: Option<u64>,
    now: u64,
    end_time: Option<u64>,
    color: Option<u64>,
) -> Card {
    let bottom_color: u32 = match color {
        Some(1) => 0x2a60b2,
        Some(2) => 0xd64545,
        Some(3) => 0xf0a83c,
        _ => match cents.unwrap_or_default() {
            200_000.. => 0xa0228c,
            100_000.. => 0xd64545,
            50_000.. => 0xe8722c,
            10_000.. => 0xf0a83c,
            5_000.. => 0x00aeec,
            _ => 0x2a60b2,
        },
    };
    let tint = |channel: u32| (channel * 18 + 255 * 82 + 50) / 100;
    let color = tint(bottom_color >> 16) << 16
        | tint(bottom_color >> 8 & 255) << 8
        | tint(bottom_color & 255);
    Card {
        id,
        user: user(item),
        placeholder: text == PLACEHOLDER,
        text,
        amount: Amount::DouyuCents(cents),
        display_from: now,
        end_time,
        color,
        bottom_color,
    }
}
