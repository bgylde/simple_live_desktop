//! 抖音只读接口。分区和房间页仅提取公开序列化数据，不执行脚本、
//! 生成签名或模拟用户身份。拒绝后不重放，也不切换访问方式。
mod cover;
mod direct;
mod feed;
mod guest;
mod interaction;
mod pace;

pub use cover::DirectoryCover;
pub use guest::DouyinGuest;
pub use interaction::DouyinChat;

use crate::{
    Category, Interaction, LiveSite, Page, Playback, Quality, Room, RoomEntry, SiteError,
    SiteResult, Source, VideoCodec,
    fields::{array, image, number, page_id, positive, required, text},
    http,
};
use reqwest::{Url, header::HeaderValue};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::atomic::AtomicBool};

const SITE: &str = "douyin";
const WEB: &str = "https://live.douyin.com/";
const LIST: &str = "https://live.douyin.com/webcast/web/partition/detail/room/v2/";
const SEARCH: &str = "https://www.douyin.com/aweme/v1/web/live/search/";
const REFLOW: &str = "https://webcast.amemv.com/webcast/room/reflow/info/";
#[cfg(test)]
const RECOMMENDED: &str = "720,1";
const LIST_SIZE: u32 = 15;
const SEARCH_SIZE: u32 = 10;

/// SDK 和直链都可能因 FLV 优先而改变菜单顺序。只比较直链表中已有明确等级的 ID。
pub(super) fn quality_rank(id: &str) -> Option<u64> {
    direct::LEVELS
        .iter()
        .rev()
        .position(|&(known, _, _)| known == id)
        .map(|index| index as u64)
}

#[derive(Clone, Default)]
pub struct Douyin {
    ttwid: Option<HeaderValue>,
    session: Option<crate::account::AccountSession>,
}

impl Douyin {
    pub const GUEST: Self = Self {
        ttwid: None,
        session: None,
    };

    /// 使用统一账号会话（完整登录态或访客 ttwid）。
    pub fn with_session(session: crate::account::AccountSession) -> Self {
        // 不单独缓存会话内的 ttwid，退出或切换账号时所有副本一起失效。
        Self {
            ttwid: None,
            session: (session.site() == crate::SiteId::Douyin).then_some(session),
        }
    }

    /// 仅显式配置的当前访客使用。访客标识只发往本站直播间及其同源互动接口。
    pub fn with_ttwid(input: Vec<u8>) -> SiteResult<Self> {
        let input = zeroize::Zeroizing::new(input);
        let raw = std::str::from_utf8(&input).map_err(|_| SiteError::InvalidInput)?;
        let value = raw.strip_prefix("ttwid=").unwrap_or(raw);
        if value.trim_end_matches('=').is_empty() || value.trim_end_matches('=').contains('=') {
            return Err(SiteError::InvalidInput);
        }
        let cookie = guest::visitor_cookie(value).ok_or(SiteError::InvalidInput)?;
        Ok(Self {
            ttwid: Some(cookie),
            session: None,
        })
    }

    fn request_cookie(&self) -> Option<HeaderValue> {
        self.session
            .as_ref()
            .and_then(|s| s.header_value().ok())
            .or_else(|| self.ttwid.clone())
    }

    // 访客 ttwid 只用于房间及其互动请求，不能作为分区或搜索的登录凭据。
    fn login_cookie(&self) -> Option<HeaderValue> {
        self.session
            .as_ref()
            .filter(|s| !s.is_visitor_only())?
            .header_value()
            .ok()
    }

    fn is_logged_in(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.is_active() && !s.is_visitor_only())
    }
}

fn denied(s: &str) -> bool {
    let s = s.to_ascii_lowercase();
    [
        "登录",
        "签名",
        "验证",
        "无权限",
        "禁止访问",
        "captcha",
        "login",
        "signature",
    ]
    .iter()
    .any(|marker| s.contains(marker))
}

fn response(body: &[u8]) -> SiteResult<Value> {
    // 受限的匿名接口也可能返回 HTTP 200、零长正文或验证网页。
    let body = body
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(body)
        .trim_ascii();
    if body.starts_with(b"<") {
        if let Ok(doc) = std::str::from_utf8(body) {
            check_page_access(doc)?;
        }
        return Err(SiteError::Forbidden);
    }
    if body.is_empty() {
        return Err(SiteError::Forbidden);
    }
    let data: Value = serde_json::from_slice(body).map_err(|_| SiteError::Malformed)?;
    check_response(&data, true)?;
    Ok(data)
}

// 页面内的 roomsData 通常不含 status_code。若站点给出了状态，仍按接口的规则校验。
fn check_response(data: &Value, require_status: bool) -> SiteResult<()> {
    match number(&data["status_code"]) {
        Some(429) => Err(SiteError::RateLimited),
        Some(410) => Err(SiteError::Expired),
        Some(404) => Err(SiteError::NotFound),
        Some(412) => Err(SiteError::VerificationRequired),
        _ if [data, &data["data"]]
            .iter()
            .any(|scope| !scope["verify_center_decision_conf"].is_null()) =>
        {
            Err(SiteError::VerificationRequired)
        }
        Some(401 | 403 | 2483) => Err(SiteError::Forbidden),
        _ if [data, &data["data"]].iter().any(|scope| {
            protected(scope)
                || ["status_msg", "message", "prompts"]
                    .iter()
                    .any(|key| scope[*key].as_str().is_some_and(denied))
        }) =>
        {
            Err(SiteError::Forbidden)
        }
        Some(0) if !data["data"].is_null() => Ok(()),
        None if !require_status && data.get("status_code").is_none() => Ok(()),
        _ => Err(SiteError::Malformed),
    }
}

fn check_page_access(doc: &str) -> SiteResult<()> {
    let title = doc
        .split_once("<title>")
        .and_then(|(_, s)| s.split_once("</title>"))
        .map_or("", |(s, _)| s);
    if doc.contains("__ac_nonce") || title.contains("安全验证") || title.contains("验证码") {
        return Err(SiteError::VerificationRequired);
    }
    if doc.trim().is_empty() || denied(title) {
        return Err(SiteError::Forbidden);
    }
    Ok(())
}

/// 页面有多个分块，初始 roomStore 可能是空壳。仅解出带目标字段的 JSON 字符串，
/// 再用流式反序列化读取该字段。不把脚本后缀或 HTML 当作可执行内容。
pub(crate) fn embedded(doc: &str, field: &str) -> SiteResult<Value> {
    check_page_access(doc)?;
    let marker = format!("\"{field}\"");
    let mut empty = false;
    for line in pace::records(doc) {
        let mut rest = line.as_str();
        while let Some((_, tail)) = rest.split_once(&marker) {
            let Some(raw) = tail.trim_start().strip_prefix(':') else {
                rest = tail;
                continue;
            };
            let mut values = serde_json::Deserializer::from_str(raw).into_iter::<Value>();
            let value = values
                .next()
                .and_then(Result::ok)
                .ok_or(SiteError::Malformed)?;
            if field != "roomStore" {
                // 目录和分区的流式首屏可能先出现空壳。明确给出的空列表、
                // 状态码或任何限制必须保留，不能继续找下一条记录覆盖它。
                if value.is_null() || value.as_object().is_some_and(|object| object.is_empty()) {
                    rest = &raw[values.byte_offset()..];
                    continue;
                }
                return Ok(value);
            }
            let info = &value["roomInfo"];
            let room = &info["room"];
            // 空壳和实际数据可能在同一串静态记录中。不得越过任何验证或限制。
            for scope in [&value, info, room] {
                check_access(scope)?;
            }
            if room.is_object() && (!room["status"].is_null() || !room["id_str"].is_null()) {
                return Ok(value);
            }
            empty = true;
            rest = &raw[values.byte_offset()..];
        }
    }
    if empty {
        Err(SiteError::NotFound)
    } else {
        Err(SiteError::Malformed)
    }
}

fn partition(item: &Value) -> SiteResult<(String, String)> {
    let part = &item["partition"];
    let id = required(&part["id_str"])?;
    let kind = required(&part["type"])?;
    let name = text(&part["title"], 64);
    if name.is_empty() {
        return Err(SiteError::Malformed);
    }
    Ok((format!("{id},{kind}"), name))
}

fn areas(doc: &str) -> SiteResult<Vec<Category>> {
    let data = embedded(doc, "categoryData")?;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for group in array(&data)? {
        let (parent_id, parent_name) = partition(group)?;
        let children = group
            .get("sub_partition")
            .map(array)
            .transpose()?
            .unwrap_or_default();
        for item in std::iter::once(group).chain(children) {
            let (id, name) = partition(item)?;
            if seen.insert(id.clone()) {
                out.push(Category {
                    id,
                    name,
                    parent_id: parent_id.clone(),
                    parent_name: parent_name.clone(),
                    icon: picture(&item["partition"]["icon"]),
                });
            }
            if out.len() > 2048 {
                return Err(SiteError::Malformed);
            }
        }
    }
    // 首页也会单独列出未包含在 categoryData 的推荐分区。先保留原有父子顺序，
    // 再将额外的有效分区放入独立组。不能将推荐分区当作正在直播的房间。
    if let Ok(extra) = embedded(doc, "recommendCategoryData")
        && let Some(extra) = extra.as_array()
    {
        for item in extra.iter().take(128) {
            if let Ok((id, name)) = partition(item)
                && seen.insert(id.clone())
                && out.len() < 2048
            {
                out.push(Category {
                    id,
                    name,
                    parent_id: "recommended".into(),
                    parent_name: "推荐分区".into(),
                    icon: picture(&item["partition"]["icon"]),
                });
            }
        }
    }
    Ok(out)
}

pub(super) const IMAGE_HOST_SUFFIXES: &[&str] = &[
    ".douyinpic.com",
    ".byteimg.com",
    ".douyinstatic.com",
    ".pstatp.com",
    ".bytednsdoc.com",
];

fn picture(value: &Value) -> String {
    value["url_list"]
        .as_array()
        .and_then(|items| {
            items.iter().take(8).find_map(|x| {
                IMAGE_HOST_SUFFIXES
                    .iter()
                    .find_map(|suffix| image(x, suffix))
            })
        })
        .unwrap_or_default()
}

/// 房间主页号和某一场的 id_str 不可互换。多个有效主页号必须一致。
fn stable_id(info: &Value) -> SiteResult<u64> {
    profile_id(info, &info["room"])
}

fn profile_id(info: &Value, room: &Value) -> SiteResult<u64> {
    optional_profile_id(info, room)?.ok_or(SiteError::Malformed)
}

fn optional_profile_id(info: &Value, room: &Value) -> SiteResult<Option<u64>> {
    let mut id = None;
    for field in [
        &info["web_rid"],
        &room["owner"]["web_rid"],
        &info["anchor"]["web_rid"],
    ] {
        if field.is_null() || field == "" || number(field) == Some(0) {
            continue;
        }
        let candidate = required(field)?;
        if candidate >= 10_000_000_000_000_000
            || id
                .replace(candidate)
                .is_some_and(|previous| previous != candidate)
        {
            return Err(SiteError::Malformed);
        }
    }
    Ok(id)
}

fn live_state(room: &Value, listing: bool) -> SiteResult<bool> {
    match number(&room["status"]) {
        Some(v) => Ok(v == 2),
        None if room.is_object() && listing && room["status"].is_null() => Ok(true),
        _ => Err(SiteError::Malformed),
    }
}

fn metadata(info: &Value, listing: bool) -> SiteResult<Room> {
    room_metadata(info, &info["room"], listing, true)
}

fn room_metadata(info: &Value, room: &Value, listing: bool, allow_cover: bool) -> SiteResult<Room> {
    let live = live_state(room, listing)?;
    let id = profile_id(info, room)?;
    // 与 UWP 一致，开播取 owner，停播取 anchor。空字符串与无效图片逐字段回退。
    let owner = &room["owner"];
    let anchor = &info["anchor"];
    let profiles = if live {
        [owner, anchor]
    } else {
        [anchor, owner]
    };
    let mut title = text(&room["title"], 256);
    if title.is_empty() {
        title = format!("直播间 {id}");
    }
    let mut out = Room {
        site: SITE.into(),
        id: id.to_string(),
        title,
        anchor: profiles
            .into_iter()
            .map(|v| text(&v["nickname"], 64))
            .find(|s| !s.is_empty())
            .unwrap_or_default(),
        avatar: profiles
            .into_iter()
            .map(|v| picture(&v["avatar_thumb"]))
            .find(|s| !s.is_empty())
            .unwrap_or_default(),
        live,
        ..Room::default()
    };
    if live {
        // 同一批次可以夹带受限房间，不能让单张卡片的图片请求继承外层的许可。
        let cover = &room["cover"];
        if allow_cover
            && [info, room, cover]
                .into_iter()
                .all(|v| check_access(v).is_ok())
        {
            (out.cover, out.directory_cover) = cover::select(cover, listing);
        }
        out.online = number(&room["room_view_stats"]["display_value"])
            .or_else(|| number(&room["user_count_str"]))
            .or_else(|| number(&room["stats"]["total_user"]))
            .unwrap_or_default();
    }
    if !listing {
        out.introduction = [owner, anchor]
            .into_iter()
            .map(|v| text(&v["signature"], 1024))
            .find(|s| !s.is_empty())
            .unwrap_or_default();
    }
    Ok(out)
}

fn listing(data: &Value, page: u32, search: bool) -> SiteResult<Page> {
    let block = if search { data } else { &data["data"] };
    if !search {
        check_response(block, false)?;
    }
    listing_block(block, &data["has_more"], page, search)
}

fn listing_room(info: &Value, room: &Value, access: SiteResult<()>) -> SiteResult<Option<Room>> {
    match room_metadata(info, room, true, access.is_ok()) {
        Ok(card) => Ok(Some(card)),
        Err(error) => {
            access?;
            if optional_profile_id(info, room)?.is_some() {
                return Err(error);
            }
            // 只有本场 id_str、缺稳定主页号的卡片无法跳转。只有通过权限、
            // 身份和状态检查的占位可跳过，分页仍按原始行数计算。
            for scope in [info, room] {
                check_response(scope, false)?;
            }
            required(&room["id_str"])?;
            live_state(room, true)?;
            Ok(None)
        }
    }
}

fn search_room(row: &Value) -> SiteResult<Option<Room>> {
    let lives = &row["lives"];
    let access = check_access(row).and_then(|_| check_access(lives));
    // UWP 对 rawdata 先取 ToString 再解析，两种 JSON 表示都能读。
    // 搜索结果外层的限制也适用于封面；纯验证卡片不能被解释成空结果。
    let invalid = access.err().unwrap_or(SiteError::Malformed);
    let decoded;
    let room = match &lives["rawdata"] {
        Value::String(raw) => {
            decoded = serde_json::from_str(raw).map_err(|_| invalid)?;
            &decoded
        }
        raw @ Value::Object(_) => raw,
        _ => return Err(invalid),
    };
    listing_room(&Value::Null, room, access)
}

fn listing_block(block: &Value, outer_more: &Value, page: u32, search: bool) -> SiteResult<Page> {
    let rows = array(&block["data"])?;
    if rows.len() > 200 {
        return Err(SiteError::Malformed);
    }
    let mut rooms = Vec::new();
    let mut seen = HashSet::new();
    for row in rows {
        let card = if search {
            search_room(row)?
        } else {
            listing_room(row, &row["room"], Ok(()))?
        };
        if let Some(room) = card
            && seen.insert(room.id.clone())
        {
            rooms.push(room);
        }
    }
    if rooms.is_empty() && !rows.is_empty() {
        return Err(SiteError::Malformed);
    }
    // 有明确结束标志时，即使该页恰好满额也应停止。缺失标志时按去重前的行数判断。
    let more = match block
        .get("has_more")
        .filter(|v| !v.is_null())
        .unwrap_or(outer_more)
    {
        Value::Null => rows.len() >= (if search { SEARCH_SIZE } else { LIST_SIZE }) as usize,
        Value::Bool(more) => *more,
        Value::String(s) if s.eq_ignore_ascii_case("false") => false,
        Value::String(s) if s.eq_ignore_ascii_case("true") => true,
        value => number(value).ok_or(SiteError::Malformed)? != 0,
    };
    // 空续批若仍明确声明有后续，保留原卡片和当前页码供用户重试。
    if page > 1 && rows.is_empty() {
        return if more {
            Err(SiteError::Malformed)
        } else {
            Ok(Page::default())
        };
    }
    // 同首屏 roomsData，分区列表的 offset 表示下一批起点。重复批次、跳批或
    // 非固定步长不能继续按页码推算；让调用端保留旧列表和重试入口。
    // 搜索使用独立协议，不能把搜索游标当作分区偏移。
    if !search && page > 1 {
        let size = u64::from(LIST_SIZE);
        let end = u64::from(page) * size;
        if !block["offset"].is_null() {
            let next = number(&block["offset"]).ok_or(SiteError::Malformed)?;
            if next < end - size + rows.len() as u64 || next > end || (more && next != end) {
                return Err(SiteError::Malformed);
            }
        }
        if more && !block["count"].is_null() && number(&block["count"]) != Some(size) {
            return Err(SiteError::Malformed);
        }
    }
    Ok(Page {
        has_more: !rooms.is_empty() && page < 10_000 && more,
        rooms,
    })
}

fn page_offset(page: u32, size: u32) -> SiteResult<String> {
    page_id(page)?;
    Ok(((page - 1) * size).to_string())
}

/// 官方分类页直接提供首批直播卡片。只取 roomsData，不读取页面内的预览流作为播放源。
/// offset 是下一批起点。接口后续按每页 15 条取数，偏移对不上时停止，防止跳页。
fn first_page(doc: &str) -> SiteResult<Page> {
    let block = embedded(doc, "roomsData")?;
    check_response(&block, false)?;
    let mut page = listing_block(&block, &Value::Null, 1, false)?;
    page.has_more &= number(&block["offset"]) == Some(u64::from(LIST_SIZE))
        && number(&block["count"]) == Some(u64::from(LIST_SIZE));
    Ok(page)
}

fn has_ttwid(cookie: &HeaderValue) -> bool {
    cookie
        .to_str()
        .is_ok_and(|raw| raw.split(';').any(|part| part.trim().starts_with("ttwid=")))
}

fn merge_ttwid(existing: Option<HeaderValue>, ttwid: &str) -> Option<HeaderValue> {
    if ttwid.is_empty()
        || ttwid.len() > 1024
        || !ttwid
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"\";,\\ ".contains(&b))
    {
        return existing;
    }
    let combined = match existing.as_ref().and_then(|v| v.to_str().ok()) {
        Some(raw) if !raw.is_empty() => format!("{raw}; ttwid={ttwid}"),
        _ => format!("ttwid={ttwid}"),
    };
    let raw = zeroize::Zeroizing::new(combined);
    let mut header = HeaderValue::from_str(&raw).ok()?;
    header.set_sensitive(true);
    Some(header)
}

fn fetch_live_ttwid(cancel: &AtomicBool) -> Option<String> {
    http::wait(cancel, async {
        let response = http::browser_client()?
            .get(WEB)
            .header(reqwest::header::REFERER, WEB)
            .header(reqwest::header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9")
            .send()
            .await
            .map_err(http::network)?;
        let value = response
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .find_map(|v| {
                v.to_str()
                    .ok()?
                    .split(';')
                    .next()?
                    .trim()
                    .strip_prefix("ttwid=")
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            });
        value.ok_or(SiteError::Forbidden)
    })
    .ok()
}

fn partition_ids(id: &str) -> SiteResult<(u64, u64)> {
    let (partition, kind) = id.split_once(',').ok_or(SiteError::InvalidInput)?;
    Ok((positive(partition)?, positive(kind)?))
}

fn directory_path(partition: u64, kind: u64) -> String {
    // 首页链接顺序是 type_id，与 UWP 保存的 id,type 相反。
    format!("categorynew/{kind}_{partition}")
}

// 每批只允许一次 GET，首批从公开分类页取，后续使用原站分区偏移。
fn directory_page(
    site: &Douyin,
    id: &str,
    page: u32,
    cancel: &AtomicBool,
    fetch: impl FnOnce(&str, &[(&str, &str)], Option<HeaderValue>) -> SiteResult<Vec<u8>>,
) -> SiteResult<Page> {
    let offset = page_offset(page, LIST_SIZE)?;
    let (partition, kind) = partition_ids(id)?;
    http::check(cancel)?;
    if page == 1 {
        let path = directory_path(partition, kind);
        let bytes = fetch(&format!("{WEB}{path}"), &[], site.login_cookie())?;
        http::check(cancel)?;
        let doc = std::str::from_utf8(&bytes).map_err(|_| SiteError::Malformed)?;
        let result = first_page(doc)?;
        #[cfg(test)]
        tests::directory_shape(doc, &result, partition, kind)?;
        http::check(cancel)?;
        return Ok(result);
    }
    // 页面没有下一批的静态链接。沿用原接口的真实偏移，遇到限制直接上报，不重放首批。
    let bytes = fetch(
        LIST,
        &[
            ("aid", "6383"),
            ("app_name", "douyin_web"),
            ("live_id", "1"),
            ("device_platform", "web"),
            ("language", "zh-CN"),
            ("count", &LIST_SIZE.to_string()),
            ("offset", &offset),
            ("partition", &partition.to_string()),
            ("partition_type", &kind.to_string()),
            ("req_from", "2"),
        ],
        site.login_cookie(),
    )?;
    http::check(cancel)?;
    #[cfg(test)]
    eprintln!("directory_response_empty={}", bytes.trim_ascii().is_empty());
    let result = listing(&response(&bytes)?, page, false)?;
    http::check(cancel)?;
    Ok(result)
}

fn room_info(doc: &str, expected: u64) -> SiteResult<Value> {
    let mut state = embedded(doc, "roomStore")?;
    let info = state["roomInfo"].take();
    if stable_id(&info)? != expected {
        return Err(SiteError::NotFound);
    }
    Ok(info)
}

fn web_room(
    id: &str,
    cancel: &AtomicBool,
    resolve: bool,
    visitor: Option<&HeaderValue>,
) -> SiteResult<Value> {
    let expected = positive(id)?;
    let (doc, _) = guest::page(id, cancel, visitor)?;
    let mut info = room_info(&doc, expected)?;
    if resolve && number(&info["room"]["status"]) == Some(2) {
        resolve_streams(&doc, &mut info)?;
    }
    http::check(cancel)?;
    Ok(info)
}

fn resolve_streams(doc: &str, info: &mut Value) -> SiteResult<()> {
    let Some(path) = sdk_path(info)? else {
        return Ok(());
    };
    let pull = info.pointer_mut(path).ok_or(SiteError::Malformed)?;
    if let Some(reference) = pull["stream_data"].as_str().filter(|s| s.starts_with('$')) {
        pull["stream_data"] = Value::String(pace::text(doc, reference)?);
    }
    Ok(())
}

/// 只读取当前使用的配置。未选中的 web_stream_url 可能是另一编码或引用其它分块。
fn sdk_path(info: &Value) -> SiteResult<Option<&'static str>> {
    for (root, path) in [
        (
            &info["room"]["stream_url"],
            "/room/stream_url/live_core_sdk_data/pull_data",
        ),
        (
            &info["web_stream_url"],
            "/web_stream_url/live_core_sdk_data/pull_data",
        ),
    ] {
        check_access(root)?;
        check_access(&root["live_core_sdk_data"])?;
        if let Some(pull) = info.pointer(path) {
            check_access(pull)?;
            if !pull["stream_data"].is_null() {
                return Ok(Some(path));
            }
            check_access(&pull["options"])?;
        }
    }
    Ok(None)
}

fn check_access(scope: &Value) -> SiteResult<()> {
    if !scope["verify_center_decision_conf"].is_null() {
        return Err(SiteError::VerificationRequired);
    }
    if protected(scope) {
        return Err(SiteError::Forbidden);
    }
    Ok(())
}

fn protected(room: &Value) -> bool {
    [
        "mosaic_status",
        "is_paid",
        "login_required",
        "is_secret",
        "need_sign",
        "drm",
        "is_drm",
        "drm_type",
        "encrypted",
        "is_encrypted",
        "enableEncryption",
    ]
    .iter()
    .any(|k| !room[*k].is_null() && room[*k] != false && number(&room[*k]) != Some(0))
        || number(&room["paid_live_data"]["paid_type"]).is_some_and(|n| n != 0)
}

fn source(raw: &str, id: &str, index: usize, video_codec: VideoCodec) -> SiteResult<Source> {
    // 只升级到原主机 HTTPS，不改路径、查询串或签名。
    if raw.len() > 8192
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(SiteError::Malformed);
    }
    let secure;
    let raw = if let Some(rest) = raw.strip_prefix("http://") {
        secure = format!("https://{rest}");
        secure.as_str()
    } else {
        raw
    };
    if raw
        .strip_prefix("https://")
        .and_then(|path| path.split(['/', '?']).next())
        .is_none_or(|host| host.is_empty() || host.contains('@'))
    {
        return Err(SiteError::Unsupported);
    }
    let url = Url::parse(raw).map_err(|_| SiteError::Malformed)?;
    let hls = url
        .path()
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("m3u8"));
    if url.scheme() != "https"
        || url.port().is_some()
        || !url
            .domain()
            .filter(|h| !h.split('.').any(str::is_empty))
            .is_some_and(|h| h.ends_with(".douyincdn.com") || h.ends_with(".douyinliving.com"))
        || (!hls && !url.path().ends_with(".flv"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(SiteError::Unsupported);
    }
    let mut expiry = None;
    for (k, v) in url.query_pairs() {
        let time = match k.as_ref() {
            "expire" | "expires" | "expire_time" | "deadline" => {
                v.parse::<u64>().map_err(|_| SiteError::Malformed)?
            }
            "wsTime" | "txTime" => u64::from_str_radix(&v, 16).map_err(|_| SiteError::Malformed)?,
            _ => continue,
        };
        expiry = Some(time.min(expiry.unwrap_or(time)));
    }
    // 仅接受公开返回的完整地址，不拼接签名或额外参数。
    let file = json!({"url":raw,"line_id":index.to_string(),"quality_id":id,"expires_at":expiry,
        "protocol": if hls { "hls" } else { "http-flv" },
        "headers":{"User-Agent":http::USER_AGENT,"Referer":WEB}});
    let stream = http::media_stream(&file)?;
    Ok(Source {
        label: if hls {
            format!("线路 {index} · HLS")
        } else {
            format!("线路 {index}")
        },
        stream,
        video_codec,
    })
}

/// 编码声明只用于筛选和排序，仍由解封装器验证载荷。不同键声明冲突时不猜测。
fn candidate(line: &Value) -> SiteResult<VideoCodec> {
    declared_codec(line)?.ok_or(SiteError::Unsupported)
}

fn declared_codec(line: &Value) -> SiteResult<Option<VideoCodec>> {
    check_access(line)?;
    let params = &line["sdk_params"];
    let parsed;
    let params = if let Some(s) = params.as_str() {
        parsed = serde_json::from_str::<Value>(s).map_err(|_| SiteError::Unsupported)?;
        &parsed
    } else {
        params
    };
    check_access(params)?;
    let mut declared = None;
    for name in [params, line].into_iter().flat_map(|scope| {
        ["VCodec", "v_codec", "video_codec"]
            .into_iter()
            .filter_map(move |key| scope.get(key))
    }) {
        let codec = name
            .as_str()
            .and_then(VideoCodec::declared)
            .ok_or(SiteError::Unsupported)?;
        if declared
            .replace(codec)
            .is_some_and(|previous| previous != codec)
        {
            return Err(SiteError::Unsupported);
        }
    }
    Ok(declared)
}

fn record_failure(reason: &mut SiteError, error: SiteError) {
    fn priority(error: &SiteError) -> u8 {
        match error {
            SiteError::VerificationRequired => 4,
            SiteError::Forbidden => 3,
            SiteError::Expired => 2,
            SiteError::Unsupported => 0,
            _ => 1,
        }
    }
    if priority(&error) > priority(reason) {
        *reason = error;
    }
}

fn tracks(info: &Value) -> SiteResult<Vec<(Quality, Vec<Source>)>> {
    let room = &info["room"];
    check_access(room)?;
    check_access(info)?;
    if number(&room["status"]).ok_or(SiteError::Malformed)? != 2 {
        return Err(SiteError::Offline);
    }
    let Some(path) = sdk_path(info)? else {
        return direct::tracks(info);
    };
    let pull = info.pointer(path).ok_or(SiteError::Malformed)?;
    let raw = &pull["stream_data"];
    let parsed;
    let config = if let Some(s) = raw.as_str() {
        if !s.trim_start().starts_with('{') {
            return Err(SiteError::Forbidden);
        }
        parsed = serde_json::from_str::<Value>(s).map_err(|_| SiteError::Malformed)?;
        &parsed
    } else {
        raw
    };
    check_access(config)?;
    check_access(&pull["options"])?;
    let data = &config["data"];
    check_access(data)?;
    if !data.is_object() {
        return Err(SiteError::Forbidden);
    }
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut reason = SiteError::Unsupported;
    let mut entries: Vec<_> = array(&pull["options"]["qualities"])?
        .iter()
        .take(32)
        .collect();
    entries.sort_by_key(|q| std::cmp::Reverse(number(&q["level"])));
    for entry in entries {
        if let Err(error) = check_access(entry) {
            record_failure(&mut reason, error);
            continue;
        }
        if entry["disable"] == true || number(&entry["disable"]).is_some_and(|n| n != 0) {
            continue;
        }
        let id = entry["sdk_key"].as_str().ok_or(SiteError::Malformed)?;
        if id.is_empty()
            || id.len() > 64
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Err(SiteError::Malformed);
        }
        if !seen.insert(id) {
            continue;
        }
        let label = text(&entry["name"], 32);
        let mut lines = Vec::new();
        let group = &data[id];
        // 权限可能直接标在整档上，此时即便主备 URL 都存在也不能选择这一档。
        if let Err(error) = check_access(group) {
            record_failure(&mut reason, error);
            continue;
        }
        // 仅消费主备条目明确下发的线路，不能把 FLV 地址替换扩展名构造清单。
        let mut candidates = Vec::new();
        for line in [&group["main"], &group["backup"]] {
            let codec = match candidate(line) {
                Ok(v) => v,
                Err(error) => {
                    record_failure(&mut reason, error);
                    continue;
                }
            };
            for field in ["flv", "hls", "m3u8", "hls_url", "m3u8_url"] {
                if let Some(address) = line[field].as_str().filter(|s| !s.is_empty()) {
                    candidates.push((field != "flv", codec, address));
                }
            }
        }
        candidates.sort_by_key(|(hls, codec, _)| (*hls, *codec));
        let mut urls = HashSet::new();
        let mut priority = None;
        for (hls, codec, address) in candidates {
            match source(address, id, lines.len() + 1, codec) {
                Ok(s) if s.stream.is_hls() == hls => {
                    let key = address
                        .strip_prefix("https://")
                        .or_else(|| address.strip_prefix("http://"))
                        .unwrap_or(address);
                    if urls.insert(key) {
                        priority.get_or_insert((hls, codec));
                        lines.push(s);
                    }
                }
                Ok(_) => (),
                Err(error) => record_failure(&mut reason, error),
            }
        }
        if let Some(priority) = priority {
            let label = if label.is_empty() {
                id.to_string()
            } else {
                label
            };
            found.push((
                priority,
                (
                    Quality {
                        id: id.to_string(),
                        label,
                    },
                    lines,
                ),
            ));
        }
    }
    // 优先使用有效的 FLV，协议相同时维持 AVC 优先及站点的等级顺序。
    found.sort_by_key(|(priority, _)| *priority);
    if found.is_empty() {
        Err(reason)
    } else {
        Ok(found.into_iter().map(|(_, item)| item).collect())
    }
}

fn playback(
    room: &Room,
    cancel: &AtomicBool,
    visitor: Option<&HeaderValue>,
) -> SiteResult<Vec<(Quality, Vec<Source>)>> {
    http::check(cancel)?;
    if room.site != SITE || room.id.len() > 16 {
        return Err(SiteError::InvalidInput);
    }
    if !room.live {
        return Err(SiteError::Offline);
    }
    tracks(&web_room(&room.id, cancel, true, visitor)?)
}

fn initial(info: &Value) -> SiteResult<Playback> {
    initial_sources(info).map(|(playback, _)| playback)
}

fn initial_sources(info: &Value) -> SiteResult<(Playback, Vec<Source>)> {
    let room = metadata(info, false)?;
    if !room.live {
        return Err(SiteError::Offline);
    }
    let mut variants = tracks(info)?;
    let first = variants.first_mut().ok_or(SiteError::Unsupported)?;
    let sources = std::mem::take(&mut first.1);
    let mut qualities = Vec::with_capacity(variants.len());
    let mut additional = Vec::new();
    for (quality, lines) in variants {
        qualities.push(quality);
        additional.extend(lines);
    }
    Ok((
        Playback {
            room,
            qualities,
            sources,
        },
        additional,
    ))
}

fn with_interaction(info: &Value) -> SiteResult<(Playback, Option<DouyinChat>, Vec<Source>)> {
    let (playback, additional) = initial_sources(info)?;
    Ok((playback, DouyinChat::from_room(info), additional))
}

fn guest_playback(
    id: &str,
    cookie_header: Option<&HeaderValue>,
    allow_logged_in: bool,
    cancel: &AtomicBool,
) -> SiteResult<(Playback, Option<Interaction>, Vec<Source>)> {
    let id = web_id(id, cancel)?;
    let (doc, cookie) = guest::page(&id, cancel, cookie_header)?;
    let mut info = room_info(&doc, positive(&id)?)?;
    if number(&info["room"]["status"]) == Some(2) {
        resolve_streams(&doc, &mut info)?;
    }
    let (session, chat, additional) = with_interaction(&info)?;
    let chat = chat.map(Interaction::Douyin).or_else(|| {
        DouyinGuest::from_page(&doc, &info, cookie?, allow_logged_in).map(Interaction::DouyinFetch)
    });
    http::check(cancel)?;
    Ok((session, chat, additional))
}

fn web_id(id: &str, cancel: &AtomicBool) -> SiteResult<String> {
    http::check(cancel)?;
    let id = id.trim();
    let expected = positive(id)?;
    if id.len() <= 16 {
        return Ok(id.into());
    }
    // 旧分享链接使用单场直播的长 ID。关注和历史只保留稳定的 web_rid。
    let bytes = http::bytes(
        REFLOW,
        &[
            ("type_id", "0"),
            ("live_id", "1"),
            ("room_id", id),
            ("version_code", "99.99.99"),
            ("app_id", "6383"),
        ],
        WEB,
        cancel,
    )?;
    let info = response(&bytes)?["data"].take();
    let room = &info["room"];
    if required(&room["id_str"])? != expected {
        return Err(SiteError::NotFound);
    }
    check_access(room)?;
    check_access(&info)?;
    // 长链接可能已换场。统一按稳定主页读取本场播放和互动信息。
    http::check(cancel)?;
    Ok(stable_id(&info)?.to_string())
}

fn lookup(
    id: &str,
    cancel: &AtomicBool,
    resolve: bool,
    visitor: Option<&HeaderValue>,
) -> SiteResult<Value> {
    web_room(&web_id(id, cancel)?, cancel, resolve, visitor)
}

impl LiveSite for Douyin {
    fn id(&self) -> &'static str {
        SITE
    }

    fn categories(&self, cancel: &AtomicBool) -> SiteResult<Vec<Category>> {
        let body = http::bytes_browser_with_cookie(WEB, &[], WEB, self.login_cookie(), cancel)?;
        areas(std::str::from_utf8(&body).map_err(|_| SiteError::Malformed)?)
    }

    fn category_rooms(
        &self,
        category: &Category,
        page: u32,
        cancel: &AtomicBool,
    ) -> SiteResult<Page> {
        directory_page(self, &category.id, page, cancel, |url, params, cookie| {
            let cookie = if page > 1 && !cookie.as_ref().is_some_and(has_ttwid) {
                match fetch_live_ttwid(cancel) {
                    Some(ttwid) => merge_ttwid(cookie, &ttwid),
                    None => cookie,
                }
            } else {
                cookie
            };
            http::bytes_browser_with_cookie(url, params, WEB, cookie, cancel)
        })
    }

    fn recommend(&self, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        feed::load(page, cancel)
    }

    fn search(&self, keyword: &str, page: u32, cancel: &AtomicBool) -> SiteResult<Page> {
        let offset = page_offset(page, SEARCH_SIZE)?;
        let keyword = keyword.trim();
        if keyword.is_empty() || keyword.len() > 384 || keyword.chars().any(char::is_control) {
            return Err(SiteError::InvalidInput);
        }
        let bytes = http::bytes_with_cookie(
            SEARCH,
            &[
                ("device_platform", "webapp"),
                ("aid", "6383"),
                ("channel", "channel_pc_web"),
                ("search_channel", "aweme_live"),
                ("keyword", keyword),
                ("query_correct_type", "1"),
                ("is_filter_search", "0"),
                ("offset", &offset),
                ("count", &SEARCH_SIZE.to_string()),
            ],
            "https://www.douyin.com/",
            self.login_cookie(),
            cancel,
        )?;
        let result = listing(&response(&bytes)?, page, true)?;
        http::check(cancel)?;
        Ok(result)
    }

    fn room_detail(&self, id: &str, cancel: &AtomicBool) -> SiteResult<Room> {
        let cookie = self.request_cookie();
        metadata(&lookup(id, cancel, false, cookie.as_ref())?, false)
    }

    fn live_status(&self, id: &str, cancel: &AtomicBool) -> SiteResult<bool> {
        let cookie = self.request_cookie();
        live_state(&lookup(id, cancel, false, cookie.as_ref())?["room"], false)
    }

    fn follow_preview(&self, id: &str, cancel: &AtomicBool) -> SiteResult<crate::FollowPreview> {
        let cookie = self.request_cookie();
        let info = lookup(id, cancel, false, cookie.as_ref())?;
        let live = live_state(&info["room"], false)?;
        let title = text(&info["room"]["title"], 256);
        let (cover, directory_cover) = cover::select(&info["room"]["cover"], true);
        let online = live
            .then(|| {
                number(&info["room"]["user_count_str"])
                    .or_else(|| number(&info["room"]["user_count"]))
            })
            .flatten();
        Ok(crate::FollowPreview {
            live,
            started_at: None,
            title: (!title.is_empty()).then_some(title),
            cover: (!cover.is_empty()).then_some(cover),
            directory_cover,
            online,
        })
    }

    fn start_playback(&self, id: &str, cancel: &AtomicBool) -> SiteResult<Playback> {
        let cookie = self.request_cookie();
        let session = initial(&lookup(id, cancel, true, cookie.as_ref())?)?;
        http::check(cancel)?;
        Ok(session)
    }

    fn start_with_interaction(
        &self,
        id: &str,
        cancel: &AtomicBool,
    ) -> SiteResult<(Playback, Option<Interaction>)> {
        let cookie = self.request_cookie();
        guest_playback(id, cookie.as_ref(), self.is_logged_in(), cancel)
            .map(|(session, chat, _)| (session, chat))
    }

    fn open_ticket(&self, id: &str, cancel: &AtomicBool) -> SiteResult<(RoomEntry, Vec<Source>)> {
        let cookie = self.request_cookie();
        let (session, chat, additional) =
            guest_playback(id, cookie.as_ref(), self.is_logged_in(), cancel)?;
        Ok((RoomEntry::Playable(session, chat), additional))
    }

    fn qualities(&self, room: &Room, cancel: &AtomicBool) -> SiteResult<Vec<Quality>> {
        let cookie = self.request_cookie();
        Ok(playback(room, cancel, cookie.as_ref())?
            .into_iter()
            .map(|(q, _)| q)
            .collect())
    }

    fn streams(
        &self,
        room: &Room,
        quality: &Quality,
        cancel: &AtomicBool,
    ) -> SiteResult<Vec<Source>> {
        let cookie = self.request_cookie();
        playback(room, cancel, cookie.as_ref())?
            .into_iter()
            .find(|(q, _)| q.id == quality.id)
            .map(|(_, lines)| lines)
            .ok_or(SiteError::Unsupported)
    }
}

#[cfg(test)]
mod tests;
