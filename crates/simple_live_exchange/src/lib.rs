//! Simple Live 和 UWP 同步列表的值类型和边界。弹幕引擎仅使用常量，不引入 JSON 或网络代码。
#![forbid(unsafe_code)]

pub const MAX_KEYWORDS: usize = 256;
pub const KEYWORD_UNITS: usize = 64;
pub const KEYWORD_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum List {
    Favorites,
    History,
    Keywords,
}

pub fn valid_keyword(word: &str) -> bool {
    !word.trim().is_empty()
        && !word.chars().any(char::is_control)
        && word.encode_utf16().count() <= KEYWORD_UNITS
}

// 接受 UWP 的 yyyy-MM-dd HH:mm:ss.M 与带时区的历史时间，不推断时区。
#[cfg(feature = "serde_json")]
fn exchange_time(stamp: &str) -> Option<()> {
    if !(19..=35).contains(&stamp.len()) || !stamp.is_ascii() {
        return None;
    }
    let number = |s: &str| {
        if s.bytes().all(|c| c.is_ascii_digit()) {
            s.parse::<u16>().ok()
        } else {
            None
        }
    };
    let year = number(&stamp[..4])?;
    let days = match number(&stamp[5..7])? {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(400) || year.is_multiple_of(4) && !year.is_multiple_of(100) => 29,
        2 => 28,
        _ => return None,
    };
    if year == 0
        || &stamp[4..5] != "-"
        || &stamp[7..8] != "-"
        || !matches!(&stamp[10..11], " " | "T")
        || &stamp[13..14] != ":"
        || &stamp[16..17] != ":"
        || !(1..=days).contains(&number(&stamp[8..10])?)
        || number(&stamp[11..13])? >= 24
        || number(&stamp[14..16])? >= 60
        || number(&stamp[17..19])? >= 60
    {
        return None;
    }
    let mut tail = &stamp[19..];
    if let Some(fraction) = tail.strip_prefix('.') {
        tail = fraction.trim_start_matches(|c: char| c.is_ascii_digit());
        if !(1..=9).contains(&(fraction.len() - tail.len())) {
            return None;
        }
    }
    if matches!(tail, "" | "Z") {
        return Some(());
    }
    // SyncVM 在接收历史时调用 DateTime.Parse，时区偏移最多为 ±14:00。
    if tail.len() != 6 || !tail.starts_with(['+', '-']) || &tail[3..4] != ":" {
        return None;
    }
    let hours = number(&tail[1..3])?;
    let minutes = number(&tail[4..])?;
    (minutes < 60 && hours * 60 + minutes <= 14 * 60).then_some(())
}

#[cfg(feature = "serde_json")]
pub fn valid_tag_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 512 && !name.chars().any(char::is_control)
}

#[cfg(feature = "serde_json")]
fn valid_key(site: &str, room: &str) -> bool {
    matches!(site, "bilibili" | "huya" | "douyu" | "douyin")
        && (1..=512).contains(&room.len())
        && room
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

#[cfg(feature = "serde_json")]
mod tags;
#[cfg(feature = "serde_json")]
pub use tags::{FollowTag, decode_tag, valid_tags};

/// Simple Live 关注或历史记录。局域网和 WebDAV 整份替换共用此严格检查。
/// 只读导入预览由存储层逐行处理，可以跳过未知记录。
#[cfg(feature = "serde_json")]
pub fn valid_room_item(row: &serde_json::Value, list: List) -> bool {
    let date = match list {
        List::Favorites => "addTime",
        List::History => "updateTime",
        List::Keywords => return false,
    };
    let fields = ["siteId", "roomId", "id", "userName", "face", date];
    let (Some(obj), Some(site), Some(room)) = (
        row.as_object(),
        row["siteId"].as_str(),
        row["roomId"].as_str(),
    ) else {
        return false;
    };
    if obj
        .keys()
        .any(|k| !fields.contains(&k.as_str()) && !(list == List::Favorites && k == "tag"))
        || (!row["tag"].is_null() && !row["tag"].as_str().is_some_and(valid_tag_name))
        || !valid_key(site, room)
        || row["id"] != format!("{site}_{room}")
        || row[date].as_str().and_then(exchange_time).is_none()
    {
        return false;
    }
    [("userName", 512), ("face", 4096)]
        .into_iter()
        .all(|(key, limit)| {
            row[key].is_null()
                || row[key]
                    .as_str()
                    .is_some_and(|s| s.len() <= limit && !s.chars().any(char::is_control))
        })
}

#[cfg(feature = "serde_json")]
pub struct Keywords {
    pub words: Vec<String>,
    pub duplicates: usize,
}

/// 交换时不能像编辑框一样截断，否则会生成原用户未设置的更宽匹配词。
#[cfg(feature = "serde_json")]
pub fn decode_keywords(bytes: &[u8]) -> Option<Keywords> {
    if !(2..=KEYWORD_BYTES).contains(&bytes.len()) {
        return None;
    }
    let input: Vec<String> =
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)).ok()?;
    let mut words = Vec::new();
    let count = input.len();
    for word in input {
        if !valid_keyword(&word) {
            return None;
        }
        let trimmed = word.trim();
        if words.iter().any(|w| w == trimmed) {
            continue;
        }
        if words.len() == MAX_KEYWORDS {
            return None;
        }
        words.push(trimmed.to_owned());
    }
    Some(Keywords {
        duplicates: count - words.len(),
        words,
    })
}

#[cfg(all(test, feature = "serde_json"))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exchange_dates_match_syncvm_and_reject_invalid_history_before_transfer() {
        let mut item = json!({"siteId":"huya", "roomId":"007", "id":"huya_007",
            "userName":"测试", "face":null});
        for stamp in [
            "2000-02-29 00:00:00.2",
            "2026-12-31 23:59:59.12",
            "2026-03-17T12:34:56.123456789Z",
            "2026-03-17T12:34:56-14:00",
            "2026-03-17T12:34:56+13:59",
        ] {
            item["updateTime"] = stamp.into();
            assert!(valid_room_item(&item, List::History));
            assert!(!valid_room_item(&item, List::Favorites));
            assert!(!valid_room_item(&item, List::Keywords));
        }
        for stamp in [
            "1900-02-29 00:00:00.2",
            "2024-04-31 12:34:56",
            "2024-04-30 24:00:00",
            "2024-04-30 12:34:56.",
            "2024-04-30T12:34:56+13:60",
            "2024-04-30T12:34:56-14:01",
            "2024-04-30T12:34:56+21:00",
            "2024-04-30T12:34:56+00:一",
        ] {
            item["updateTime"] = stamp.into();
            assert!(!valid_room_item(&item, List::History));
        }
    }

    #[test]
    fn flutter_favorite_tag_is_optional_and_never_a_history_field() {
        let mut item = json!({"siteId":"huya","roomId":"a_b","id":"huya_a_b",
            "userName":"甲","face":"","addTime":"2026-06-01 12:00:00.123456","tag":"游戏"});
        assert!(valid_room_item(&item, List::Favorites));
        for tag in [
            json!(""),
            json!("a\nb"),
            json!("a".repeat(513)),
            json!({}),
            json!(42),
        ] {
            item["tag"] = tag;
            assert!(!valid_room_item(&item, List::Favorites));
        }
        item["tag"] = serde_json::Value::Null;
        assert!(valid_room_item(&item, List::Favorites));
        item["updateTime"] = item.as_object_mut().unwrap().remove("addTime").unwrap();
        assert!(!valid_room_item(&item, List::History));
        item.as_object_mut().unwrap().remove("tag");
        assert!(valid_room_item(&item, List::History));
    }

    #[test]
    fn shared_limits_reject_invalid_types_overflow_and_surrogate_truncation() {
        let k = decode_keywords("\u{feff}[\" 甲 \",\"甲\",\"乙\"]".as_bytes()).unwrap();
        assert_eq!(k.words, ["甲", "乙"]);
        assert_eq!(k.duplicates, 1);
        for s in [
            json!([{}]),
            json!([false]),
            json!(["  "]),
            json!(["a\nb"]),
            json!(["🦀".repeat(33)]),
            json!(
                (0..=MAX_KEYWORDS)
                    .map(|i| i.to_string())
                    .collect::<Vec<_>>()
            ),
        ] {
            assert!(decode_keywords(s.to_string().as_bytes()).is_none());
        }
        assert!(decode_keywords(json!(["🦀".repeat(32)]).to_string().as_bytes()).is_some());
        assert!(decode_keywords(&vec![b' '; KEYWORD_BYTES + 1]).is_none());
    }
}
