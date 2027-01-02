//! 斗鱼公开目录和直播。房间详情与取流分离，列表、关注状态都不请求播放参数。
mod browser;
mod playback;
use crate::{
    Category, LiveSite, Page, Playback, Quality, Room, RoomEntry, SiteError, SiteResult, Source,
    account::AccountSession,
    fields::{array, number, page_id, positive, required, text},
    http,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    sync::atomic::AtomicBool,
};

const SITE: &str = "douyu";
const WEB: &str = "https://www.douyu.com/";
const CATEGORIES: &str = "https://m.douyu.com/api/cate/list";
const SEARCH: &str = "https://www.douyu.com/japi/search/api/searchShow";

#[derive(Clone, Copy, Default)]
pub struct Douyu;

/// 携带斗鱼登录会话的站点适配器，仅在用户登录后使用。
#[derive(Clone)]
pub struct DouyuAuth(AccountSession);

impl Douyu {
    /// 网页登录、账号核验和取流使用相同的浏览器标识。
    pub const WEB_USER_AGENT: &'static str = browser::USER_AGENT;

    pub fn with_session(session: AccountSession) -> DouyuAuth {
        DouyuAuth(session)
    }
}

fn open_room_with(
    session: Option<&AccountSession>,
    id: &str,
    cancel: &AtomicBool,
) -> SiteResult<RoomEntry> {
    let id = id.trim();
    let response = fetch(id, cancel)?;
    let entry = open_response(&response, id)?;
    drop(response);
    http::check(cancel)?;
    match entry {
        // 仅公开直播且详情没有直链时，才向斗鱼本身请求当前身份可播放的档位。
        RoomEntry::Preview(room) => {
            match playback::web_selection(&room, None, true, session, cancel) {
                Ok(selection) => Ok(RoomEntry::Playable(selection.start(room), None)),
                Err(SiteError::VerificationRequired) => Ok(RoomEntry::Preview(room)),
                Err(error) => Err(error),
            }
        }
        playable => Ok(playable),
    }
}

fn status(code: &Value) -> SiteResult<()> {
    let code = code.as_i64().or_else(|| code.as_str()?.parse().ok());
    match code.map(i64::unsigned_abs) {
        Some(0) => Ok(()),
        Some(404) => Err(SiteError::NotFound),
        Some(429) => Err(SiteError::RateLimited),
        Some(401 | 403 | 412) => Err(SiteError::Forbidden),
        _ => Err(SiteError::Malformed),
    }
}

fn envelope(response: &Value, require_code: bool) -> SiteResult<()> {
    // 目录用 code 或 error，房间成功响应可省略。任何一个成功码都不能遮住另一个拒绝码。
    if restricted(response) {
        return Err(SiteError::Forbidden);
    }
    let mut codes = ["code", "error"]
        .into_iter()
        .filter_map(|key| response.get(key))
        .peekable();
    if require_code && codes.peek().is_none() {
        return Err(SiteError::Malformed);
    }
    let mut result = Ok(());
    for code in codes {
        match status(code) {
            Err(error @ (SiteError::Forbidden | SiteError::RateLimited)) => return Err(error),
            Err(error) => result = Err(error),
            Ok(()) => {}
        }
    }
    result
}

fn data(response: &Value) -> SiteResult<&Value> {
    envelope(response, true)?;
    let body = response.get("data").ok_or(SiteError::Malformed)?;
    if restricted(body) {
        return Err(SiteError::Forbidden);
    }
    Ok(body)
}

fn image(value: &Value) -> String {
    crate::fields::image(value, ".douyucdn.cn").unwrap_or_default()
}

fn first_image(item: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|key| crate::fields::image(&item[*key], ".douyucdn.cn"))
        .unwrap_or_default()
}

fn categories(response: &Value) -> SiteResult<Vec<Category>> {
    let body = data(response)?;
    let parents = array(&body["cate1Info"])?;
    let children = array(&body["cate2Info"])?;
    if parents.len() > 128 || children.len() > 2048 {
        return Err(SiteError::Malformed);
    }
    // UWP 以字符串 ID 排序父分区（1、10、2）。组内保留服务端顺序和完整列表。
    let mut groups = BTreeMap::new();
    for parent in parents {
        let name = text(&parent["cate1Name"], 64);
        if name.is_empty() {
            return Err(SiteError::Malformed);
        }
        groups.insert(
            required(&parent["cate1Id"])?.to_string(),
            (name, Vec::new()),
        );
    }
    let mut seen = HashSet::new();
    for item in children {
        let parent = required(&item["cate1Id"])?;
        let id = required(&item["cate2Id"])?;
        let parent_id = parent.to_string();
        let Some((parent_name, group)) = groups.get_mut(&parent_id) else {
            continue;
        };
        if !seen.insert((parent, id)) {
            continue;
        }
        let name = text(&item["cate2Name"], 64);
        if name.is_empty() {
            return Err(SiteError::Malformed);
        }
        group.push(Category {
            parent_id,
            parent_name: parent_name.clone(),
            id: id.to_string(),
            name,
            icon: first_image(item, &["icon", "smallIcon", "pic"]),
        });
    }
    Ok(groups.into_values().flat_map(|(_, group)| group).collect())
}

fn popularity(value: &Value) -> u64 {
    if let Some(n) = number(value) {
        return n;
    }
    let Some(s) = value.as_str() else { return 0 };
    for (unit, scale) in [("万", 10_000.), ("亿", 100_000_000.)] {
        if let Some(v) = s
            .trim()
            .strip_suffix(unit)
            .and_then(|n| n.parse::<f64>().ok())
        {
            let count = v * scale;
            if count.is_finite() && (0.0..=u64::MAX as f64).contains(&count) {
                return count.round() as u64;
            }
        }
    }
    0
}

fn flag(value: &Value) -> bool {
    if let Some(s) = value.as_str() {
        let s = s.trim();
        return s.eq_ignore_ascii_case("true") || s.parse::<u64>().is_ok_and(|n| n != 0);
    }
    value == true || number(value).is_some_and(|n| n != 0)
}

fn replay(room: &Value) -> bool {
    flag(&room["videoLoop"]) || flag(&room["room_biz_all"]["videoLoop"])
}

fn restricted(entry: &Value) -> bool {
    [
        "is_password",
        "ban_display",
        "need_login",
        "ticket_required",
        "is_paid",
        "drm",
    ]
    .iter()
    .any(|key| flag(&entry[*key]))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum List {
    Recommend,
    Category,
    Search,
    Anchors,
}

fn listing(response: &Value, page: u32, kind: List) -> SiteResult<Page> {
    let search = matches!(kind, List::Search | List::Anchors);
    let data = data(response)?;
    let items = array(
        &data[match kind {
            List::Search => "relateShow",
            List::Anchors => "relateUser",
            _ => "rl",
        }],
    )?;
    if items.len() > 200 {
        return Err(SiteError::Malformed);
    }
    let mut rooms = Vec::new();
    let mut seen = HashSet::new();
    let mut missing_id = false;
    for entry in items {
        let entry = if kind == List::Anchors {
            &entry["anchorInfo"]
        } else {
            entry
        };
        if !search && number(&entry["type"]) != Some(1) {
            continue;
        }
        let Ok(id) = required(&entry["rid"]) else {
            // 无房间号的卡片不能打开。保留同批其他可用房间，翻页仍按原始条数判定。
            missing_id = true;
            continue;
        };
        if !seen.insert(id) {
            continue;
        }
        let field = |index: &str, query: &str| &entry[if search { query } else { index }];
        rooms.push(Room {
            site: SITE.into(),
            id: id.to_string(),
            title: text(field("rn", "roomName"), 256),
            anchor: text(field("nn", "nickName"), 64),
            cover: image(field("rs16", "roomSrc")),
            avatar: image(field("av", "avatar")),
            online: popularity(field("ol", "hot")),
            live: (!search || flag(&entry["isLive"]))
                && !replay(entry)
                && (kind != List::Anchors || !flag(&entry["roomType"])),
            ..Default::default()
        });
    }
    let more = if search {
        let size = number(&data["pageSize"])
            .filter(|s| (1..=200).contains(s))
            .unwrap_or(20);
        match number(&data["total"]) {
            Some(total) => total > u64::from(page) * size,
            // 旧版搜索只保证 relateShow。没有总数时仅满页允许用户再翻一页。
            None => items.len() as u64 >= size,
        }
    } else {
        match number(&data["pgcnt"]) {
            // allpage 的前几页也返回 pgcnt=0，每页 40 项。分区接口有自己的页数。
            Some(0) if kind == List::Recommend => items.len() >= 40,
            Some(total) => total > u64::from(page),
            None => false,
        }
    };
    // 全部入口损坏，或站点明确还有下一页但这一页无法前进，保留调用方的重试入口。
    if rooms.is_empty() && (missing_id || more) {
        return Err(SiteError::Malformed);
    }
    Ok(Page {
        has_more: more && !rooms.is_empty() && page < 10_000,
        rooms,
    })
}

fn room_entry<'a>(response: &'a Value, requested: &str) -> SiteResult<&'a Value> {
    envelope(response, false)?;
    let entry = response
        .get("room")
        .filter(|r| !r.is_null())
        .ok_or(SiteError::NotFound)?;
    let id = required(&entry["room_id"])?;
    if requested.bytes().all(|b| b.is_ascii_digit()) && positive(requested)? != id {
        return Err(SiteError::NotFound);
    }
    if restricted(entry) || restricted(&entry["room_biz_all"]) {
        return Err(SiteError::Forbidden);
    }
    Ok(entry)
}

fn live(entry: &Value) -> SiteResult<bool> {
    let status = number(&entry["show_status"]).ok_or(SiteError::Malformed)?;
    Ok(status == 1 && !replay(entry))
}

fn detail(response: &Value, requested: &str) -> SiteResult<Room> {
    let entry = room_entry(response, requested)?;
    let id = required(&entry["room_id"])?;
    let live = live(entry)?;
    let mut title = text(&entry["room_name"], 256);
    if title.is_empty() {
        title = format!("直播间 {id}");
    }
    Ok(Room {
        site: SITE.into(),
        id: id.to_string(),
        title,
        anchor: match text(&entry["owner_name"], 64) {
            name if name.is_empty() => text(&entry["nickname"], 64),
            name => name,
        },
        cover: first_image(entry, &["room_pic", "coverSrc", "room_src"]),
        directory_cover: None,
        avatar: first_image(
            entry,
            &["owner_avatar", "avatar_mid", "avatar", "avatar_small"],
        ),
        online: if live {
            popularity(&entry["room_biz_all"]["hot"])
        } else {
            0
        },
        live,
        introduction: text(&entry["show_details"], 1024),
        live_started_at: crate::fields::live_started_at(&entry["show_time"], live),
    })
}

fn fetch(id: &str, cancel: &AtomicBool) -> SiteResult<Value> {
    http::check(cancel)?;
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(SiteError::InvalidInput);
    }
    if id.bytes().all(|b| b.is_ascii_digit()) {
        positive(id)?;
    }
    http::get(&format!("{WEB}betard/{id}"), &[], WEB, cancel)
}

fn open_response(response: &Value, id: &str) -> SiteResult<RoomEntry> {
    // tracks 首先检查响应、房间、业务、线路层级的限制。仅缺少可公开播放
    // 的线路时才取同一份房间资料，不补请求、不把其他错误降级。
    let tracks = match playback::tracks(response, id) {
        Ok(tracks) => tracks,
        Err(SiteError::VerificationRequired) => {
            return detail(response, id).map(RoomEntry::Preview);
        }
        Err(e) => return Err(e),
    };
    let room = detail(response, id)?;
    let selection = playback::select(tracks, None)?;
    Ok(RoomEntry::Playable(selection.start(room), None))
}

impl LiveSite for Douyu {
    fn id(&self) -> &'static str {
        SITE
    }

    fn categories(&self, cancel: &AtomicBool) -> SiteResult<Vec<Category>> {
        categories(&http::get(CATEGORIES, &[], WEB, cancel)?)
    }

    fn category_rooms(
        &self,
        category: &Category,
        page: u32,
        cancel: &AtomicBool,
    ) -> SiteResult<Page> {
        let id = positive(&category.id)?;
        let url = format!("{WEB}gapi/rkc/directory/mixList/2_{id}/{}", page_id(page)?);
        listing(&http::get(&url, &[], WEB, cancel)?, page, List::Category)
    }

    fn recommend(&self, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        let url = format!("{WEB}japi/weblist/apinc/allpage/6/{}", page_id(page)?);
        listing(&http::get(&url, &[], WEB, cancel)?, page, List::Recommend)
    }

    fn search(&self, keyword: &str, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        let keyword = keyword.trim();
        if keyword.is_empty() || keyword.len() > 384 || keyword.chars().any(char::is_control) {
            return Err(SiteError::InvalidInput);
        }
        let params = [
            ("kw", keyword),
            ("page", &page_id(page)?),
            ("pageSize", "20"),
        ];
        listing(
            &http::get(SEARCH, &params, WEB, cancel)?,
            page,
            List::Search,
        )
    }

    fn search_anchors(&self, keyword: &str, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        let keyword = keyword.trim();
        if keyword.is_empty() || keyword.len() > 384 || keyword.chars().any(char::is_control) {
            return Err(SiteError::InvalidInput);
        }
        let params = [
            ("kw", keyword),
            ("page", &page_id(page)?),
            ("pageSize", "20"),
            ("filterType", "1"),
        ];
        let url = "https://www.douyu.com/japi/search/api/searchUser";
        listing(&http::get(url, &params, WEB, cancel)?, page, List::Anchors)
    }

    fn room_detail(&self, id: &str, cancel: &AtomicBool) -> SiteResult<Room> {
        let id = id.trim();
        detail(&fetch(id, cancel)?, id)
    }

    fn live_status(&self, id: &str, cancel: &AtomicBool) -> SiteResult<bool> {
        Ok(self.follow_status(id, cancel)?.0)
    }

    fn follow_status(&self, id: &str, cancel: &AtomicBool) -> SiteResult<(bool, Option<i64>)> {
        // 与 UWP 的 GetLiveStatus 一致，批量检查关注时免去标题、图片和简介的转换。
        let id = id.trim();
        let response = fetch(id, cancel)?;
        http::check(cancel)?;
        let entry = room_entry(&response, id)?;
        let live = live(entry)?;
        Ok((
            live,
            crate::fields::live_started_at(&entry["show_time"], live),
        ))
    }

    fn follow_preview(&self, id: &str, cancel: &AtomicBool) -> SiteResult<crate::FollowPreview> {
        let id = id.trim();
        let response = fetch(id, cancel)?;
        http::check(cancel)?;
        let entry = room_entry(&response, id)?;
        let live = live(entry)?;
        let title = text(&entry["room_name"], 256);
        let cover = first_image(entry, &["room_pic", "coverSrc", "room_src"]);
        Ok(crate::FollowPreview {
            live,
            started_at: crate::fields::live_started_at(&entry["show_time"], live),
            title: (!title.is_empty()).then_some(title),
            cover: (!cover.is_empty()).then_some(cover),
            directory_cover: None,
            online: live.then(|| popularity(&entry["room_biz_all"]["hot"])),
        })
    }

    fn start_playback(&self, id: &str, cancel: &AtomicBool) -> SiteResult<Playback> {
        match self.open_room(id, cancel)? {
            RoomEntry::Playable(playback, _) => Ok(playback),
            RoomEntry::Preview(_) => Err(SiteError::VerificationRequired),
        }
    }

    fn open_room(&self, id: &str, cancel: &AtomicBool) -> SiteResult<RoomEntry> {
        open_room_with(None, id, cancel)
    }

    fn qualities(&self, room: &Room, cancel: &AtomicBool) -> SiteResult<Vec<Quality>> {
        Ok(playback::load(room, None, None, cancel)?.qualities)
    }

    fn streams(
        &self,
        room: &Room,
        quality: &Quality,
        cancel: &AtomicBool,
    ) -> SiteResult<Vec<Source>> {
        if quality.id.parse::<u32>().is_err() {
            return Err(SiteError::InvalidInput);
        }
        Ok(playback::load(room, Some(&quality.id), None, cancel)?.sources)
    }
}

impl LiveSite for DouyuAuth {
    fn id(&self) -> &'static str {
        SITE
    }
    fn categories(&self, cancel: &AtomicBool) -> SiteResult<Vec<Category>> {
        self.0.check_active()?;
        Douyu.categories(cancel)
    }
    fn category_rooms(
        &self,
        category: &Category,
        page: u32,
        cancel: &AtomicBool,
    ) -> SiteResult<Page> {
        self.0.check_active()?;
        Douyu.category_rooms(category, page, cancel)
    }
    fn recommend(&self, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        self.0.check_active()?;
        Douyu.recommend(page, cancel)
    }
    fn search(&self, keyword: &str, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        self.0.check_active()?;
        Douyu.search(keyword, page, cancel)
    }
    fn search_anchors(&self, keyword: &str, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        self.0.check_active()?;
        Douyu.search_anchors(keyword, page, cancel)
    }
    fn room_detail(&self, id: &str, cancel: &AtomicBool) -> SiteResult<Room> {
        self.0.check_active()?;
        Douyu.room_detail(id, cancel)
    }
    fn live_status(&self, id: &str, cancel: &AtomicBool) -> SiteResult<bool> {
        self.0.check_active()?;
        Douyu.live_status(id, cancel)
    }
    fn follow_status(&self, id: &str, cancel: &AtomicBool) -> SiteResult<(bool, Option<i64>)> {
        self.0.check_active()?;
        Douyu.follow_status(id, cancel)
    }
    fn start_playback(&self, id: &str, cancel: &AtomicBool) -> SiteResult<Playback> {
        match self.open_room(id, cancel)? {
            RoomEntry::Playable(playback, _) => Ok(playback),
            RoomEntry::Preview(_) => Err(SiteError::VerificationRequired),
        }
    }
    fn open_room(&self, id: &str, cancel: &AtomicBool) -> SiteResult<RoomEntry> {
        self.0.check_active()?;
        open_room_with(Some(&self.0), id, cancel)
    }
    fn qualities(&self, room: &Room, cancel: &AtomicBool) -> SiteResult<Vec<Quality>> {
        self.0.check_active()?;
        Ok(playback::load(room, None, Some(&self.0), cancel)?.qualities)
    }
    fn streams(
        &self,
        room: &Room,
        quality: &Quality,
        cancel: &AtomicBool,
    ) -> SiteResult<Vec<Source>> {
        self.0.check_active()?;
        if quality.id.parse::<u32>().is_err() {
            return Err(SiteError::InvalidInput);
        }
        Ok(playback::load(room, Some(&quality.id), Some(&self.0), cancel)?.sources)
    }
}

#[cfg(test)]
mod tests;
