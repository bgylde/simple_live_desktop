//! Simple Live 和 UWP 同步列表的值类型和边界。弹幕引擎仅使用常量，不引入 JSON 或网络代码。
#![forbid(unsafe_code)]

pub mod share;

pub const MAX_KEYWORDS: usize = 256;
pub const KEYWORD_UNITS: usize = 64;
pub const KEYWORD_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum List {
    Favorites,
    History,
    Keywords,
}

/// 旧 Flutter 的 userName 和 face 必须是字符串。单个空格表示缺省，保留 "" 表示明确清空。
pub const MISSING_ROOM_TEXT: &str = " ";

/// 仅用于对外写出。原始记录仍需先按来源格式校验，不能用占位符掩盖类型错误。
pub fn export_photo(raw: Option<&str>) -> &str {
    raw.and_then(exchange_photo).unwrap_or(MISSING_ROOM_TEXT)
}

/// 列表交换只保留头像路径。尺寸后缀中的 @ 可以保留，不能导出 HTTP 身份信息。
/// None 表示丢弃不可交换的地址，只有明确提供空字符串才表示清空。
pub fn exchange_photo(raw: &str) -> Option<&str> {
    if raw.is_empty() {
        return Some("");
    }
    let value = raw.split(['?', '#']).next().unwrap_or_default().trim();
    if value.is_empty() || value.len() > 2048 || value.chars().any(char::is_control) {
        return None;
    }
    let has_user = |s: &str| {
        s.trim_start_matches(['/', '\\'])
            .split(['/', '\\'])
            .next()
            .is_some_and(|authority| authority.contains('@'))
    };
    let host_path = value.split_once(':').map_or(value, |(scheme, rest)| {
        if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
            rest
        } else {
            value
        }
    });
    // 图片代理可将源地址嵌入自己的路径，不能只核对代理的主机名。
    if has_user(host_path) || value.split("://").skip(1).any(has_user) {
        return None;
    }
    Some(value)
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

/// Flutter ZIP 的列表外层对象。保留数组原文供逐条检查，拒绝重复 data 键和位置数组。
#[cfg(feature = "serde_json")]
pub fn backup_list(bytes: &[u8]) -> Option<&str> {
    #[derive(serde::Deserialize)]
    struct Envelope<'a> {
        #[serde(borrow)]
        data: &'a serde_json::value::RawValue,
    }

    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return None;
    }
    let list = serde_json::from_slice::<Envelope<'_>>(bytes)
        .ok()?
        .data
        .get();
    list.starts_with('[').then_some(list)
}

/// 解码一条关注或历史记录。先按解转义后的字段名检查重复，再由调用方校验列表格式。
/// 旧版导入允许缺少部分字段，不能在这里直接套用整表替换的严格约定。
#[cfg(feature = "serde_json")]
pub fn decode_room_row(raw: &str) -> Option<serde_json::Value> {
    use serde::de::{Deserializer, Error, MapAccess, Visitor};
    use serde_json::{Map, Value};

    struct RoomRow;
    impl<'de> Visitor<'de> for RoomRow {
        type Value = Value;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("关注或历史记录对象")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<Value, A::Error> {
            let mut row = Map::new();
            while let Some(name) = fields.next_key::<String>()? {
                if row.contains_key(&name) {
                    return Err(A::Error::custom("房间记录有重复字段"));
                }
                // 已知字段只接受标量。先检查原始类型，避免 serde_json 的内部标记
                // 将特殊对象解释成字符串或 null，从而绕过后续的整表校验。
                let value = if matches!(
                    name.as_str(),
                    "siteId"
                        | "roomId"
                        | "id"
                        | "userName"
                        | "face"
                        | "tag"
                        | "addTime"
                        | "updateTime"
                ) {
                    let raw = fields.next_value::<&serde_json::value::RawValue>()?.get();
                    if raw.starts_with(['{', '[']) {
                        return Err(A::Error::custom("房间字段不能是对象或数组"));
                    }
                    serde_json::from_str(raw).map_err(A::Error::custom)?
                } else {
                    fields.next_value()?
                };
                row.insert(name, value);
            }
            Ok(Value::Object(row))
        }
    }

    if raw.len() > 64 * 1024 {
        return None;
    }
    let mut de = serde_json::Deserializer::from_str(raw);
    let row = de.deserialize_map(RoomRow).ok()?;
    de.end().ok()?;
    Some(row)
}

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
    fn avatar_paths_keep_size_but_discard_query_fragment_and_user_info() {
        assert_eq!(
            exchange_photo(" https://images.invalid/a@128w?variant=1#size "),
            Some("https://images.invalid/a@128w")
        );
        assert_eq!(
            exchange_photo("//example.invalid/name#anchor"),
            Some("//example.invalid/name")
        );
        for url in [
            " https:////user@example.invalid/p",
            " //user@example.invalid/a.jpg",
            "ftp://user@example.invalid/img",
            "https://proxy.invalid/resize/https://user@example.invalid/p",
            "  ",
            "?size=1",
            r"HTTPS:\\user@example.invalid\profile",
            "https://user@example.invalid/a://b",
            "https://example.invalid/a\nb",
        ] {
            assert_eq!(exchange_photo(url), None);
        }
        assert_eq!(exchange_photo(""), Some(""));
        assert!(exchange_photo(&"x".repeat(2049)).is_none());
    }

    #[test]
    fn exported_photos_distinguish_missing_or_discarded_values_from_explicit_clears() {
        for face in [None, Some(" "), Some("//user@example.invalid/a")] {
            let exported = export_photo(face);
            assert_eq!(exported, " ");
            assert_eq!(exchange_photo(exported), None);
        }
        assert_eq!(export_photo(Some("")), "");
        assert_eq!(
            export_photo(Some("//images.invalid/a@128w?size=1")),
            "//images.invalid/a@128w"
        );
    }

    #[test]
    fn room_row_requires_one_bounded_object_with_unique_decoded_fields() {
        assert_eq!(
            decode_room_row(r#" {"room\u0049d":7,"userName":"甲","extra":null} "#),
            Some(json!({"roomId":7,"userName":"甲","extra":null}))
        );
        for raw in [
            r#"{"roomId":null,"roomId":"42"}"#,
            r#"{"roomId":"42","room\u0049d":"42"}"#,
            r#"{"extra":1,"extra":2}"#,
            r#"{"siteId":"huya",}"#,
            "{} {}",
            "[{}]",
            "null",
        ] {
            assert!(decode_room_row(raw).is_none());
        }
        let limit = format!("{{}}{}", " ".repeat(64 * 1024 - 2));
        assert!(decode_room_row(&limit).is_some());
        assert!(decode_room_row(&(limit + " ")).is_none());
    }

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
