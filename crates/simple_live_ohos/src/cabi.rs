use crate::demux::{
    EVENT_AUDIO_CONFIG, EVENT_AUDIO_SAMPLE, EVENT_EOF, EVENT_ERROR, EVENT_HEADER, EVENT_NONE,
    EVENT_VIDEO_CONFIG, EVENT_VIDEO_END, EVENT_VIDEO_SAMPLE, MediaEvent, MediaSession,
};
use crate::handles::{self, HandleValue};
use crate::vault;
use serde::Serialize;
use serde_json::{Value, json};
use simple_live_ffi::{
    CategoryInfo, LiveError, RoomInfo, SiteRequest,
    android_douyu::DouyuAction,
    chat::{ChatDetail, ChatItem, ChatListConfig},
    core_api_version,
    library::{
        Collection, ImportSummary, LanIncomingV3, LanSyncModeFfi, LiveLibrary, ZipImport,
        start_lan_receiver_v2,
    },
    login::{
        AccountSnapshot, AccountStateKind, QrPollStatus, account_sign_out, account_snapshot,
        account_validate_cookies, account_web_config, all_account_snapshots,
    },
    lower_playback_quality,
    overlay::{OverlayConfig, create_overlay_layout, valid_overlay_patterns},
    playback::{RoomEntry, SourceVideoCodec},
    updates::{AppUpdateStatus, check_harmonyos_update},
    webdav::{DavSyncModeFfi, DavSyncResultFfi, SyncScopeFfi},
};
use std::ffi::{CString, c_char};
use std::sync::Arc;
use zeroize::Zeroize;

#[repr(C)]
pub struct SlMediaEvent {
    pub kind: i32,
    pub video_codec: i32,
    pub has_audio: i32,
    pub has_video: i32,
    pub width: i32,
    pub height: i32,
    pub bit_depth: i32,
    pub sample_rate: i32,
    pub channels: i32,
    pub keyframe: i32,
    pub config_id: i64,
    pub timeline: i64,
    pub dts_us: i64,
    pub pts_us: i64,
    pub data: *mut u8,
    pub data_len: usize,
    pub detail: *mut c_char,
}

#[repr(C)]
pub struct SlMediaStats {
    pub received_bytes: u64,
    pub container_kind: i32,
    pub cancelled: i32,
}

pub type SlClipboardWriteFn = unsafe extern "C" fn(*const c_char, *mut std::ffi::c_void) -> i32;

struct RpcErr {
    code: &'static str,
    message: String,
}

impl RpcErr {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn live(err: LiveError) -> Self {
        let code = match err {
            LiveError::Cancelled => "Cancelled",
            LiveError::InvalidInput => "InvalidInput",
            LiveError::NotFound => "NotFound",
            LiveError::Offline => "Offline",
            LiveError::Forbidden => "Forbidden",
            LiveError::VerificationRequired => "VerificationRequired",
            LiveError::Expired => "Expired",
            LiveError::Unsupported => "Unsupported",
            LiveError::RateLimited => "RateLimited",
            LiveError::Timeout => "Timeout",
            LiveError::Network => "Network",
            LiveError::Malformed => "Malformed",
            LiveError::Storage => "Storage",
        };
        Self {
            code,
            message: code.into(),
        }
    }

    fn bad_arg(field: &str) -> Self {
        Self::new(
            "InvalidInput",
            format!("missing or invalid parameter: {field}"),
        )
    }
}

type RpcResult<T = Value> = Result<T, RpcErr>;

fn into_c_string(s: String) -> *mut c_char {
    CString::new(s)
        .unwrap_or_else(|_| {
            CString::new("{\"ok\":false,\"error\":\"Malformed\",\"message\":\"nul\"}").unwrap()
        })
        .into_raw()
}

fn ok_json(data: Value) -> String {
    json!({ "ok": true, "data": data }).to_string()
}

fn err_json(err: RpcErr) -> String {
    json!({ "ok": false, "error": err.code, "message": err.message }).to_string()
}

fn alloc_bytes(bytes: Vec<u8>) -> (*mut u8, usize) {
    if bytes.is_empty() {
        return (std::ptr::null_mut(), 0);
    }
    let mut boxed = bytes.into_boxed_slice();
    let len = boxed.len();
    let ptr = boxed.as_mut_ptr();
    std::mem::forget(boxed);
    (ptr, len)
}

fn req_u64(p: &Value, k: &str) -> RpcResult<u64> {
    p.get(k)
        .and_then(Value::as_u64)
        .ok_or_else(|| RpcErr::bad_arg(k))
}

fn req_i64(p: &Value, k: &str) -> RpcResult<i64> {
    p.get(k)
        .and_then(Value::as_i64)
        .ok_or_else(|| RpcErr::bad_arg(k))
}

fn req_i32(p: &Value, k: &str) -> RpcResult<i32> {
    req_i64(p, k).and_then(|v| i32::try_from(v).map_err(|_| RpcErr::bad_arg(k)))
}

fn req_f32(p: &Value, k: &str) -> RpcResult<f32> {
    p.get(k)
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .ok_or_else(|| RpcErr::bad_arg(k))
}

fn req_bool(p: &Value, k: &str) -> RpcResult<bool> {
    p.get(k)
        .and_then(Value::as_bool)
        .ok_or_else(|| RpcErr::bad_arg(k))
}

fn req_str(p: &Value, k: &str) -> RpcResult<String> {
    p.get(k)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| RpcErr::bad_arg(k))
}

fn opt_str(p: &Value, k: &str) -> Option<String> {
    p.get(k).and_then(Value::as_str).map(ToOwned::to_owned)
}

fn req_str_vec(p: &Value, k: &str) -> RpcResult<Vec<String>> {
    let arr = p
        .get(k)
        .and_then(Value::as_array)
        .ok_or_else(|| RpcErr::bad_arg(k))?;
    Ok(arr
        .iter()
        .filter_map(Value::as_str)
        .map(ToOwned::to_owned)
        .collect())
}

fn req_f32_vec(p: &Value, k: &str) -> RpcResult<Vec<f32>> {
    let arr = p
        .get(k)
        .and_then(Value::as_array)
        .ok_or_else(|| RpcErr::bad_arg(k))?;
    Ok(arr
        .iter()
        .map(|v| v.as_f64().unwrap_or(0.0) as f32)
        .collect())
}

fn req_req(p: &Value) -> RpcResult<Arc<SiteRequest>> {
    handles::site_request(req_u64(p, "req")?).ok_or_else(|| RpcErr::bad_arg("req"))
}

fn req_lib(p: &Value) -> RpcResult<Arc<LiveLibrary>> {
    handles::library(req_u64(p, "library")?).ok_or_else(|| RpcErr::bad_arg("library"))
}

fn parse_collection(name: &str) -> RpcResult<Collection> {
    match name {
        "favorites" => Ok(Collection::Favorites),
        "history" => Ok(Collection::History),
        "keywords" => Ok(Collection::Keywords),
        "tags" => Ok(Collection::Tags),
        _ => Err(RpcErr::bad_arg("collection")),
    }
}

fn collection_name(c: Collection) -> &'static str {
    match c {
        Collection::Favorites => "favorites",
        Collection::History => "history",
        Collection::Keywords => "keywords",
        Collection::Tags => "tags",
    }
}

fn parse_room(v: &Value) -> RpcResult<RoomInfo> {
    Ok(RoomInfo {
        site: req_str(v, "site")?,
        id: req_str(v, "id")?,
        title: v
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        anchor: v
            .get("anchor")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        cover: v
            .get("cover")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        avatar: v
            .get("avatar")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        online: v.get("online").and_then(Value::as_i64).unwrap_or(0),
        live: v.get("live").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn room_json(r: &RoomInfo) -> Value {
    json!({
        "site": r.site,
        "id": r.id,
        "title": r.title,
        "anchor": r.anchor,
        "cover": r.cover,
        "avatar": r.avatar,
        "online": r.online,
        "live": r.live,
    })
}

fn page_json(rooms: &[RoomInfo], has_more: bool) -> Value {
    json!({
        "rooms": rooms.iter().map(room_json).collect::<Vec<_>>(),
        "hasMore": has_more,
    })
}

fn category_json(c: &CategoryInfo) -> Value {
    json!({
        "id": c.id,
        "parentId": c.parent_id,
        "name": c.name,
        "parentName": c.parent_name,
        "icon": c.icon,
    })
}

fn parse_category(v: &Value) -> RpcResult<CategoryInfo> {
    Ok(CategoryInfo {
        id: req_str(v, "id")?,
        parent_id: v
            .get("parentId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        name: v
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        parent_name: v
            .get("parentName")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        icon: v
            .get("icon")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    })
}

fn entry_json(e: RoomEntry) -> Value {
    let ticket_handle = e
        .ticket
        .map(|t| handles::insert(HandleValue::Ticket(t)))
        .unwrap_or(0);
    json!({
        "room": room_json(&e.room),
        "qualities": e.qualities.iter().map(|q| json!({ "id": q.id, "label": q.label })).collect::<Vec<_>>(),
        "sources": e.sources.iter().map(|s| json!({ "label": s.label, "hls": s.hls })).collect::<Vec<_>>(),
        "ticket": ticket_handle,
    })
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn chat_item_json(item: &ChatItem) -> Value {
    json!({
        "text": item.text,
        "color": item.color,
        "placement": item.placement,
    })
}

fn chat_detail_json(row: ChatDetail) -> Value {
    match row {
        ChatDetail::Message { index, user } => json!({
            "kind": "message", "index": index, "user": user,
        }),
        ChatDetail::Pinned {
            message_id,
            user,
            text,
            price_label,
            display_from,
            end_time,
            color,
            bottom_color,
            placeholder,
        } => json!({
            "kind": "superChat", "messageId": message_id, "user": user,
            "text": text, "priceLabel": price_label, "displayFrom": display_from,
            "endTime": end_time, "color": color, "bottomColor": bottom_color,
            "placeholder": placeholder,
        }),
        ChatDetail::SuperChat {
            message_id,
            user,
            text,
            price,
            start_time,
            end_time,
            color,
            bottom_color,
        } => json!({
            "kind": "superChat",
            "messageId": message_id,
            "user": user,
            "text": text,
            "price": price,
            "startTime": start_time,
            "endTime": end_time,
            "color": color,
            "bottomColor": bottom_color,
        }),
    }
}

#[cfg(test)]
mod chat_detail_tests {
    use super::*;

    #[test]
    fn pinned_json_keeps_raw_optional_fields_and_bilibili_shape() {
        let voice = chat_detail_json(ChatDetail::Pinned {
            message_id: Some("007".into()),
            user: "访客".into(),
            text: "语音待转写".into(),
            price_label: None,
            display_from: 1_800_000_000,
            end_time: None,
            color: -1,
            bottom_color: -2,
            placeholder: true,
        });
        assert_eq!(voice["messageId"], "007");
        assert_eq!(voice["priceLabel"], Value::Null);
        assert_eq!(voice["displayFrom"], 1_800_000_000);
        assert_eq!(voice["endTime"], Value::Null);
        assert_eq!(voice["placeholder"], true);

        let headline = chat_detail_json(ChatDetail::Pinned {
            message_id: None,
            user: "观众".into(),
            text: "虎牙头条".into(),
            price_label: Some("1.5虎牙币".into()),
            display_from: 1_800_000_001,
            end_time: Some(1_800_000_120),
            color: -3,
            bottom_color: -4,
            placeholder: false,
        });
        assert_eq!(headline["priceLabel"], "1.5虎牙币");
        assert_eq!(headline["endTime"], 1_800_000_120);

        let bilibili = chat_detail_json(ChatDetail::SuperChat {
            message_id: Some("bili-1".into()),
            user: "充电用户".into(),
            text: "B 站留言".into(),
            price: 30,
            start_time: 1_800_000_000,
            end_time: 1_800_000_300,
            color: -5,
            bottom_color: -6,
        });
        assert_eq!(bilibili["price"], 30);
        assert_eq!(bilibili["startTime"], 1_800_000_000);
    }
}

fn parse_chat_items(v: &Value) -> RpcResult<Vec<ChatItem>> {
    let arr = v.as_array().ok_or_else(|| RpcErr::bad_arg("items"))?;
    let mut out = Vec::with_capacity(arr.len());
    for row in arr {
        out.push(ChatItem {
            text: req_str(row, "text")?,
            color: row.get("color").and_then(Value::as_i64).unwrap_or(-1) as i32,
            placement: row
                .get("placement")
                .and_then(Value::as_str)
                .unwrap_or("scroll")
                .to_owned(),
        });
    }
    Ok(out)
}

fn summary_json(s: ImportSummary) -> Value {
    let plan = handles::insert(HandleValue::ImportPlan(s.plan));
    json!({
        "collection": collection_name(s.collection),
        "sourceIp": s.source_ip,
        "requestedOverlay": s.requested_overlay,
        "overlayRemovals": s.overlay_removals,
        "tagCount": s.tag_count,
        "added": s.added,
        "conflicts": s.conflicts,
        "skipped": s.skipped,
        "duplicates": s.duplicates,
        "unchanged": s.unchanged,
        "invalid": s.invalid,
        "unsupported": s.unsupported,
        "localTimes": s.local_times,
        "normalized": s.normalized,
        "reviewRows": s.review_rows,
        "mergeUpdates": s.merge_updates,
        "canMerge": s.can_merge,
        "hasMergeChanges": s.has_merge_changes,
        "hasOverlayChanges": s.has_overlay_changes,
        "plan": plan,
    })
}

fn snapshot_json(s: &AccountSnapshot) -> Value {
    let state = match s.state {
        AccountStateKind::LoggedOut => "loggedOut",
        AccountStateKind::Verifying => "verifying",
        AccountStateKind::Authenticated => "authenticated",
        AccountStateKind::PendingRetry => "pendingRetry",
        AccountStateKind::Expired => "expired",
        AccountStateKind::StorageUnavailable => "storageUnavailable",
    };
    json!({
        "site": s.site,
        "displayName": s.display_name,
        "userId": s.user_id,
        "visitorOnly": s.visitor_only,
        "state": state,
        "verifiedAt": s.verified_at,
    })
}

fn report_json(r: &simple_live_ffi::webdav::SyncReportFfi) -> Value {
    json!({
        "localAdded": r.local_added,
        "localUpdated": r.local_updated,
        "localRemoved": r.local_removed,
        "remoteAdded": r.remote_added,
        "remoteUpdated": r.remote_updated,
        "remoteRemoved": r.remote_removed,
        "localChanged": r.local_changed,
        "remoteChanged": r.remote_changed,
        "summary": r.summary,
    })
}

fn parse_scope(v: &Value) -> SyncScopeFfi {
    SyncScopeFfi {
        favorites: v.get("favorites").and_then(Value::as_bool).unwrap_or(true),
        history: v.get("history").and_then(Value::as_bool).unwrap_or(true),
        keywords: v.get("keywords").and_then(Value::as_bool).unwrap_or(true),
    }
}

fn update_status_json(s: AppUpdateStatus) -> Value {
    match s {
        AppUpdateStatus::UpToDate => json!({ "status": "upToDate" }),
        AppUpdateStatus::Available {
            version,
            version_code,
            notes,
            page,
        } => json!({
            "status": "available",
            "version": version,
            "versionCode": version_code,
            "notes": notes,
            "page": page,
        }),
        AppUpdateStatus::Manual { page } => json!({ "status": "manual", "page": page }),
        AppUpdateStatus::Unavailable => json!({ "status": "unavailable" }),
    }
}

fn peer_json(p: Arc<simple_live_ffi::library::LanPeer>) -> Value {
    let info = p.info();
    let supports_v2 = p.supports_v2();
    let label = p.label();
    let handle = handles::insert(HandleValue::LanPeer(p));
    json!({
        "handle": handle,
        "label": label,
        "supportsV2": supports_v2,
        "info": {
            "id": info.id,
            "name": info.name,
            "platform": info.platform,
            "address": info.address,
            "version": info.version,
        },
    })
}

#[derive(Serialize)]
struct QrOut {
    side: i32,
    modules: Vec<u8>,
}

fn dispatch(method: &str, p: &Value) -> RpcResult {
    match method {
        // ---- 基础信息 ----
        "core_api_version" => Ok(json!(core_api_version())),
        "lower_playback_quality" => {
            let site = req_str(p, "site")?;
            let current = req_str(p, "current")?;
            let qualities = req_str_vec(p, "qualities")?;
            Ok(json!(lower_playback_quality(site, current, qualities)))
        }
        "encode_qr" => {
            let text = req_str(p, "text")?;
            let qr = simple_live_ffi::library::encode_qr(text).map_err(RpcErr::live)?;
            Ok(serde_json::to_value(QrOut {
                side: qr.side,
                modules: qr.modules,
            })
            .unwrap_or(Value::Null))
        }
        "check_harmonyos_update" => {
            let version_code = req_u64(p, "versionCode")?;
            let abis = req_str_vec(p, "abis")?;
            Ok(update_status_json(check_harmonyos_update(
                version_code,
                abis,
            )))
        }

        // ---- SiteRequest 生命周期 ----
        "req_new" => Ok(json!(handles::insert(HandleValue::SiteRequest(
            SiteRequest::new()
        )))),
        "req_cancel" => {
            if let Some(req) = handles::site_request(req_u64(p, "req")?) {
                req.cancel();
            }
            Ok(Value::Null)
        }

        // ---- 目录 / 分类 / 搜索 / 分享 / 进房 ----
        "site_recommend" => {
            let req = req_req(p)?;
            let page = req
                .recommend(&req_str(p, "site")?, req_i32(p, "page")?)
                .map_err(RpcErr::live)?;
            let covers = req.take_card_covers().map_err(RpcErr::live)?;
            let mut cover_map = serde_json::Map::new();
            for (room_id, cover) in covers {
                let key = cover.cache_key();
                let handle = handles::insert(HandleValue::CardCover(cover));
                cover_map.insert(room_id, json!({ "handle": handle, "cacheKey": key }));
            }
            Ok(json!({
                "rooms": page.rooms.iter().map(room_json).collect::<Vec<_>>(),
                "hasMore": page.has_more,
                "covers": cover_map,
            }))
        }
        "site_categories" => {
            let req = req_req(p)?;
            let cats = req.categories(&req_str(p, "site")?).map_err(RpcErr::live)?;
            Ok(json!(cats.iter().map(category_json).collect::<Vec<_>>()))
        }
        "site_category_rooms" => {
            let req = req_req(p)?;
            let cat = parse_category(
                p.get("category")
                    .ok_or_else(|| RpcErr::bad_arg("category"))?,
            )?;
            let page = req
                .category_rooms(&req_str(p, "site")?, cat, req_i32(p, "page")?)
                .map_err(RpcErr::live)?;
            let covers = req.take_card_covers().map_err(RpcErr::live)?;
            let mut cover_map = serde_json::Map::new();
            for (room_id, cover) in covers {
                let key = cover.cache_key();
                let handle = handles::insert(HandleValue::CardCover(cover));
                cover_map.insert(room_id, json!({ "handle": handle, "cacheKey": key }));
            }
            Ok(json!({
                "rooms": page.rooms.iter().map(room_json).collect::<Vec<_>>(),
                "hasMore": page.has_more,
                "covers": cover_map,
            }))
        }
        "site_search" => {
            let req = req_req(p)?;
            let page = req
                .search(
                    &req_str(p, "site")?,
                    &req_str(p, "keyword")?,
                    req_i32(p, "page")?,
                )
                .map_err(RpcErr::live)?;
            let covers = req.take_card_covers().map_err(RpcErr::live)?;
            let mut cover_map = serde_json::Map::new();
            for (room_id, cover) in covers {
                let key = cover.cache_key();
                let handle = handles::insert(HandleValue::CardCover(cover));
                cover_map.insert(room_id, json!({ "handle": handle, "cacheKey": key }));
            }
            Ok(json!({
                "rooms": page.rooms.iter().map(room_json).collect::<Vec<_>>(),
                "hasMore": page.has_more,
                "covers": cover_map,
            }))
        }
        "site_search_anchors" => {
            let req = req_req(p)?;
            let page = req
                .search_anchors(
                    &req_str(p, "site")?,
                    &req_str(p, "keyword")?,
                    req_i32(p, "page")?,
                )
                .map_err(RpcErr::live)?;
            Ok(page_json(&page.rooms, page.has_more))
        }
        "site_resolve_share" => {
            let req = req_req(p)?;
            let found = req
                .resolve_share(&req_str(p, "text")?)
                .map_err(RpcErr::live)?;
            Ok(found.as_ref().map(room_json).unwrap_or(Value::Null))
        }
        "site_room_detail" => {
            let req = req_req(p)?;
            let room = req
                .room_detail(&req_str(p, "site")?, &req_str(p, "id")?)
                .map_err(RpcErr::live)?;
            Ok(room_json(&room))
        }
        "site_live_status" => {
            let req = req_req(p)?;
            let live = req
                .live_status(&req_str(p, "site")?, &req_str(p, "id")?)
                .map_err(RpcErr::live)?;
            Ok(json!(live))
        }
        "site_follow_status" => {
            let req = req_req(p)?;
            let id = req_str(p, "id")?;
            let st = req
                .follow_status(&req_str(p, "site")?, &id)
                .map_err(RpcErr::live)?;
            let cover_ref = req
                .take_card_cover(id)
                .ok()
                .flatten()
                .map(|cover| {
                    let key = cover.cache_key();
                    let handle = handles::insert(HandleValue::CardCover(cover));
                    json!({ "handle": handle, "cacheKey": key })
                })
                .unwrap_or(Value::Null);
            Ok(json!({
                "live": st.live,
                "startedAt": st.started_at,
                "title": st.title,
                "cover": st.cover,
                "online": st.online,
                "coverRef": cover_ref,
            }))
        }
        "site_open_room" => {
            let req = req_req(p)?;
            let entry = req
                .open_room(&req_str(p, "site")?, &req_str(p, "id")?)
                .map_err(RpcErr::live)?;
            Ok(entry_json(entry))
        }
        "site_select_quality" => {
            let req = req_req(p)?;
            let ticket =
                handles::ticket(req_u64(p, "ticket")?).ok_or_else(|| RpcErr::bad_arg("ticket"))?;
            let entry = req
                .select_quality(&ticket, &req_str(p, "qualityId")?)
                .map_err(RpcErr::live)?;
            Ok(entry_json(entry))
        }

        // ---- Ticket ----
        "ticket_live_started_at" => {
            let t =
                handles::ticket(req_u64(p, "ticket")?).ok_or_else(|| RpcErr::bad_arg("ticket"))?;
            Ok(json!(t.live_started_at()))
        }
        "ticket_introduction" => {
            let t =
                handles::ticket(req_u64(p, "ticket")?).ok_or_else(|| RpcErr::bad_arg("ticket"))?;
            Ok(json!(t.introduction()))
        }
        "ticket_video_codecs" => {
            let t =
                handles::ticket(req_u64(p, "ticket")?).ok_or_else(|| RpcErr::bad_arg("ticket"))?;
            let codecs: Vec<&str> = t
                .video_codecs()
                .into_iter()
                .map(|c| match c {
                    SourceVideoCodec::Avc => "avc",
                    SourceVideoCodec::Hevc => "hevc",
                    SourceVideoCodec::Unknown => "unknown",
                })
                .collect();
            Ok(json!(codecs))
        }
        "ticket_chat" => {
            let t =
                handles::ticket(req_u64(p, "ticket")?).ok_or_else(|| RpcErr::bad_arg("ticket"))?;
            let chat = t.chat().map_err(RpcErr::live)?;
            let douyu_handle = chat
                .android_douyu()
                .map(|d| handles::insert(HandleValue::Douyu(d)))
                .unwrap_or(0);
            let chat_handle = handles::insert(HandleValue::Chat(chat));
            Ok(json!({ "chat": chat_handle, "douyu": douyu_handle }))
        }

        // ---- Chat & 斗鱼 Host ----
        "chat_configure_list" => {
            let c = handles::chat(req_u64(p, "chat")?).ok_or_else(|| RpcErr::bad_arg("chat"))?;
            c.configure_list(ChatListConfig {
                revision: req_i64(p, "revision")?,
                messages: req_bool(p, "messages")?,
                super_chats: req_bool(p, "superChats")?,
                blocked: req_str_vec(p, "blocked")?,
                patterns: req_str_vec(p, "patterns")?,
            });
            Ok(Value::Null)
        }
        "chat_next_update" => {
            let c = handles::chat(req_u64(p, "chat")?).ok_or_else(|| RpcErr::bad_arg("chat"))?;
            let rich = c.next_rich_update().map_err(RpcErr::live)?;
            let update = rich.update;
            let rows: Vec<Value> = update.rows.into_iter().map(chat_detail_json).collect();
            let decorations: Vec<Value> = rich
                .decorations
                .into_iter()
                .map(|d| {
                    json!({
                        "index": d.index,
                        "blockable": d.blockable,
                        "spans": d.spans.into_iter().map(|s| json!({
                            "startUtf16": s.start_utf16,
                            "endUtf16": s.end_utf16,
                            "image": s.image,
                        })).collect::<Vec<_>>(),
                    })
                })
                .collect();
            let images: Vec<Value> = rich
                .images
                .into_iter()
                .filter(|img| {
                    img.width > 0
                        && img.height > 0
                        && img.width <= 64
                        && img.height <= 64
                        && img.rgba.len() <= 16_384
                })
                .take(16)
                .map(|img| {
                    json!({
                        "id": img.id,
                        "width": img.width,
                        "height": img.height,
                        "rgbaBase64": base64_encode(&img.rgba),
                    })
                })
                .collect();
            Ok(json!({
                "items": update.batch.items.iter().map(chat_item_json).collect::<Vec<_>>(),
                "dropped": update.batch.dropped,
                "reconnecting": update.reconnecting,
                "revision": update.revision,
                "rows": rows,
                "decorations": decorations,
                "images": images,
            }))
        }
        "chat_cancel" => {
            if let Some(c) = handles::chat(req_u64(p, "chat")?) {
                c.cancel();
            }
            Ok(Value::Null)
        }
        "douyu_info" => {
            let d = handles::douyu(req_u64(p, "douyu")?).ok_or_else(|| RpcErr::bad_arg("douyu"))?;
            Ok(json!({ "endpoint": d.endpoint(), "maxFrame": d.max_frame() }))
        }
        "douyu_next_action" => {
            let d = handles::douyu(req_u64(p, "douyu")?).ok_or_else(|| RpcErr::bad_arg("douyu"))?;
            Ok(match d.next_action() {
                None => Value::Null,
                Some(DouyuAction::Open { id }) => json!({ "kind": "open", "id": id }),
                Some(DouyuAction::Close { id }) => json!({ "kind": "close", "id": id }),
                Some(DouyuAction::Send { id, bytes }) => {
                    // 二进制发送帧通过数组传给 ArkTS WebSocket（斗鱼帧通常 < 256 字节）
                    json!({ "kind": "send", "id": id, "bytes": bytes })
                }
            })
        }
        "douyu_opened" => {
            if let Some(d) = handles::douyu(req_u64(p, "douyu")?) {
                d.opened(req_i64(p, "id")?);
            }
            Ok(Value::Null)
        }
        "douyu_closed" => {
            if let Some(d) = handles::douyu(req_u64(p, "douyu")?) {
                d.closed(req_i64(p, "id")?, req_i32(p, "code")?);
            }
            Ok(Value::Null)
        }
        "douyu_failed" => {
            if let Some(d) = handles::douyu(req_u64(p, "douyu")?) {
                d.failed(
                    req_i64(p, "id")?,
                    req_i32(p, "status")?,
                    req_bool(p, "protocolError")?,
                );
            }
            Ok(Value::Null)
        }

        // ---- 弹幕排版 ----
        "overlay_valid_patterns" => Ok(json!(valid_overlay_patterns(req_str_vec(p, "patterns")?))),
        "overlay_create" => {
            let cfg = OverlayConfig {
                width_dp: req_f32(p, "widthDp")?,
                height_dp: req_f32(p, "heightDp")?,
                font_dp: req_i32(p, "fontDp")?,
                area_percent: req_i32(p, "areaPercent")?,
                blocked: req_str_vec(p, "blocked")?,
                patterns: req_str_vec(p, "patterns")?,
            };
            let layout =
                create_overlay_layout(cfg).ok_or_else(|| RpcErr::bad_arg("overlayConfig"))?;
            Ok(json!(handles::insert(HandleValue::Overlay(layout))))
        }
        "overlay_prepare" => {
            let layout = handles::overlay(req_u64(p, "overlay")?)
                .ok_or_else(|| RpcErr::bad_arg("overlay"))?;
            let items = parse_chat_items(p.get("items").ok_or_else(|| RpcErr::bad_arg("items"))?)?;
            let indices = layout
                .prepare(req_i64(p, "batchId")?, req_i64(p, "nowMs")?, items)
                .ok_or_else(|| RpcErr::new("InvalidInput", "overlay prepare rejected"))?;
            Ok(json!(indices))
        }
        "overlay_place" => {
            let layout = handles::overlay(req_u64(p, "overlay")?)
                .ok_or_else(|| RpcErr::bad_arg("overlay"))?;
            let widths = req_f32_vec(p, "widthsDp")?;
            let frame = layout
                .place(req_i64(p, "batchId")?, req_i64(p, "nowMs")?, widths)
                .ok_or_else(|| RpcErr::new("InvalidInput", "overlay place rejected"))?;
            Ok(json!({
                "added": frame.added.iter().map(|m| json!({
                    "index": m.index,
                    "fromX": m.from_x,
                    "toX": m.to_x,
                    "centerY": m.center_y,
                    "durationMs": m.duration_ms,
                })).collect::<Vec<_>>(),
                "received": frame.received,
                "blocked": frame.blocked,
                "invalid": frame.invalid,
                "expired": frame.expired,
                "limited": frame.limited,
                "displayed": frame.displayed,
            }))
        }

        // ---- SQLite 存储 / 关注 / 分组 / 历史 / 屏蔽词 ----
        "lib_open" => {
            let lib = LiveLibrary::new(req_str(p, "path")?).map_err(RpcErr::live)?;
            Ok(json!(handles::insert(HandleValue::Library(lib))))
        }
        "lib_rooms" => {
            let lib = req_lib(p)?;
            let page = lib
                .rooms(req_bool(p, "history")?, req_i32(p, "page")?)
                .map_err(RpcErr::live)?;
            Ok(page_json(&page.rooms, page.has_more))
        }
        "lib_watch_history" => {
            let lib = req_lib(p)?;
            let page = lib
                .watch_history(req_i32(p, "page")?)
                .map_err(RpcErr::live)?;
            Ok(json!({
                "records": page.records.iter().map(|w| json!({
                    "room": room_json(&w.room),
                    "watchedAt": w.watched_at,
                })).collect::<Vec<_>>(),
                "hasMore": page.has_more,
            }))
        }
        "lib_clear_history" => {
            req_lib(p)?.clear_history().map_err(RpcErr::live)?;
            Ok(Value::Null)
        }
        "lib_save_favorite_tags" => {
            let expected = req_str(p, "expected")?.into_bytes();
            let data = req_str(p, "data")?.into_bytes();
            req_lib(p)?
                .save_favorite_tags(expected, data)
                .map_err(RpcErr::live)?;
            Ok(Value::Null)
        }
        "lib_follow" => {
            let room = parse_room(p.get("room").ok_or_else(|| RpcErr::bad_arg("room"))?)?;
            req_lib(p)?
                .follow(room, req_bool(p, "enabled")?)
                .map_err(RpcErr::live)?;
            Ok(Value::Null)
        }
        "lib_followed" => {
            let res = req_lib(p)?
                .followed(req_str(p, "site")?, req_str(p, "id")?)
                .map_err(RpcErr::live)?;
            Ok(json!(res))
        }
        "lib_watched" => {
            let room = parse_room(p.get("room").ok_or_else(|| RpcErr::bad_arg("room"))?)?;
            req_lib(p)?.watched(room).map_err(RpcErr::live)?;
            Ok(Value::Null)
        }
        "lib_forget" => {
            req_lib(p)?
                .forget(req_str(p, "site")?, req_str(p, "id")?)
                .map_err(RpcErr::live)?;
            Ok(Value::Null)
        }
        "lib_keywords" => Ok(json!(req_lib(p)?.keywords().map_err(RpcErr::live)?)),
        "lib_save_keywords" => {
            let data = req_str(p, "data")?.into_bytes();
            req_lib(p)?.save_keywords(data).map_err(RpcErr::live)?;
            Ok(Value::Null)
        }
        "lib_export_list" => {
            let c = parse_collection(&req_str(p, "collection")?)?;
            let bytes = req_lib(p)?.export_list(c).map_err(RpcErr::live)?;
            let text = String::from_utf8(bytes).map_err(|_| RpcErr::new("Malformed", "utf8"))?;
            Ok(json!(text))
        }
        "lib_preview" => {
            let c = parse_collection(&req_str(p, "collection")?)?;
            let data = req_str(p, "data")?.into_bytes();
            Ok(summary_json(
                req_lib(p)?.preview(c, data).map_err(RpcErr::live)?,
            ))
        }
        "lib_merge" => {
            let plan =
                handles::import_plan(req_u64(p, "plan")?).ok_or_else(|| RpcErr::bad_arg("plan"))?;
            Ok(json!(req_lib(p)?.merge(plan).map_err(RpcErr::live)?))
        }
        "lib_prepare_replacement" => {
            let plan =
                handles::import_plan(req_u64(p, "plan")?).ok_or_else(|| RpcErr::bad_arg("plan"))?;
            let rep = plan.prepare_replacement().map_err(RpcErr::live)?;
            Ok(json!(handles::insert(HandleValue::ReplacementPlan(rep))))
        }
        "lib_replace" => {
            let plan = handles::replacement_plan(req_u64(p, "plan")?)
                .ok_or_else(|| RpcErr::bad_arg("plan"))?;
            Ok(json!(req_lib(p)?.replace(plan).map_err(RpcErr::live)?))
        }
        "lib_undo" => Ok(json!(req_lib(p)?.undo().map_err(RpcErr::live)?)),
        "lib_local_change_seq" => Ok(json!(req_lib(p)?.local_change_seq().map_err(RpcErr::live)?)),
        "lib_last_undo_summary" => Ok(json!(
            req_lib(p)?.last_undo_summary().map_err(RpcErr::live)?
        )),
        "lib_list_backup" => {
            let backup = req_lib(p)?.list_backup().map_err(RpcErr::live)?;
            Ok(json!(handles::insert(HandleValue::ListBackup(backup))))
        }

        // ---- ZIP 导入 ----
        "zip_new" => Ok(json!(handles::insert(HandleValue::Zip(ZipImport::new())))),
        "zip_finish" => {
            let zip = handles::zip(req_u64(p, "zip")?).ok_or_else(|| RpcErr::bad_arg("zip"))?;
            let lists: Vec<&str> = zip
                .finish()
                .map_err(RpcErr::live)?
                .into_iter()
                .map(collection_name)
                .collect();
            Ok(json!(lists))
        }
        "zip_apply_all" => {
            let zip = handles::zip(req_u64(p, "zip")?).ok_or_else(|| RpcErr::bad_arg("zip"))?;
            let lib = req_lib(p)?;
            let report = zip
                .apply_all(lib.as_ref(), req_bool(p, "overlay")?)
                .map_err(RpcErr::live)?;
            Ok(report_json(&report))
        }
        "zip_preview" => {
            let zip = handles::zip(req_u64(p, "zip")?).ok_or_else(|| RpcErr::bad_arg("zip"))?;
            let c = parse_collection(&req_str(p, "collection")?)?;
            let lib = req_lib(p)?;
            let summary = zip.preview(lib.as_ref(), c).map_err(RpcErr::live)?;
            Ok(summary_json(summary))
        }

        // ---- 统一四平台账号 ----
        "account_snapshot" => {
            let s = account_snapshot(req_str(p, "site")?).map_err(RpcErr::live)?;
            Ok(snapshot_json(&s))
        }
        "all_account_snapshots" => Ok(json!(
            all_account_snapshots()
                .iter()
                .map(snapshot_json)
                .collect::<Vec<_>>()
        )),
        "account_web_config" => {
            let cfg = account_web_config(req_str(p, "site")?).map_err(RpcErr::live)?;
            Ok(json!({
                "site": cfg.site,
                "userAgent": cfg.user_agent,
                "loginUrl": cfg.login_url,
                "qrLoginUrl": cfg.qr_login_url,
                "allowedHosts": cfg.allowed_hosts,
                "cookieUrls": cfg.cookie_urls,
                "requiredCookies": cfg.required_cookies,
                "nativeQr": cfg.native_qr,
            }))
        }
        "account_validate_cookies" => Ok(json!(account_validate_cookies(
            req_str(p, "site")?,
            req_str(p, "rawCookie")?
        ))),
        "account_sign_out" => {
            account_sign_out(req_str(p, "site")?, vault::box_account_vault())
                .map_err(RpcErr::live)?;
            Ok(Value::Null)
        }
        "account_restore" => {
            let req = req_req(p)?;
            let s = req
                .account_restore(
                    req_str(p, "site")?,
                    vault::box_account_vault(),
                    opt_str(p, "cachedName"),
                )
                .map_err(RpcErr::live)?;
            Ok(snapshot_json(&s))
        }
        "account_verify" => {
            let req = req_req(p)?;
            let s = req
                .account_verify(
                    req_str(p, "site")?,
                    vault::box_account_vault(),
                    opt_str(p, "cachedName"),
                )
                .map_err(RpcErr::live)?;
            Ok(snapshot_json(&s))
        }
        "account_login_cookie" => {
            let req = req_req(p)?;
            let mut cookie = req_str(p, "cookie")?.into_bytes();
            let result = req.account_login_cookie(
                req_str(p, "site")?,
                cookie.clone(),
                vault::box_account_vault(),
            );
            cookie.zeroize();
            Ok(snapshot_json(&result.map_err(RpcErr::live)?))
        }
        "account_qr_begin" => {
            let req = req_req(p)?;
            let qr = req
                .account_qr_begin(req_str(p, "site")?)
                .map_err(RpcErr::live)?;
            let session_handle = handles::insert(HandleValue::QrSession(qr.session));
            Ok(json!({
                "session": session_handle,
                "side": qr.side,
                "modules": qr.modules,
            }))
        }
        "account_qr_poll" => {
            let req = req_req(p)?;
            let qr = handles::qr_session(req_u64(p, "session")?)
                .ok_or_else(|| RpcErr::bad_arg("session"))?;
            let status = req
                .account_qr_poll(&qr, vault::box_account_vault())
                .map_err(RpcErr::live)?;
            let name = match status {
                QrPollStatus::Waiting => "waiting",
                QrPollStatus::Scanned => "scanned",
                QrPollStatus::Confirmed => "confirmed",
                QrPollStatus::Expired => "expired",
            };
            Ok(json!(name))
        }

        // ---- 局域网同步 V2 / V3 ----
        "lan_start_v2" => {
            let lib = req_lib(p)?;
            let rx = start_lan_receiver_v2(
                lib,
                req_str(p, "name")?,
                req_str(p, "platform")?,
                req_str(p, "version")?,
                p.get("askBeforeWrite")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            )
            .map_err(RpcErr::live)?;
            Ok(json!(handles::insert(HandleValue::LanReceiver(rx))))
        }
        "lan_stop" => {
            if let Some(rx) = handles::lan_receiver(req_u64(p, "receiver")?) {
                rx.stop();
            }
            Ok(Value::Null)
        }
        "lan_status" => {
            let rx = handles::lan_receiver(req_u64(p, "receiver")?)
                .ok_or_else(|| RpcErr::bad_arg("receiver"))?;
            let st = rx.status().map_err(RpcErr::live)?;
            Ok(json!({
                "receiving": st.receiving,
                "discovering": st.discovering,
                "devices": st.devices,
                "pending": st.pending,
                "addresses": st.addresses,
            }))
        }
        "lan_devices" => {
            let rx = handles::lan_receiver(req_u64(p, "receiver")?)
                .ok_or_else(|| RpcErr::bad_arg("receiver"))?;
            let devices: Vec<Value> = rx
                .devices()
                .map_err(RpcErr::live)?
                .into_iter()
                .map(peer_json)
                .collect();
            Ok(json!(devices))
        }
        "lan_refresh" => {
            let rx = handles::lan_receiver(req_u64(p, "receiver")?)
                .ok_or_else(|| RpcErr::bad_arg("receiver"))?;
            rx.refresh().map_err(RpcErr::live)?;
            Ok(Value::Null)
        }
        "lan_set_ask_before_write" => {
            let rx = handles::lan_receiver(req_u64(p, "receiver")?)
                .ok_or_else(|| RpcErr::bad_arg("receiver"))?;
            rx.set_ask_before_write(req_bool(p, "ask")?)
                .map_err(RpcErr::live)?;
            Ok(Value::Null)
        }
        "lan_poll_synced_events" => {
            let rx = handles::lan_receiver(req_u64(p, "receiver")?)
                .ok_or_else(|| RpcErr::bad_arg("receiver"))?;
            let events: Vec<Value> = rx
                .poll_synced_events()
                .map_err(RpcErr::live)?
                .into_iter()
                .map(|ev| {
                    json!({
                        "sourceIp": ev.source_ip,
                        "deviceName": ev.device_name,
                        "report": report_json(&ev.report),
                    })
                })
                .collect();
            Ok(json!(events))
        }
        "lan_peek_approval" => {
            let rx = handles::lan_receiver(req_u64(p, "receiver")?)
                .ok_or_else(|| RpcErr::bad_arg("receiver"))?;
            Ok(match rx.peek_approval().map_err(RpcErr::live)? {
                None => Value::Null,
                Some(info) => json!({
                    "sourceIp": info.source_ip,
                    "deviceName": info.device_name,
                    "mode": match info.mode {
                        LanSyncModeFfi::Bidirectional => "bidirectional",
                        LanSyncModeFfi::PushMerge => "pushMerge",
                        LanSyncModeFfi::PushOverlay => "pushOverlay",
                    },
                    "scope": {
                        "favorites": info.scope.favorites,
                        "history": info.scope.history,
                        "keywords": info.scope.keywords,
                    },
                }),
            })
        }
        "lan_respond_approval" => {
            let rx = handles::lan_receiver(req_u64(p, "receiver")?)
                .ok_or_else(|| RpcErr::bad_arg("receiver"))?;
            Ok(json!(
                rx.respond_approval(req_bool(p, "allow")?)
                    .map_err(RpcErr::live)?
            ))
        }
        "lan_peek_account_pull" => {
            let rx = handles::lan_receiver(req_u64(p, "receiver")?)
                .ok_or_else(|| RpcErr::bad_arg("receiver"))?;
            Ok(match rx.peek_account_pull().map_err(RpcErr::live)? {
                None => Value::Null,
                Some(info) => json!({
                    "sourceIp": info.source_ip,
                    "deviceName": info.device_name,
                    "site": info.site,
                }),
            })
        }
        "lan_respond_account_pull" => {
            let rx = handles::lan_receiver(req_u64(p, "receiver")?)
                .ok_or_else(|| RpcErr::bad_arg("receiver"))?;
            Ok(json!(
                rx.respond_account_pull(req_bool(p, "allow")?)
                    .map_err(RpcErr::live)?
            ))
        }
        "lan_peek_pending" => {
            let rx = handles::lan_receiver(req_u64(p, "receiver")?)
                .ok_or_else(|| RpcErr::bad_arg("receiver"))?;
            Ok(match rx.peek_pending().map_err(RpcErr::live)? {
                None => Value::Null,
                Some(info) => json!({
                    "sourceIp": info.source_ip,
                    "kindLabel": info.kind_label,
                    "overlay": info.overlay,
                    "count": info.count,
                }),
            })
        }
        "lan_ignore_next" => {
            let rx = handles::lan_receiver(req_u64(p, "receiver")?)
                .ok_or_else(|| RpcErr::bad_arg("receiver"))?;
            Ok(json!(rx.ignore_next().map_err(RpcErr::live)?))
        }
        "lan_receive_next_v3" => {
            let rx = handles::lan_receiver(req_u64(p, "receiver")?)
                .ok_or_else(|| RpcErr::bad_arg("receiver"))?;
            let lib = req_lib(p)?;
            Ok(match rx.receive_next_v3(lib).map_err(RpcErr::live)? {
                None => Value::Null,
                Some(LanIncomingV3::List { summary }) => json!({
                    "kind": "list",
                    "summary": summary_json(summary),
                }),
                Some(LanIncomingV3::Account { account }) => {
                    let site = account.site();
                    let source_ip = account.source_ip();
                    let handle = handles::insert(HandleValue::LanAccount(account));
                    json!({
                        "kind": "account",
                        "site": site,
                        "sourceIp": source_ip,
                        "account": handle,
                    })
                }
                Some(LanIncomingV3::WebDavConfig { config }) => {
                    let source_ip = config.source_ip();
                    let url = config.url();
                    let username = config.username();
                    let is_plain_http = config.is_plain_http();
                    let handle = handles::insert(HandleValue::LanWebDavConfig(config));
                    json!({
                        "kind": "webDavConfig",
                        "sourceIp": source_ip,
                        "url": url,
                        "username": username,
                        "isPlainHttp": is_plain_http,
                        "config": handle,
                    })
                }
            })
        }
        "lan_accept_webdav_config" => {
            let cfg = handles::lan_webdav_config(req_u64(p, "config")?)
                .ok_or_else(|| RpcErr::bad_arg("config"))?;
            let mut password = cfg.take_password().map_err(RpcErr::live)?;
            let saved = vault::store_webdav_password(&password);
            password.zeroize();
            if !saved {
                return Err(RpcErr::new(
                    "Storage",
                    "failed to save webdav password in HUKS",
                ));
            }
            Ok(json!({
                "url": cfg.url(),
                "username": cfg.username(),
                "isPlainHttp": cfg.is_plain_http(),
            }))
        }
        "lan_peer" => {
            let req = req_req(p)?;
            let peer = req.peer(req_str(p, "address")?).map_err(RpcErr::live)?;
            Ok(peer_json(peer))
        }
        "lan_verify_peer" => {
            let req = req_req(p)?;
            let peer =
                handles::lan_peer(req_u64(p, "peer")?).ok_or_else(|| RpcErr::bad_arg("peer"))?;
            let verified = req.verify_peer(&peer).map_err(RpcErr::live)?;
            Ok(peer_json(verified))
        }
        "lan_sync_v2" => {
            let req = req_req(p)?;
            let peer =
                handles::lan_peer(req_u64(p, "peer")?).ok_or_else(|| RpcErr::bad_arg("peer"))?;
            let lib = req_lib(p)?;
            let mode = match req_str(p, "mode")?.as_str() {
                "bidirectional" => LanSyncModeFfi::Bidirectional,
                "pushMerge" => LanSyncModeFfi::PushMerge,
                "pushOverlay" => LanSyncModeFfi::PushOverlay,
                _ => return Err(RpcErr::bad_arg("mode")),
            };
            let scope = p.get("scope").map(parse_scope).unwrap_or(SyncScopeFfi {
                favorites: true,
                history: true,
                keywords: true,
            });
            let report = req
                .lan_sync_v2(
                    &peer,
                    &lib,
                    scope,
                    mode,
                    req_str(p, "localName")?,
                    req_str(p, "localPlatform")?,
                    req_str(p, "localVersion")?,
                )
                .map_err(RpcErr::live)?;
            Ok(report_json(&report))
        }
        "lan_send_list" => {
            let req = req_req(p)?;
            let peer =
                handles::lan_peer(req_u64(p, "peer")?).ok_or_else(|| RpcErr::bad_arg("peer"))?;
            let lib = req_lib(p)?;
            let c = parse_collection(&req_str(p, "collection")?)?;
            let overlay = p.get("overlay").and_then(Value::as_bool).unwrap_or(false);
            req.send_list_with_overlay(&peer, &lib, c, overlay)
                .map_err(RpcErr::live)?;
            Ok(Value::Null)
        }
        "lan_send_follow_and_tags" => {
            let req = req_req(p)?;
            let peer =
                handles::lan_peer(req_u64(p, "peer")?).ok_or_else(|| RpcErr::bad_arg("peer"))?;
            let lib = req_lib(p)?;
            let overlay = p.get("overlay").and_then(Value::as_bool).unwrap_or(false);
            req.send_follow_and_tags(&peer, &lib, overlay)
                .map_err(RpcErr::live)?;
            Ok(Value::Null)
        }
        "lan_send_site_account" => {
            let req = req_req(p)?;
            let peer =
                handles::lan_peer(req_u64(p, "peer")?).ok_or_else(|| RpcErr::bad_arg("peer"))?;
            req.send_site_account(&peer, req_str(p, "site")?)
                .map_err(RpcErr::live)?;
            Ok(Value::Null)
        }
        "lan_pull_site_account" => {
            let req = req_req(p)?;
            let peer =
                handles::lan_peer(req_u64(p, "peer")?).ok_or_else(|| RpcErr::bad_arg("peer"))?;
            let account = req
                .pull_site_account(&peer, req_str(p, "site")?, req_str(p, "localName")?)
                .map_err(RpcErr::live)?;
            let site = account.site();
            let source_ip = account.source_ip();
            let handle = handles::insert(HandleValue::LanAccount(account));
            Ok(json!({
                "site": site,
                "sourceIp": source_ip,
                "account": handle,
            }))
        }
        "lan_send_webdav_config" => {
            let req = req_req(p)?;
            let peer =
                handles::lan_peer(req_u64(p, "peer")?).ok_or_else(|| RpcErr::bad_arg("peer"))?;
            let mut password = vault::load_webdav_password().unwrap_or_default();
            let res = req.send_webdav_config(
                &peer,
                req_str(p, "url")?,
                req_str(p, "username")?,
                password.clone(),
            );
            password.zeroize();
            res.map_err(RpcErr::live)?;
            Ok(Value::Null)
        }
        "lan_verify_account" => {
            let req = req_req(p)?;
            let acc = handles::lan_account(req_u64(p, "account")?)
                .ok_or_else(|| RpcErr::bad_arg("account"))?;
            let pending = req.verify_lan_account(&acc).map_err(RpcErr::live)?;
            let site = pending.site();
            let source_ip = pending.source_ip();
            let display_name = pending.display_name();
            let handle = handles::insert(HandleValue::PendingLanAccount(pending));
            Ok(json!({
                "pending": handle,
                "site": site,
                "sourceIp": source_ip,
                "displayName": display_name,
            }))
        }
        "lan_accept_account" => {
            let pending = handles::pending_lan_account(req_u64(p, "pending")?)
                .ok_or_else(|| RpcErr::bad_arg("pending"))?;
            let snapshot = pending
                .accept_and_save(vault::box_account_vault())
                .map_err(RpcErr::live)?;
            Ok(snapshot_json(&snapshot))
        }

        // ---- WebDAV ----
        "dav_validate_address" => {
            let req = req_req(p)?;
            let info = req
                .dav_validate_address(req_str(p, "input")?)
                .map_err(RpcErr::live)?;
            Ok(json!({
                "normalizedUrl": info.normalized_url,
                "isPlainHttp": info.is_plain_http,
                "isArchive": info.is_archive,
            }))
        }
        "dav_test_connection" => {
            let req = req_req(p)?;
            let mut password = match opt_str(p, "password") {
                Some(pw) if !pw.is_empty() => pw.into_bytes(),
                _ => vault::load_webdav_password().unwrap_or_default(),
            };
            let res = req.dav_test_connection(
                req_str(p, "address")?,
                req_str(p, "user")?,
                password.clone(),
            );
            password.zeroize();
            let info = res.map_err(RpcErr::live)?;
            Ok(json!({
                "normalizedUrl": info.normalized_url,
                "isPlainHttp": info.is_plain_http,
                "isArchive": info.is_archive,
            }))
        }
        "dav_sync" => {
            let req = req_req(p)?;
            let lib = req_lib(p)?;
            let mode = match req_str(p, "mode")?.as_str() {
                "bidirectional" => DavSyncModeFfi::Bidirectional,
                "pushOverwrite" => DavSyncModeFfi::PushOverwrite,
                "pullOverwrite" => DavSyncModeFfi::PullOverwrite,
                _ => return Err(RpcErr::bad_arg("mode")),
            };
            let single = match opt_str(p, "collection") {
                Some(c) if !c.is_empty() => Some(parse_collection(&c)?),
                _ => None,
            };
            let allow_replace = p
                .get("allowReplaceLegacyExtras")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mut password = vault::load_webdav_password().unwrap_or_default();
            let res = req.dav_sync(
                &lib,
                req_str(p, "address")?,
                req_str(p, "user")?,
                password.clone(),
                mode,
                allow_replace,
                single,
            );
            password.zeroize();
            Ok(match res.map_err(RpcErr::live)? {
                DavSyncResultFfi::Synced { report } => json!({
                    "kind": "synced",
                    "report": report_json(&report),
                }),
                DavSyncResultFfi::NeedsLegacyExtraConfirm { note } => json!({
                    "kind": "needsLegacyExtraConfirm",
                    "note": note,
                }),
            })
        }
        "dav_download_zip" => {
            let req = req_req(p)?;
            let mut password = vault::load_webdav_password().unwrap_or_default();
            let res = req.dav_download_zip(
                req_str(p, "address")?,
                req_str(p, "user")?,
                password.clone(),
            );
            password.zeroize();
            let backup = res.map_err(RpcErr::live)?;
            Ok(json!(handles::insert(HandleValue::ListBackup(backup))))
        }
        "dav_preview" => {
            let req = req_req(p)?;
            let lib = req_lib(p)?;
            let collection = match opt_str(p, "collection") {
                Some(c) if !c.is_empty() => Some(parse_collection(&c)?),
                _ => None,
            };
            let mut password = vault::load_webdav_password().unwrap_or_default();
            let res = req.dav_preview(
                &lib,
                req_str(p, "address")?,
                req_str(p, "user")?,
                password.clone(),
                collection,
            );
            password.zeroize();
            let review = res.map_err(RpcErr::live)?;
            let plan = handles::insert(HandleValue::DavPlan(review.plan));
            let choices: Vec<&str> = review.choices.into_iter().map(collection_name).collect();
            Ok(json!({
                "note": review.note,
                "confirmation": review.confirmation,
                "choices": choices,
                "canSave": review.can_save,
                "plan": plan,
            }))
        }
        "dav_restore" => {
            let plan =
                handles::dav_plan(req_u64(p, "plan")?).ok_or_else(|| RpcErr::bad_arg("plan"))?;
            let lib = req_lib(p)?;
            let c = parse_collection(&req_str(p, "collection")?)?;
            Ok(summary_json(plan.restore(&lib, c).map_err(RpcErr::live)?))
        }
        "dav_upload" => {
            let req = req_req(p)?;
            let plan =
                handles::dav_plan(req_u64(p, "plan")?).ok_or_else(|| RpcErr::bad_arg("plan"))?;
            req.dav_upload(&plan).map_err(RpcErr::live)?;
            Ok(Value::Null)
        }
        "dav_vault_set_password" => {
            let mut password = req_str(p, "password")?.into_bytes();
            let ok = vault::store_webdav_password(&password);
            password.zeroize();
            if !ok {
                return Err(RpcErr::new("Storage", "failed to store webdav password"));
            }
            Ok(Value::Null)
        }
        "dav_vault_has_password" => Ok(json!(vault::has_webdav_password())),
        "dav_vault_clear_password" => {
            if !vault::remove_webdav_password() {
                return Err(RpcErr::new("Storage", "failed to clear webdav password"));
            }
            Ok(Value::Null)
        }

        _ => Err(RpcErr::new(
            "Unsupported",
            format!("unknown method: {method}"),
        )),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sl_ohos_register_vault_callbacks(
    load_fn: Option<vault::LoadFn>,
    store_fn: Option<vault::StoreFn>,
    remove_fn: Option<vault::RemoveFn>,
    free_fn: Option<vault::FreeFn>,
) {
    // SAFETY: forwarded from C ABI registration contract.
    unsafe { vault::register_callbacks(load_fn, store_fn, remove_fn, free_fn) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sl_ohos_invoke_json(
    method: *const c_char,
    params_json: *const c_char,
) -> *mut c_char {
    let result = std::panic::catch_unwind(|| {
        let Some(method) = (unsafe { vault::cstr_to_str(method) }) else {
            return err_json(RpcErr::bad_arg("method"));
        };
        let params: Value = match unsafe { vault::cstr_to_str(params_json) } {
            Some(text) if !text.trim().is_empty() => match serde_json::from_str(text) {
                Ok(v) => v,
                Err(e) => return err_json(RpcErr::new("InvalidInput", e.to_string())),
            },
            _ => json!({}),
        };
        match dispatch(method, &params) {
            Ok(data) => ok_json(data),
            Err(err) => err_json(err),
        }
    });
    let text = result.unwrap_or_else(|_| err_json(RpcErr::new("Malformed", "internal panic")));
    into_c_string(text)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sl_ohos_string_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        // SAFETY: allocated by CString::into_raw in this crate.
        unsafe { drop(CString::from_raw(ptr)) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sl_ohos_bytes_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() && len > 0 {
        // SAFETY: allocated by alloc_bytes (Box<[u8]>).
        unsafe { drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len))) };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn sl_ohos_release_handle(handle: u64) {
    handles::release(handle);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sl_ohos_read_card_cover(
    req_handle: u64,
    cover_handle: u64,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
    out_err: *mut *mut c_char,
) -> i32 {
    if out_ptr.is_null() || out_len.is_null() {
        return -1;
    }
    let Some(req) = handles::site_request(req_handle) else {
        if !out_err.is_null() {
            unsafe { *out_err = into_c_string(err_json(RpcErr::bad_arg("req"))) };
        }
        return -1;
    };
    let Some(cover) = handles::card_cover(cover_handle) else {
        if !out_err.is_null() {
            unsafe { *out_err = into_c_string(err_json(RpcErr::bad_arg("cover"))) };
        }
        return -1;
    };
    match req.read_card_cover(&cover) {
        Ok(bytes) => {
            let (ptr, len) = alloc_bytes(bytes);
            unsafe {
                *out_ptr = ptr;
                *out_len = len;
            }
            0
        }
        Err(e) => {
            if !out_err.is_null() {
                unsafe { *out_err = into_c_string(err_json(RpcErr::live(e))) };
            }
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sl_ohos_zip_append(
    zip_handle: u64,
    data: *const u8,
    len: usize,
    out_err: *mut *mut c_char,
) -> i32 {
    let Some(zip) = handles::zip(zip_handle) else {
        if !out_err.is_null() {
            unsafe { *out_err = into_c_string(err_json(RpcErr::bad_arg("zip"))) };
        }
        return -1;
    };
    let slice = if data.is_null() || len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(data, len) }
    };
    match zip.append(slice.to_vec()) {
        Ok(()) => 0,
        Err(e) => {
            if !out_err.is_null() {
                unsafe { *out_err = into_c_string(err_json(RpcErr::live(e))) };
            }
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sl_ohos_backup_read_chunk(
    backup_handle: u64,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
    out_err: *mut *mut c_char,
) -> i32 {
    if out_ptr.is_null() || out_len.is_null() {
        return -1;
    }
    let Some(backup) = handles::list_backup(backup_handle) else {
        if !out_err.is_null() {
            unsafe { *out_err = into_c_string(err_json(RpcErr::bad_arg("backup"))) };
        }
        return -1;
    };
    match backup.read_chunk() {
        Ok(bytes) => {
            let (ptr, len) = alloc_bytes(bytes);
            unsafe {
                *out_ptr = ptr;
                *out_len = len;
            }
            0
        }
        Err(e) => {
            if !out_err.is_null() {
                unsafe { *out_err = into_c_string(err_json(RpcErr::live(e))) };
            }
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sl_ohos_douyu_binary(
    douyu_handle: u64,
    conn_id: i64,
    data: *const u8,
    len: usize,
) {
    if let Some(d) = handles::douyu(douyu_handle) {
        let slice = if data.is_null() || len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(data, len) }
        };
        d.binary(conn_id, slice.to_vec());
    }
}

struct ClipboardBridge {
    write_fn: SlClipboardWriteFn,
    ctx: *mut std::ffi::c_void,
}

// SAFETY: only invoked synchronously inside sl_ohos_ticket_copy_link.
unsafe impl Send for ClipboardBridge {}
unsafe impl Sync for ClipboardBridge {}

impl simple_live_ffi::playback::LinkClipboard for ClipboardBridge {
    fn write_link(&self, value: String) -> bool {
        let Ok(mut c) = CString::new(value) else {
            return false;
        };
        let ok = unsafe { (self.write_fn)(c.as_ptr(), self.ctx) > 0 };
        let mut bytes = std::mem::take(&mut c).into_bytes_with_nul();
        bytes.zeroize();
        ok
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sl_ohos_ticket_copy_link(
    ticket_handle: u64,
    index: i32,
    write_fn: Option<SlClipboardWriteFn>,
    ctx: *mut std::ffi::c_void,
) -> i32 {
    let (Some(ticket), Some(write_fn)) = (handles::ticket(ticket_handle), write_fn) else {
        return -1;
    };
    let bridge = ClipboardBridge { write_fn, ctx };
    match ticket.copy_link(index, Box::new(bridge)) {
        Ok(true) => 1,
        Ok(false) => 0,
        Err(_) => -1,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sl_ohos_media_open(
    ticket_handle: u64,
    source_index: i32,
    out_media_handle: *mut u64,
    out_err_json: *mut *mut c_char,
) -> i32 {
    if out_media_handle.is_null() {
        return -1;
    }
    let Some(ticket) = handles::ticket(ticket_handle) else {
        if !out_err_json.is_null() {
            unsafe { *out_err_json = into_c_string(err_json(RpcErr::bad_arg("ticket"))) };
        }
        return -1;
    };
    let reader = match ticket.reader(source_index) {
        Ok(r) => r,
        Err(e) => {
            if !out_err_json.is_null() {
                unsafe { *out_err_json = into_c_string(err_json(RpcErr::live(e))) };
            }
            return -1;
        }
    };
    unsafe { open_reader(reader, out_media_handle, out_err_json) }
}

#[unsafe(no_mangle)]
pub extern "C" fn sl_ohos_media_prepare(ticket_handle: u64, source_index: i32) -> u64 {
    handles::ticket(ticket_handle)
        .and_then(|ticket| ticket.reader(source_index).ok())
        .map(|reader| handles::insert(HandleValue::Stream(reader)))
        .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sl_ohos_media_connect(
    reader_handle: u64,
    out_media_handle: *mut u64,
    out_err_json: *mut *mut c_char,
) -> i32 {
    if out_media_handle.is_null() {
        return -1;
    }
    let Some(reader) = handles::stream(reader_handle) else {
        return -1;
    };
    unsafe { open_reader(reader, out_media_handle, out_err_json) }
}

unsafe fn open_reader(
    reader: Arc<simple_live_ffi::StreamReader>,
    out_media_handle: *mut u64,
    out_err_json: *mut *mut c_char,
) -> i32 {
    match MediaSession::open_stream(reader) {
        Ok(session) => {
            let handle = handles::insert(HandleValue::Media(session));
            unsafe { *out_media_handle = handle };
            0
        }
        Err((reason, detail)) => {
            if !out_err_json.is_null() {
                unsafe {
                    *out_err_json = into_c_string(
                        json!({ "ok": false, "error": reason, "message": detail }).to_string(),
                    );
                }
            }
            -1
        }
    }
}

fn zero_event(out: &mut SlMediaEvent) {
    *out = SlMediaEvent {
        kind: EVENT_NONE,
        video_codec: 0,
        has_audio: 0,
        has_video: 0,
        width: 0,
        height: 0,
        bit_depth: 0,
        sample_rate: 0,
        channels: 0,
        keyframe: 0,
        config_id: 0,
        timeline: 0,
        dts_us: 0,
        pts_us: 0,
        data: std::ptr::null_mut(),
        data_len: 0,
        detail: std::ptr::null_mut(),
    };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sl_ohos_media_poll(
    media_handle: u64,
    out_event: *mut SlMediaEvent,
) -> i32 {
    if out_event.is_null() {
        return -1;
    }
    let out = unsafe { &mut *out_event };
    zero_event(out);
    let Some(session) = handles::media(media_handle) else {
        out.kind = EVENT_ERROR;
        out.detail = into_c_string("cancelled:invalid_media_handle".into());
        return 0;
    };
    match session.poll() {
        MediaEvent::Header {
            has_audio,
            has_video,
            container,
        } => {
            out.kind = EVENT_HEADER;
            out.has_audio = i32::from(has_audio);
            out.has_video = i32::from(has_video);
            out.detail = into_c_string(container.to_owned());
        }
        MediaEvent::VideoConfig {
            codec,
            config_id,
            width,
            height,
            bit_depth,
            csd,
        } => {
            out.kind = EVENT_VIDEO_CONFIG;
            out.video_codec = codec;
            out.config_id = config_id;
            out.width = width;
            out.height = height;
            out.bit_depth = bit_depth;
            let (ptr, len) = alloc_bytes(csd);
            out.data = ptr;
            out.data_len = len;
        }
        MediaEvent::AudioConfig {
            config_id,
            sample_rate,
            channels,
            asc,
        } => {
            out.kind = EVENT_AUDIO_CONFIG;
            out.config_id = config_id;
            out.sample_rate = sample_rate;
            out.channels = channels;
            let (ptr, len) = alloc_bytes(asc);
            out.data = ptr;
            out.data_len = len;
        }
        MediaEvent::Sample {
            video,
            config_id,
            timeline,
            dts_us,
            pts_us,
            keyframe,
            data,
        } => {
            out.kind = if video {
                EVENT_VIDEO_SAMPLE
            } else {
                EVENT_AUDIO_SAMPLE
            };
            out.config_id = config_id;
            out.timeline = timeline;
            out.dts_us = dts_us;
            out.pts_us = pts_us;
            out.keyframe = i32::from(keyframe);
            let (ptr, len) = alloc_bytes(data);
            out.data = ptr;
            out.data_len = len;
        }
        MediaEvent::VideoEnd => out.kind = EVENT_VIDEO_END,
        MediaEvent::Eof => out.kind = EVENT_EOF,
        MediaEvent::Error { reason, detail } => {
            out.kind = EVENT_ERROR;
            out.detail = into_c_string(if detail.is_empty() {
                reason.to_owned()
            } else {
                format!("{reason}:{detail}")
            });
        }
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sl_ohos_media_event_free(event: *mut SlMediaEvent) {
    if event.is_null() {
        return;
    }
    let ev = unsafe { &mut *event };
    unsafe {
        sl_ohos_bytes_free(ev.data, ev.data_len);
        sl_ohos_string_free(ev.detail);
    }
    zero_event(ev);
}

#[unsafe(no_mangle)]
pub extern "C" fn sl_ohos_media_cancel(media_handle: u64) {
    if let Some(session) = handles::media(media_handle) {
        session.cancel();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sl_ohos_media_stats(
    media_handle: u64,
    out_stats: *mut SlMediaStats,
) -> i32 {
    if out_stats.is_null() {
        return -1;
    }
    let Some(session) = handles::media(media_handle) else {
        return -1;
    };
    let (bytes, container, cancelled) = session.stats();
    unsafe {
        *out_stats = SlMediaStats {
            received_bytes: bytes,
            container_kind: container,
            cancelled: i32::from(cancelled),
        };
    }
    0
}

#[cfg(test)]
mod base64_tests {
    use super::base64_encode;

    #[test]
    fn encodes_empty_padded_and_rgba_bytes() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(&[255, 0, 128, 255]), "/wCA/w==");
    }
}
