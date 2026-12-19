//! 只查询直播间。与推荐页共用匿名请求，不传账号信息，拒绝或限流时直接返回。
use super::{catalog, fetch, number, page_id};
use crate::{Page, SiteError, SiteResult, http};
use serde_json::Value;
use std::sync::atomic::AtomicBool;

const SEARCH: &str = "https://api.bilibili.com/x/web-interface/wbi/search/type";

pub(super) fn rooms(keyword: &str, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
    http::check(cancel)?;
    let keyword = keyword.trim();
    if keyword.is_empty() || keyword.len() > 384 || keyword.chars().any(char::is_control) {
        return Err(SiteError::InvalidInput);
    }
    let data = fetch(
        SEARCH,
        &[
            ("search_type", "live_room"),
            ("keyword", keyword),
            ("page", &page_id(page)?),
        ],
        cancel,
    )?;
    http::check(cancel)?;
    parse(data, page)
}

fn parse(mut data: Value, page: u32) -> SiteResult<Page> {
    if number(&data["page"]) != Some(u64::from(page)) || number(&data["numPages"]).is_none() {
        return Err(SiteError::Malformed);
    }
    // live_room 直接返回数组，live 合并结果则是 result.live_room。移动数组以复用
    // 目录的去重、图像白名单、标题净化和分页规则，避免克隆整个响应。
    let result = data.get_mut("result").ok_or(SiteError::Malformed)?;
    let merged = result.is_object();
    let items = if merged {
        result.get_mut("live_room").and_then(Value::as_array_mut)
    } else {
        result.as_array_mut()
    }
    .ok_or(SiteError::Malformed)?;
    if items.len() > 200 {
        return Err(SiteError::Malformed);
    }
    // 混合列表可能有无法作为直播间打开的占位。只接受有直播状态的房间，
    // 全部损坏时仍报告协议错误，不能将用户、搜索建议或广告当成房间。
    let had_rows = !items.is_empty();
    items.retain_mut(|row| {
        if row["type"] != "live_room" || number(&row["live_status"]).is_none() {
            return false;
        }
        if let Some(avatar) = row.get_mut("uface").map(Value::take) {
            row["face"] = avatar;
        }
        true
    });
    if had_rows && items.is_empty() {
        return Err(SiteError::Malformed);
    }
    if !merged {
        let rows = result.take();
        result["live_room"] = rows;
    }
    catalog::page(&data, page, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn search_uses_room_identity_and_upstream_page_count() {
        let mut response = json!({
            "page":1, "numPages":2,
            "result":[
                {"type":"live_room","roomid":42,"uid":12,"live_status":1,
                 "title":"<em>测试</em>直播","uname":"<em>测试</em>主播",
                 "uface":"//fixture.hdslb.com/test.png?private=fixture","online":12},
                {"type":"live_room","roomid":"42","live_status":1},
                {"type":"live_room","roomid":"43","live_status":0,
                 "uface":"https://fixture.hdslb.com.invalid/blocked.png"}
            ]
        });
        let page = parse(response.clone(), 1).unwrap();
        assert!(page.has_more);
        assert_eq!(page.rooms.len(), 2);
        let first = &page.rooms[0];
        assert!(first.live);
        assert_eq!(first.id, "42");
        assert_eq!(first.title, "测试直播");
        assert_eq!(first.anchor, "测试主播");
        assert_eq!(first.online, 12);
        assert_eq!(first.avatar, "https://fixture.hdslb.com/test.png");
        assert!(!page.rooms[1].live && page.rooms[1].avatar.is_empty());
        response["page"] = json!(2);
        assert!(!parse(response, 2).unwrap().has_more);
        let empty = parse(json!({"page":1,"numPages":0,"result":[]}), 1).unwrap();
        assert!(empty.rooms.is_empty() && !empty.has_more);
        let merged = json!({"page":1,"numPages":1,"result":{"live_room":[
            {"type":"live_room","room_id":"42","live_status":1}
        ]}});
        assert_eq!(parse(merged, 1).unwrap().rooms[0].id, "42");
    }

    #[test]
    fn placeholders_do_not_hide_rooms_or_consume_the_next_batch() {
        let data = json!({"page":2,"numPages":3,"result":[
            null,
            {"type":"live_user","roomid":7,"live_status":1},
            {"type":"live_room","roomid":8},
            {"type":"live_room","live_status":1},
            {"type":"live_room","roomid":"9","live_status":1},
            {"type":"live_room","roomid":9,"live_status":1}
        ]});
        let page = parse(data, 2).unwrap();
        assert!(page.has_more);
        assert_eq!(page.rooms.len(), 1);
        assert_eq!(page.rooms[0].id, "9");
        assert_eq!(
            parse(json!({"page":2,"numPages":3,"result":[]}), 2).err(),
            Some(SiteError::Malformed)
        );
        assert!(
            !parse(json!({"page":2,"numPages":2,"result":[]}), 2)
                .unwrap()
                .has_more
        );
    }

    #[test]
    fn suggestions_users_and_invalid_pages_are_not_room_results() {
        for response in [
            json!({"page":1,"numPages":2,"result":{"tag":[]}}),
            json!({"page":1,"numPages":2,"result":[{"type":"live_user","roomid":5,"live_status":1}]}),
            json!({"page":1,"numPages":2,"result":[{"type":"live_room","uid":5,"live_status":1}]}),
            json!({"page":1,"numPages":2,"result":[{"type":"live_room","roomid":5}]}),
            json!({"page":2,"numPages":2,"result":[]}),
            json!({"page":1,"result":[]}),
        ] {
            assert_eq!(parse(response, 1).err(), Some(SiteError::Malformed));
        }
        let cancel = AtomicBool::new(false);
        for (kw, page) in [(" ", 1), ("a\nb", 1), ("测试", 0), ("测试", 10_001)] {
            assert_eq!(
                rooms(kw, page, &cancel).err(),
                Some(SiteError::InvalidInput)
            );
        }
        assert_eq!(
            rooms("测试", 1, &AtomicBool::new(true)).err(),
            Some(SiteError::Cancelled)
        );
    }

    #[test]
    #[ignore = "B 站匿名直播间搜索前两页，只输出数量"]
    fn public_live_room_search() {
        let cancel = AtomicBool::new(false);
        let first = rooms("英雄联盟", 1, &cancel).unwrap();
        assert!(first.has_more && !first.rooms.is_empty());
        let second = rooms("英雄联盟", 2, &cancel).unwrap();
        let new_rooms = second
            .rooms
            .iter()
            .filter(|r| !first.rooms.iter().any(|p| p.id == r.id))
            .count();
        assert!(new_rooms > 0);
        eprintln!(
            "rooms={}/{} new={new_rooms}",
            first.rooms.len(),
            second.rooms.len()
        );
    }
}
