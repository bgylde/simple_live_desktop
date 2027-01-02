//! 虎牙公开目录与房间页。仅解析静态 JSON，不执行页面 JavaScript。
mod playback;
mod template;
#[cfg(test)]
mod tests;
use crate::{
    Category, Interaction, LiveSite, Page, Quality, Room, SiteError, SiteResult, Source,
    account::AccountSession,
    fields::{array, number, page_id, positive, required, text},
    http,
};
use serde_json::Value;
use std::{collections::HashSet, sync::atomic::AtomicBool};

const SITE: &str = "huya";
const WEB: &str = "https://www.huya.com/";
const GAMES: &str = "https://live.cdn.huya.com/liveconfig/game/bussLive";
const ROOMS: &str = "https://www.huya.com/cache.php";
const SEARCH: &str = "https://search.cdn.huya.com/";
const SEARCH_SIZE: u32 = 20;
// 搜索服务有时回显 start 却反复返回相同的前两批。前 200 条采用有界
// 前缀并在解析卡片前截取所需批次，后续仍走标准偏移，避免请求随页码无限增长。
const SEARCH_PREFIX: u32 = 200;

fn search_window(page: u32) -> (u32, u32) {
    let end = page * SEARCH_SIZE;
    if end <= SEARCH_PREFIX {
        // 搜索索引可能计入下架或过滤项。多取一批，按实际返回的房间切片。
        (0, (end + SEARCH_SIZE).min(SEARCH_PREFIX))
    } else {
        (end - SEARCH_SIZE, SEARCH_SIZE)
    }
}
const PARENTS: [(&str, &str); 4] = [("1", "网游"), ("2", "单机"), ("8", "娱乐"), ("3", "手游")];

#[derive(Clone, Copy, Default)]
pub struct Huya;

/// 携带虎牙登录会话的站点适配器，仅在用户登录后使用。
#[derive(Clone)]
pub struct HuyaAuth(AccountSession);

impl Huya {
    pub fn with_session(session: AccountSession) -> HuyaAuth {
        HuyaAuth(session)
    }

    /// 同一次房间查询返回普通弹幕注册参数和可选的头条主播 UID。
    /// 频道使用 YY 号，只有 lp 可用于 live 分组和头条面板请求。
    pub fn chat_channel(room: &str, cancel: &AtomicBool) -> SiteResult<([u64; 3], Option<u64>)> {
        let id = positive(room)?;
        let doc = page(room, None, cancel)?;
        http::check(cancel)?;
        let profile = variable(&doc, "var TT_PROFILE_INFO")?;
        if required(&profile["profileRoom"])? != id {
            return Err(SiteError::NotFound);
        }
        let stream = streaming(&doc, &variable(&doc, "var TT_ROOM_DATA")?, id)?;
        channel(&profile, &stream).ok_or(SiteError::Malformed)
    }
}

impl HuyaAuth {
    fn cookie_header(&self) -> Option<reqwest::header::HeaderValue> {
        self.0.header_value().ok()
    }
}

fn image(value: &Value) -> String {
    crate::fields::image(value, ".msstatic.com").unwrap_or_default()
}

fn access(data: &Value) -> SiteResult<&Value> {
    match number(&data["status"]) {
        Some(200) => Ok(&data["data"]),
        Some(401 | 403 | 412) => Err(SiteError::Forbidden),
        Some(404) => Err(SiteError::NotFound),
        Some(429) => Err(SiteError::RateLimited),
        _ => Err(SiteError::Malformed),
    }
}

fn areas(data: &Value, parent_id: &str, parent_name: &str) -> SiteResult<Vec<Category>> {
    let items = array(access(data)?)?;
    if items.len() > 1024 {
        return Err(SiteError::Malformed);
    }
    let mut result = Vec::new();
    for game in items {
        if number(&game["isHide"]) == Some(1) {
            continue;
        }
        let id = required(&game["gid"])?.to_string();
        let name = text(&game["gameFullName"], 64);
        if name.is_empty() {
            return Err(SiteError::Malformed);
        }
        result.push(Category {
            parent_id: parent_id.into(),
            parent_name: parent_name.into(),
            name,
            icon: format!("https://huyaimg.msstatic.com/cdnimage/game/{id}-MS.jpg"),
            id,
        });
    }
    Ok(result)
}

fn search_data(keyword: &str, page: u32, version: &str, cancel: &AtomicBool) -> SiteResult<Value> {
    let keyword = keyword.trim();
    if keyword.is_empty() || keyword.len() > 384 || keyword.chars().any(char::is_control) {
        return Err(SiteError::InvalidInput);
    }
    page_id(page)?;
    let (start, count) = search_window(page);
    http::get(
        SEARCH,
        &[
            ("m", "Search"),
            ("do", "getSearchContent"),
            ("q", keyword),
            ("uid", "0"),
            ("v", version),
            ("typ", "-5"),
            ("livestate", "0"),
            ("rows", &count.to_string()),
            ("start", &start.to_string()),
        ],
        WEB,
        cancel,
    )
}

fn listing(data: &Value, page: u32, search: bool) -> SiteResult<Page> {
    parse_listing(data, page, search.then_some("3"))
}

fn parse_listing(data: &Value, page: u32, section: Option<&str>) -> SiteResult<Page> {
    let search = section.is_some();
    let anchors = section == Some("1");
    let (items, more) = if let Some(key) = section {
        let block = &data["response"][key];
        // 搜索与目录的成功包不同，但显式拒绝和限流都不能被缓存条目遮住。
        for scope in [data, &data["response"], block] {
            match number(&scope["status"]) {
                Some(401 | 403 | 412) => return Err(SiteError::Forbidden),
                Some(429) => return Err(SiteError::RateLimited),
                _ => {}
            }
        }
        let raw = array(&block["docs"])?;
        let (start, _) = search_window(page);
        let size = u64::from(SEARCH_SIZE);
        if !block["start"].is_null() && number(&block["start"]) != Some(u64::from(start)) {
            return Err(SiteError::Malformed);
        }
        if raw.len() > SEARCH_PREFIX as usize {
            return Err(SiteError::Malformed);
        }
        let skip = ((page - 1) * SEARCH_SIZE - start) as usize;
        let items = raw.get(skip..).unwrap_or_default();
        let items = &items[..items.len().min(SEARCH_SIZE as usize)];
        let more = match &block["numFound"] {
            Value::Null => items.len() >= SEARCH_SIZE as usize,
            total => {
                let total = number(total).ok_or(SiteError::Malformed)?;
                let end = u64::from(page) * size;
                // numFound 包含已下架项，保留有数据的短尾页。仍拒绝只回放旧前缀的响应。
                if items.is_empty() && total > end - size {
                    return Err(SiteError::Malformed);
                }
                total > end && items.len() == SEARCH_SIZE as usize
            }
        };
        (items, more)
    } else {
        let block = access(data)?;
        if number(&block["page"]) != Some(u64::from(page)) {
            return Err(SiteError::Malformed);
        }
        (
            array(&block["datas"])?,
            number(&block["totalPage"]).is_some_and(|total| total > u64::from(page)),
        )
    };
    if items.len() > 200 {
        return Err(SiteError::Malformed);
    }
    let mut rooms = Vec::new();
    let mut seen = HashSet::new();
    for entry in items {
        let field = |index: &str, query: &str| &entry[if search { query } else { index }];
        let Ok(id) = required(field("profileRoom", "room_id")) else {
            continue;
        };
        if !seen.insert(id) {
            continue;
        }
        // UWP 搜索优先展示房间名，推荐和分类优先展示直播简介。
        let mut title = text(field("introduction", "game_roomName"), 256);
        if title.is_empty() {
            title = text(field("roomName", "game_introduction"), 256);
        }
        rooms.push(Room {
            site: SITE.into(),
            id: id.to_string(),
            title,
            anchor: text(field("nick", "game_nick"), 64),
            cover: image(field("screenshot", "game_screenshot")),
            avatar: if anchors {
                image(&entry["game_avatarUrl180"])
            } else {
                image(field("avatar180", "game_imgUrl"))
            },
            online: number(field("totalCount", "game_total_count")).unwrap_or_default(),
            live: !anchors
                || number(&entry["gameLiveOn"]) == Some(1)
                || entry["gameLiveOn"] == true,
            ..Room::default()
        });
    }
    if rooms.is_empty() && (!items.is_empty() || more) {
        return Err(SiteError::Malformed);
    }
    Ok(Page {
        has_more: !rooms.is_empty() && more && page < 10_000,
        rooms,
    })
}

fn rooms(game: Option<&str>, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
    let page_string = page_id(page)?;
    let mut params = vec![
        ("m", "LiveList"),
        ("do", "getLiveListByPage"),
        ("tagAll", "0"),
    ];
    if let Some(id) = game {
        positive(id)?;
        params.push(("gameId", id));
    }
    params.push(("page", &page_string));
    listing(&http::get(ROOMS, &params, WEB, cancel)?, page, false)
}

fn object(value: &str) -> SiteResult<Value> {
    // 只接受 JSON 对象前缀。后续脚本留在原始字符串，不做替换、求值或执行。
    let mut stream = serde_json::Deserializer::from_str(value.trim_start()).into_iter::<Value>();
    stream
        .next()
        .and_then(Result::ok)
        .filter(Value::is_object)
        .ok_or(SiteError::Malformed)
}

fn variable(document: &str, marker: &str) -> SiteResult<Value> {
    let (_, value) = document.split_once(marker).ok_or(SiteError::Malformed)?;
    object(
        value
            .trim_start()
            .strip_prefix('=')
            .ok_or(SiteError::Malformed)?,
    )
}

fn page(
    id: &str,
    cookie: Option<reqwest::header::HeaderValue>,
    cancel: &AtomicBool,
) -> SiteResult<String> {
    if id.len() > 40 {
        return Err(SiteError::InvalidInput);
    }
    http::html_with_cookie(WEB, id, cookie, cancel)
}

fn live(value: &Value) -> SiteResult<bool> {
    if value["isReplay"] == true || number(&value["isReplay"]) == Some(1) {
        return Ok(false);
    }
    let status = &value["isOn"];
    status
        .as_bool()
        .or_else(|| number(status).filter(|n| *n <= 1).map(|n| n == 1))
        .ok_or(SiteError::Malformed)
}

fn detail(data: &Value, profile: &Value, requested: &str) -> SiteResult<Room> {
    let id = required(&data["profileRoom"])?;
    if number(&profile["profileRoom"]) != Some(id)
        || (requested.bytes().all(|b| b.is_ascii_digit()) && positive(requested)? != id)
    {
        return Err(SiteError::NotFound);
    }
    let mut title = text(&data["introduction"], 256);
    if title.is_empty() {
        title = format!("直播间 {id}");
    }
    Ok(Room {
        site: SITE.into(),
        id: id.to_string(),
        title,
        anchor: text(&profile["nick"], 64),
        cover: image(&data["screenshot"]),
        directory_cover: None,
        avatar: image(&profile["avatar"]),
        online: number(&data["totalCount"]).unwrap_or_default(),
        live: live(data)?,
        introduction: text(&data["introduction"], 1024),
        live_started_at: None,
    })
}

fn streaming(doc: &str, data: &Value, id: u64) -> SiteResult<Value> {
    if required(&data["profileRoom"])? != id {
        return Err(SiteError::NotFound);
    }
    if !live(data)? {
        return Err(SiteError::Offline);
    }
    for key in ["isPayRoom", "isSecret", "isRedirectHuya"] {
        if data[key] != false && number(&data[key]) != Some(0) {
            return Err(SiteError::Forbidden);
        }
    }
    let config = doc
        .split_once("var hyPlayerConfig")
        .ok_or(SiteError::Malformed)?
        .1;
    let (_, value) = config.split_once("stream:").ok_or(SiteError::Unsupported)?;
    let stream = object(value)?;
    if required(&stream["data"][0]["gameLiveInfo"]["profileRoom"])? != id {
        return Err(SiteError::Malformed);
    }
    Ok(stream)
}

/// 供弹幕连接独立调用，仅返回公开的 yyid、频道和子频道，避免暴露接口响应与播放地址。
pub fn huya_channel(room: &str, cancel: &AtomicBool) -> SiteResult<[u64; 3]> {
    Huya::chat_channel(room, cancel).map(|(ids, _)| ids)
}

fn channel(profile: &Value, stream: &Value) -> Option<([u64; 3], Option<u64>)> {
    let yyid = required(&profile["yyid"]).ok()?;
    let presenter = required(&profile["lp"])
        .ok()
        .filter(|&id| id <= i64::MAX as u64);
    stream["data"][0]["gameStreamInfoList"]
        .as_array()?
        .iter()
        .take(16)
        .find_map(|line| {
            let ids = [
                yyid,
                required(&line["lChannelId"]).ok()?,
                required(&line["lSubChannelId"]).ok()?,
            ];
            Some((ids, presenter))
        })
}

fn load(
    room: &Room,
    cookie: Option<reqwest::header::HeaderValue>,
    cancel: &AtomicBool,
) -> SiteResult<Value> {
    http::check(cancel)?;
    if room.site != SITE {
        return Err(SiteError::InvalidInput);
    }
    if !room.live {
        return Err(SiteError::Offline);
    }
    let id = positive(&room.id)?;
    let doc = page(&room.id, cookie, cancel)?;
    streaming(&doc, &variable(&doc, "var TT_ROOM_DATA")?, id)
}

fn initial(doc: &str, requested: &str) -> SiteResult<(crate::Playback, Option<Interaction>)> {
    let status = variable(doc, "var TT_ROOM_DATA")?;
    let profile = variable(doc, "var TT_PROFILE_INFO")?;
    let room = detail(&status, &profile, requested)?;
    let data = streaming(doc, &status, positive(&room.id)?)?;
    let qualities = playback::qualities(&data)?;
    let first = qualities.first().ok_or(SiteError::Unsupported)?;
    let sources = playback::sources(&data, first)?;
    let playback = crate::Playback {
        room,
        qualities,
        sources,
    };
    // 频道和线路取自同一场次。缺少频道时仍能播放视频。
    Ok((
        playback,
        channel(&profile, &data).map(|(channel, presenter)| match presenter {
            Some(presenter) => Interaction::HuyaWithPresenter { channel, presenter },
            None => Interaction::Huya(channel),
        }),
    ))
}

impl LiveSite for Huya {
    fn start_playback(&self, id: &str, cancel: &AtomicBool) -> SiteResult<crate::Playback> {
        self.start_with_interaction(id, cancel)
            .map(|(playback, _)| playback)
    }
    fn start_with_interaction(
        &self,
        id: &str,
        cancel: &AtomicBool,
    ) -> SiteResult<(crate::Playback, Option<Interaction>)> {
        let id = id.trim();
        let doc = page(id, None, cancel)?;
        http::check(cancel)?;
        initial(&doc, id)
    }

    fn id(&self) -> &'static str {
        SITE
    }
    fn categories(&self, cancel: &AtomicBool) -> SiteResult<Vec<Category>> {
        let mut categories = Vec::new();
        for (id, name) in PARENTS {
            let data = http::get(GAMES, &[("bussType", id)], WEB, cancel)?;
            categories.extend(areas(&data, id, name)?);
        }
        Ok(categories)
    }
    fn category_rooms(
        &self,
        category: &Category,
        page: u32,
        cancel: &AtomicBool,
    ) -> SiteResult<Page> {
        rooms(Some(&category.id), page, cancel)
    }
    fn recommend(&self, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        rooms(None, page, cancel)
    }
    fn search(&self, keyword: &str, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        listing(&search_data(keyword, page, "4", cancel)?, page, true)
    }
    fn search_anchors(&self, keyword: &str, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        parse_listing(&search_data(keyword, page, "1", cancel)?, page, Some("1"))
    }
    fn room_detail(&self, id: &str, cancel: &AtomicBool) -> SiteResult<Room> {
        let id = id.trim();
        let doc = page(id, None, cancel)?;
        detail(
            &variable(&doc, "var TT_ROOM_DATA")?,
            &variable(&doc, "var TT_PROFILE_INFO")?,
            id,
        )
    }
    fn follow_preview(&self, id: &str, cancel: &AtomicBool) -> SiteResult<crate::FollowPreview> {
        let room = self.room_detail(id, cancel)?;
        Ok(crate::FollowPreview {
            live: room.live,
            started_at: room.live_started_at,
            title: (!room.title.is_empty()).then_some(room.title),
            cover: (!room.cover.is_empty()).then_some(room.cover),
            directory_cover: None,
            online: room.live.then_some(room.online),
        })
    }
    fn qualities(&self, room: &Room, cancel: &AtomicBool) -> SiteResult<Vec<Quality>> {
        playback::qualities(&load(room, None, cancel)?)
    }
    fn streams(
        &self,
        room: &Room,
        quality: &Quality,
        cancel: &AtomicBool,
    ) -> SiteResult<Vec<Source>> {
        playback::sources(&load(room, None, cancel)?, quality)
    }
}

impl LiveSite for HuyaAuth {
    fn id(&self) -> &'static str {
        SITE
    }
    fn start_playback(&self, id: &str, cancel: &AtomicBool) -> SiteResult<crate::Playback> {
        self.start_with_interaction(id, cancel)
            .map(|(playback, _)| playback)
    }
    fn start_with_interaction(
        &self,
        id: &str,
        cancel: &AtomicBool,
    ) -> SiteResult<(crate::Playback, Option<Interaction>)> {
        self.0.check_active()?;
        let id = id.trim();
        let doc = page(id, self.cookie_header(), cancel)?;
        http::check(cancel)?;
        initial(&doc, id)
    }
    fn categories(&self, cancel: &AtomicBool) -> SiteResult<Vec<Category>> {
        self.0.check_active()?;
        Huya.categories(cancel)
    }
    fn category_rooms(
        &self,
        category: &Category,
        page: u32,
        cancel: &AtomicBool,
    ) -> SiteResult<Page> {
        self.0.check_active()?;
        Huya.category_rooms(category, page, cancel)
    }
    fn recommend(&self, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        self.0.check_active()?;
        Huya.recommend(page, cancel)
    }
    fn search(&self, keyword: &str, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        self.0.check_active()?;
        Huya.search(keyword, page, cancel)
    }
    fn search_anchors(&self, keyword: &str, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        self.0.check_active()?;
        Huya.search_anchors(keyword, page, cancel)
    }
    fn room_detail(&self, id: &str, cancel: &AtomicBool) -> SiteResult<Room> {
        self.0.check_active()?;
        let id = id.trim();
        let doc = page(id, self.cookie_header(), cancel)?;
        detail(
            &variable(&doc, "var TT_ROOM_DATA")?,
            &variable(&doc, "var TT_PROFILE_INFO")?,
            id,
        )
    }
    fn qualities(&self, room: &Room, cancel: &AtomicBool) -> SiteResult<Vec<Quality>> {
        self.0.check_active()?;
        playback::qualities(&load(room, self.cookie_header(), cancel)?)
    }
    fn streams(
        &self,
        room: &Room,
        quality: &Quality,
        cancel: &AtomicBool,
    ) -> SiteResult<Vec<Source>> {
        self.0.check_active()?;
        playback::sources(&load(room, self.cookie_header(), cancel)?, quality)
    }
}
