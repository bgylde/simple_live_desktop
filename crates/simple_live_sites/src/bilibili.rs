//! 哔哩哔哩站点。账号仅用于明确选择后的清晰度和线路查询，拒绝时不切换身份重试。
mod catalog;
mod playback;
mod search;
#[cfg(test)]
mod tests;

use crate::account::Session;
use crate::fields::{array, number, page_id, positive};
use crate::{
    Bilibili, Category, LiveSite, Page, Quality, Room, SiteError, SiteResult, Source, http,
};
use serde_json::Value;
use std::sync::atomic::AtomicBool;

const SITE: &str = "bilibili";
const REFERER: &str = "https://live.bilibili.com/";
const AREAS: &str = "https://api.live.bilibili.com/room/v1/Area/getList";
const LIST: &str = "https://api.live.bilibili.com/room/v1/Area/getRoomList";
const PAGE_SIZE: usize = 30;
const ROOM: &str = "https://api.live.bilibili.com/room/v1/Room/get_info";
const ANCHOR: &str = "https://api.live.bilibili.com/live_user/v1/Master/info";
pub(crate) const PLAY: &str =
    "https://api.live.bilibili.com/xlive/web-room/v2/index/getRoomPlayInfo";

fn data(mut response: Value) -> SiteResult<Value> {
    Err(
        match response["code"].as_i64().ok_or(SiteError::Malformed)? {
            0 => {
                return response
                    .get_mut("data")
                    .map(Value::take)
                    .ok_or(SiteError::Malformed);
            }
            -101 | -102 | -104 | -111 | -352 | -403 | -412 | -5090 => SiteError::Forbidden,
            -404 | 1 | 60004 => SiteError::NotFound,
            -509 | -429 => SiteError::RateLimited,
            -400 => SiteError::InvalidInput,
            -500 | -502 | -503 => SiteError::Network,
            _ => SiteError::Malformed,
        },
    )
}

fn fetch(
    endpoint: &'static str,
    params: &[(&str, &str)],
    cancel: &AtomicBool,
) -> SiteResult<Value> {
    data(http::get(endpoint, params, REFERER, cancel)?)
}

fn room_info(id: &str, cancel: &AtomicBool) -> SiteResult<(u64, Value)> {
    http::check(cancel)?;
    let id = positive(id.trim())?;
    let info = fetch(ROOM, &[("room_id", &id.to_string())], cancel)?;
    http::check(cancel)?;
    Ok((id, info))
}

fn play(
    session: Option<&Session>,
    room: &Room,
    qn: &str,
    cancel: &AtomicBool,
) -> SiteResult<Value> {
    http::check(cancel)?;
    if room.site != SITE {
        return Err(SiteError::InvalidInput);
    }
    let id = positive(&room.id)?;
    if !room.live {
        return Err(SiteError::Offline);
    }
    let params = [
        ("room_id", room.id.as_str()),
        ("protocol", "0,1"),
        ("format", "0,1,2"),
        ("codec", "0,1"),
        ("platform", "web"),
        ("qn", qn),
    ];
    let result = match session {
        Some(session) => data(session.play(&params, cancel)?)?,
        None => fetch(PLAY, &params, cancel)?,
    };
    if number(&result["room_id"]) != Some(id) {
        return Err(SiteError::Malformed);
    }
    Ok(result)
}

fn initial(room: Room, data: &Value) -> SiteResult<crate::Playback> {
    let (qualities, sources) = playback::initial(data)?;
    Ok(crate::Playback {
        room,
        qualities,
        sources,
    })
}

// 公开直播目录按页返回数组，推荐和分区使用相同的接口及数据格式。
fn directory(category: Option<&Category>, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
    let n = page_id(page)?;
    let size = PAGE_SIZE.to_string();
    let mut params = vec![("platform", "web"), ("page", &n), ("page_size", &size)];
    if let Some(area) = category {
        positive(&area.parent_id)?;
        if area.id != "0" {
            positive(&area.id)?;
        }
        params.push(("parent_area_id", &area.parent_id));
        params.push(("area_id", &area.id));
    }
    catalog::page(&fetch(LIST, &params, cancel)?, page, false)
}

impl LiveSite for Bilibili {
    fn start_playback(&self, id: &str, cancel: &AtomicBool) -> SiteResult<crate::Playback> {
        let room = self.room_detail(id, cancel)?;
        let data = play(None, &room, "10000", cancel)?;
        http::check(cancel)?;
        initial(room, &data)
    }

    fn id(&self) -> &'static str {
        SITE
    }

    fn categories(&self, cancel: &AtomicBool) -> SiteResult<Vec<Category>> {
        catalog::categories(&fetch(
            AREAS,
            &[("need_entrance", "1"), ("parent_id", "0")],
            cancel,
        )?)
    }

    fn category_rooms(
        &self,
        category: &Category,
        page: u32,
        cancel: &AtomicBool,
    ) -> SiteResult<Page> {
        directory(Some(category), page, cancel)
    }

    fn recommend(&self, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        directory(None, page, cancel)
    }

    fn search(&self, keyword: &str, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        search::rooms(keyword, page, cancel)
    }

    fn search_anchors(&self, keyword: &str, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        search::anchors(keyword, page, cancel)
    }

    fn live_status(&self, id: &str, cancel: &AtomicBool) -> SiteResult<bool> {
        let (id, info) = room_info(id, cancel)?;
        Ok(catalog::status(&info, id)?.1)
    }

    fn follow_status(&self, id: &str, cancel: &AtomicBool) -> SiteResult<(bool, Option<i64>)> {
        let (id, info) = room_info(id, cancel)?;
        let live = catalog::status(&info, id)?.1;
        Ok((live, catalog::started_at(&info, live)))
    }

    fn follow_preview(&self, id: &str, cancel: &AtomicBool) -> SiteResult<crate::FollowPreview> {
        let (id, info) = room_info(id, cancel)?;
        let live = catalog::status(&info, id)?.1;
        Ok(catalog::preview(&info, live))
    }

    fn room_detail(&self, id: &str, cancel: &AtomicBool) -> SiteResult<Room> {
        let (id, info) = room_info(id, cancel)?;
        let mut room = catalog::detail(&info, id)?;
        // 身份展示信息缺失不应阻止播放。取消始终向上传递。
        if let Some(uid) = number(&info["uid"]).filter(|u| *u != 0) {
            match fetch(ANCHOR, &[("uid", &uid.to_string())], cancel) {
                Ok(user) => catalog::attach_anchor(&mut room, &user, uid),
                Err(SiteError::Cancelled) => return Err(SiteError::Cancelled),
                Err(_) => {}
            }
        }
        http::check(cancel)?;
        Ok(room)
    }

    fn qualities(&self, room: &Room, cancel: &AtomicBool) -> SiteResult<Vec<Quality>> {
        playback::qualities(&play(None, room, "10000", cancel)?)
    }

    fn streams(
        &self,
        room: &Room,
        quality: &Quality,
        cancel: &AtomicBool,
    ) -> SiteResult<Vec<Source>> {
        let qn = positive(&quality.id)?;
        let info = play(None, room, &quality.id, cancel)?;
        playback::sources(&info, qn)
    }
}

impl Session {
    fn bili_cookie_header(&self) -> Option<reqwest::header::HeaderValue> {
        let raw = self.bili_play_cookie().ok()?;
        let mut value = reqwest::header::HeaderValue::from_str(raw.as_str()).ok()?;
        value.set_sensitive(true);
        Some(value)
    }
}

impl LiveSite for Session {
    fn start_playback(&self, id: &str, cancel: &AtomicBool) -> SiteResult<crate::Playback> {
        let room = self.room_detail(id, cancel)?;
        let data = play(Some(self), &room, "10000", cancel)?;
        http::check(cancel)?;
        self.check_active()?;
        initial(room, &data)
    }

    fn id(&self) -> &'static str {
        SITE
    }
    fn categories(&self, cancel: &AtomicBool) -> SiteResult<Vec<Category>> {
        self.check_active()?;
        Bilibili.categories(cancel)
    }
    fn category_rooms(
        &self,
        category: &Category,
        page: u32,
        cancel: &AtomicBool,
    ) -> SiteResult<Page> {
        self.check_active()?;
        Bilibili.category_rooms(category, page, cancel)
    }
    fn recommend(&self, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        self.check_active()?;
        Bilibili.recommend(page, cancel)
    }
    fn search(&self, keyword: &str, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        self.check_active()?;
        search::rooms_with_cookie(keyword, page, self.bili_cookie_header(), cancel)
    }
    fn search_anchors(&self, keyword: &str, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        self.check_active()?;
        search::anchors_with_cookie(keyword, page, self.bili_cookie_header(), cancel)
    }
    fn start_with_interaction(
        &self,
        id: &str,
        cancel: &AtomicBool,
    ) -> SiteResult<(crate::Playback, Option<crate::Interaction>)> {
        let playback = self.start_playback(id, cancel)?;
        Ok((
            playback,
            self.bili_chat_auth().map(crate::Interaction::Bilibili),
        ))
    }
    fn room_detail(&self, id: &str, cancel: &AtomicBool) -> SiteResult<Room> {
        self.check_active()?;
        Bilibili.room_detail(id, cancel)
    }
    fn follow_status(&self, id: &str, cancel: &AtomicBool) -> SiteResult<(bool, Option<i64>)> {
        self.check_active()?;
        Bilibili.follow_status(id, cancel)
    }
    fn qualities(&self, room: &Room, cancel: &AtomicBool) -> SiteResult<Vec<Quality>> {
        playback::qualities(&play(Some(self), room, "10000", cancel)?)
    }
    fn streams(
        &self,
        room: &Room,
        quality: &Quality,
        cancel: &AtomicBool,
    ) -> SiteResult<Vec<Source>> {
        let qn = positive(&quality.id)?;
        playback::sources(&play(Some(self), room, &quality.id, cancel)?, qn)
    }
}
