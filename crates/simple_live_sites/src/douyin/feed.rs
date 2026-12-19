//! 首页为滚动推荐流，和指定分区的 offset 分页独立。跨批重复由桌面列表按主页号合并。
use super::{Page, SiteError, SiteResult, check_access, http, listing_room, page_id, response};
use serde_json::Value;
use std::{collections::HashSet, sync::atomic::AtomicBool};

pub(super) fn load(page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
    page_id(page)?;
    let bytes = http::bytes(
        "https://live.douyin.com/webcast/feed/",
        &[
            ("aid", "6383"),
            ("app_name", "douyin_web"),
            ("need_map", "1"),
            ("is_draw", "1"),
            ("inner_from_drawer", "0"),
            ("enter_source", "web_homepage_hot_web_live_card"),
            ("source_key", "web_homepage_hot_web_live_card"),
        ],
        "https://live.douyin.com/hot_live",
        cancel,
    )?;
    let page = parse(response(&bytes)?, page)?;
    http::check(cancel)?;
    Ok(page)
}

fn parse(mut data: Value, page: u32) -> SiteResult<Page> {
    let extra = data["extra"].take();
    check_access(&extra)?;
    let rows = data["data"].as_array_mut().ok_or(SiteError::Malformed)?;
    if rows.len() > 200 {
        return Err(SiteError::Malformed);
    }
    let mut seen = HashSet::new();
    let mut rooms = Vec::new();
    for row in rows.iter_mut() {
        if row["is_ad"] == true || row["is_pseudo_living"] == true {
            continue;
        }
        // 直播推荐卡的状态字段可为缺省值 0，实际开播状态在进房时重新检查。
        // 只对未结束的直播卡按列表缺省处理，不改变房间页和分区的状态语义。
        let mut room = row["data"].take();
        if let Some(raw) = room.as_str() {
            room = serde_json::from_str(raw).map_err(|_| SiteError::Malformed)?;
        }
        if row["type"] == 1
            && room["status"] == 0
            && room["finish_time"] == 0
            && room["stream_url"].is_object()
        {
            room["status"] = Value::Null;
        }
        if let Some(card) = listing_room(row, &room, check_access(row))?
            && card.live
            && seen.insert(card.id.clone())
        {
            rooms.push(card);
        }
    }
    let more = match &extra["has_more"] {
        Value::Null => !rows.is_empty(),
        Value::Bool(more) => *more,
        n => super::number(n).ok_or(SiteError::Malformed)? != 0,
    };
    if rooms.is_empty() && (more || !rows.is_empty()) {
        return Err(SiteError::Malformed);
    }
    Ok(Page {
        rooms,
        has_more: more && page < 10_000,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn feed_uses_stable_profile_and_respects_end_and_restrictions() {
        let room = json!({"type":1,"data":{"status":0,"finish_time":0,"stream_url":{},"id_str":"1234567890123456789","owner":{"web_rid":"42"}}});
        let mut data = json!({"data":[room,room,{"is_ad":true},{"is_pseudo_living":true}],"extra":{"has_more":false}});
        let page = parse(data.clone(), 3).unwrap();
        assert_eq!(page.rooms.len(), 1);
        assert_eq!(page.rooms[0].id, "42");
        assert!(!page.has_more);
        data["extra"]["has_more"] = json!(1);
        assert!(parse(data.clone(), 3).unwrap().has_more);
        data["extra"]["login_required"] = json!(true);
        assert_eq!(parse(data, 3).err(), Some(SiteError::Forbidden));
        assert_eq!(
            load(0, &AtomicBool::new(false)).err(),
            Some(SiteError::InvalidInput)
        );
        assert_eq!(
            load(1, &AtomicBool::new(true)).err(),
            Some(SiteError::Cancelled)
        );
    }
}
