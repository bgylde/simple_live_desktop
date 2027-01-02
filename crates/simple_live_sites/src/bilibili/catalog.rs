use super::{SITE, array, number};
use crate::fields::{required as id, text};
use crate::{Category, Page, Room, SiteError, SiteResult};
use serde_json::Value;
use std::collections::HashSet;

fn image(value: &Value) -> Option<String> {
    crate::fields::image(value, ".hdslb.com")
}

pub(super) fn categories(data: &Value) -> SiteResult<Vec<Category>> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for parent in array(data)? {
        let parent_id = id(&parent["id"])?;
        let parent_name = text(&parent["name"], 64);
        for child in array(&parent["list"])? {
            // need_entrance=1 时，各父分区的“全部”入口有合法的子分区号 0。
            let child_id = number(&child["id"]).ok_or(SiteError::Malformed)?;
            if !seen.insert((parent_id, child_id)) {
                continue;
            }
            let name = text(&child["name"], 64);
            if name.is_empty() || parent_name.is_empty() || result.len() >= 2048 {
                return Err(SiteError::Malformed);
            }
            result.push(Category {
                id: child_id.to_string(),
                parent_id: parent_id.to_string(),
                name,
                parent_name: parent_name.clone(),
                icon: image(&child["pic"]).unwrap_or_default(),
            });
        }
    }
    Ok(result)
}

pub(super) fn started_at(value: &Value, live: bool) -> Option<i64> {
    crate::fields::live_started_at(&value["live_start_time"], live)
        .or_else(|| crate::fields::live_started_at(&value["live_time"], live))
}

pub(super) fn preview(value: &Value, live: bool) -> crate::FollowPreview {
    let title = text(&value["title"], 256);
    // 在播预览优先取 keyframe 实时画面帧，回退至静态封面。
    let keys: &[&str] = if live {
        &["keyframe", "user_cover", "cover", "system_cover"]
    } else {
        &["user_cover", "cover", "keyframe", "system_cover"]
    };
    let cover = keys.iter().find_map(|key| image(&value[*key]));
    crate::FollowPreview {
        live,
        started_at: started_at(value, live),
        title: (!title.is_empty()).then_some(title),
        cover,
        directory_cover: None,
        online: number(&value["online"]).filter(|_| live),
    }
}

fn room(value: &Value, id: u64, live: bool) -> Room {
    let title = text(&value["title"], 256);
    Room {
        id: id.to_string(),
        site: SITE.into(),
        title: if title.is_empty() {
            format!("直播间 {id}")
        } else {
            title
        },
        anchor: text(&value["uname"], 64),
        cover: ["cover", "user_cover", "keyframe", "system_cover"]
            .iter()
            .find_map(|key| image(&value[*key]))
            .unwrap_or_default(),
        avatar: image(&value["face"]).unwrap_or_default(),
        directory_cover: None,
        online: number(&value["online"]).unwrap_or_default(),
        live,
        introduction: text(&value["description"], 1024),
        live_started_at: started_at(value, live),
    }
}

pub(super) fn page(data: &Value, page: u32, search: bool) -> SiteResult<Page> {
    if let Some(returned) = data.get("page")
        && number(returned) != Some(u64::from(page))
    {
        return Err(SiteError::Malformed);
    }
    let list: &[Value] = if search {
        let result = &data["result"];
        if result.as_array().is_some_and(Vec::is_empty)
            || result.as_object().is_some_and(|v| v.is_empty())
        {
            &[]
        } else {
            array(&result["live_room"])?
        }
    } else if let Some(rooms) = data.as_array() {
        rooms.as_slice()
    } else {
        array(&data["list"])?
    };
    if list.len() > 200 {
        return Err(SiteError::Malformed);
    }
    let mut seen = HashSet::new();
    let mut rooms = Vec::new();
    for item in list {
        let Ok(room_id) = id(item.get("roomid").unwrap_or(&item["room_id"])) else {
            continue;
        };
        if seen.insert(room_id) {
            let live = number(&item["live_status"]).is_none_or(|n| n == 1);
            rooms.push(room(item, room_id, live));
        }
    }
    let more = data["has_more"]
        .as_bool()
        .or_else(|| number(&data["has_more"]).map(|v| v == 1))
        .or_else(|| number(&data["numPages"]).map(|n| u64::from(page) < n));
    // 无法打开任何卡片、或续批与明确的分页标记矛盾时，保留前一批供重试。
    if rooms.is_empty() && (!list.is_empty() || (page > 1 && more == Some(true))) {
        return Err(SiteError::Malformed);
    }
    let has_more =
        !rooms.is_empty() && page < 10_000 && more.unwrap_or(list.len() >= super::PAGE_SIZE);
    Ok(Page { rooms, has_more })
}

pub(super) fn status(data: &Value, requested_id: u64) -> SiteResult<(u64, bool)> {
    let room_id = id(&data["room_id"])?;
    if room_id != requested_id && number(&data["short_id"]) != Some(requested_id) {
        return Err(SiteError::Malformed);
    }
    match number(&data["live_status"]) {
        Some(1) => Ok((room_id, true)),
        Some(0 | 2) => Ok((room_id, false)),
        _ => Err(SiteError::Malformed),
    }
}

pub(super) fn detail(data: &Value, requested_id: u64) -> SiteResult<Room> {
    let (room_id, live) = status(data, requested_id)?;
    Ok(room(data, room_id, live))
}

pub(super) fn attach_anchor(room: &mut Room, data: &Value, uid: u64) {
    if number(&data["info"]["uid"]) == Some(uid)
        && number(&data["room_id"]).is_some_and(|r| r.to_string() == room.id)
    {
        room.anchor = text(&data["info"]["uname"], 64);
        room.avatar = image(&data["info"]["face"]).unwrap_or_default();
    }
}
