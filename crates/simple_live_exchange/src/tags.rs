//! Flutter FollowUserTag 的单个标签可能包含全部关注，逐条校验成员后才分配列表。
use super::{valid_key, valid_tag_name};
use serde::de::{Deserializer, Error, SeqAccess, Visitor};
use serde_json::value::RawValue;
use std::{
    collections::{HashMap, HashSet},
    fmt,
};

const MAX_ROWS: usize = 50_000;
const LIMIT: usize = 8 * 1024 * 1024;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FollowTag {
    pub id: String,
    pub tag: String,
    #[serde(deserialize_with = "members")]
    pub user_id: Vec<String>,
}

fn members<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<String>, D::Error> {
    struct Members;
    impl<'de> Visitor<'de> for Members {
        type Value = Vec<String>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("标签成员数组")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut ids = Vec::new();
            while let Some(id) = seq.next_element::<String>()? {
                // 组合键只在第一个下划线处分隔，房间号本身可以含下划线。
                if ids.len() == MAX_ROWS
                    || !id
                        .split_once('_')
                        .is_some_and(|(site, room)| valid_key(site, room))
                {
                    return Err(A::Error::custom("标签成员无效或超过 5 万条"));
                }
                ids.push(id);
            }
            Ok(ids)
        }
    }
    de.deserialize_seq(Members)
}

pub fn decode_tag(raw: &str) -> Option<FollowTag> {
    if raw.len() > LIMIT || !raw.trim_ascii_start().starts_with('{') {
        return None;
    }
    let tag: FollowTag = serde_json::from_str(raw).ok()?;
    (valid_tag_name(&tag.id) && valid_tag_name(&tag.tag)).then_some(tag)
}

pub fn valid_tags(data: &[u8]) -> bool {
    FollowTag::counts(data).is_some()
}

impl FollowTag {
    /// 按预览的同名合并规则统计分组总数、空分组数和独立成员关系数。
    pub fn counts(data: &[u8]) -> Option<(usize, usize, usize)> {
        struct Tags;
        impl<'de> Visitor<'de> for Tags {
            type Value = (usize, usize, usize);

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("关注标签数组")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut ids = HashSet::new();
                let mut groups = HashMap::new();
                let mut owners = HashMap::new();
                let mut users = 0;
                while let Some(raw) = seq.next_element::<&RawValue>()? {
                    let tag = decode_tag(raw.get()).ok_or_else(|| A::Error::custom("标签无效"))?;
                    if !ids.insert(tag.id) {
                        return Err(A::Error::custom("重复的标签标识"));
                    }
                    users += tag.user_id.len();
                    if ids.len() > MAX_ROWS || users > MAX_ROWS {
                        return Err(A::Error::custom("标签或成员超过 5 万条"));
                    }
                    // 旧版可能给同名组分配不同 ID。与 Store 预览一致，按组名核对成员归属。
                    let next = groups.len();
                    let (index, empty) = groups.entry(tag.tag).or_insert((next, true));
                    *empty &= tag.user_id.is_empty();
                    for user in tag.user_id {
                        if owners.insert(user, *index).is_some_and(|old| old != *index) {
                            return Err(A::Error::custom("同一关注对应多个标签"));
                        }
                    }
                }
                let empty = groups.values().filter(|(_, empty)| *empty).count();
                Ok((groups.len(), empty, owners.len()))
            }
        }
        if data.len() > LIMIT {
            return None;
        }
        let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
        let mut de = serde_json::Deserializer::from_slice(data);
        let counts = de.deserialize_seq(Tags).ok()?;
        de.end().ok()?;
        Some(counts)
    }
}

#[test]
fn a_member_may_repeat_only_within_one_group_name() {
    let first = r#"{"id":"a","tag":"收藏","userId":["huya_x_1","huya_x_1"]}"#;
    let other = r#"{"id":"b","tag":"其他","userId":["douyu_x_1"]}"#;
    let same = r#"{"id":"c","tag":"\u6536\u85cf","userId":["huya_x_1"]}"#;
    let valid = format!("[{first},{other},{same}]");
    assert!(valid_tags(valid.as_bytes()));
    assert_eq!(FollowTag::counts(valid.as_bytes()), Some((2, 0, 2)));
    let conflict = valid.replace("douyu_x_1", "huya_x_1");
    assert!(!valid_tags(conflict.as_bytes()));
    let escaped = valid.replace("douyu_x_1", r"huya_\u0078_1");
    assert!(!valid_tags(escaped.as_bytes()));
}

#[test]
fn empty_groups_are_counted_after_combining_all_rows_for_a_name() {
    let empty = r#"{"id":"a","tag":"待看","userId":[]}"#;
    let member = r#"{"id":"b","tag":"待看","userId":["huya_1"]}"#;
    let separate = r#"{"id":"c","tag":"收藏","userId":[]}"#;
    for rows in [format!("{empty},{member}"), format!("{member},{empty}")] {
        let input = format!("\u{feff}[{rows},{separate}]");
        assert_eq!(FollowTag::counts(input.as_bytes()), Some((2, 1, 1)));
    }
    assert_eq!(FollowTag::counts(b"[]"), Some((0, 0, 0)));
    assert_eq!(FollowTag::counts(b"[]{}"), None);
}

#[test]
fn tag_lists_accept_flutter_members_and_reject_invalid_or_oversized_data() {
    use serde_json::json;
    assert!(valid_tags(br#" [ ] "#));
    let row = json!({"id":"tag1", "tag":"推荐", "userId":["douyu_1","huya_a_b"]}).to_string();
    let other = json!({"id":"tag2", "tag":"推荐", "userId":[]}).to_string();
    assert!(valid_tags(format!("[{row}, {other}]").as_bytes()));
    assert!(!valid_tags(format!("[{row}, {row}]").as_bytes()));
    assert!(!valid_tags(format!("[{row}, ]").as_bytes()));
    assert!(!valid_tags(format!("[{row}{row}]").as_bytes()));
    assert!(!valid_tags(br#"[{"id":"x","tag":"a","userId":[1]}]"#));
    assert!(!valid_tags(
        br#"[{"id":"x","tag":"a","userId":["invalid"]}]"#
    ));
    let ids = vec!["douyu_1"; 25_001];
    let tag = json!({"id":"tag", "tag":"分组", "userId":ids});
    assert!(valid_tags(format!("[{tag}]").as_bytes()));
    assert!(!valid_tags(br#"[["id","tag",[]]]"#));
    let other = json!({"id":"other", "tag":"分组", "userId":ids});
    assert!(!valid_tags(format!("[{tag},{other}]").as_bytes()));
}
