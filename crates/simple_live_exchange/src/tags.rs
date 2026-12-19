//! Flutter FollowUserTag 的单个标签可能包含全部关注，逐条校验成员后才分配列表。
use super::{valid_key, valid_tag_name};
use serde::de::{Deserializer, Error, SeqAccess, Visitor};
use serde_json::value::RawValue;
use std::{collections::HashSet, fmt};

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
    struct Tags;
    impl<'de> Visitor<'de> for Tags {
        type Value = ();

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("关注标签数组")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            let mut ids = HashSet::new();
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
            }
            Ok(())
        }
    }
    if data.len() > LIMIT {
        return false;
    }
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let mut de = serde_json::Deserializer::from_slice(data);
    de.deserialize_seq(Tags).is_ok() && de.end().is_ok()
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
