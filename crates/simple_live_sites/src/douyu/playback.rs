//! 兼容房间响应自带的线路。当前公开房间通常只有展示信息，实际取流见 web。
mod web;
use super::{SITE, WEB, fetch, live, number, positive, restricted, room_entry, text};
use crate::{Playback, Quality, Room, SiteError, SiteResult, Source, VideoCodec, http};
use player_net::LiveStream;
use reqwest::Url;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::atomic::AtomicBool};
pub(super) use web::web_selection;

type Tracks = Vec<(Quality, Vec<Source>)>;

pub(super) struct Selection {
    pub(super) qualities: Vec<Quality>,
    pub(super) sources: Vec<Source>,
}

impl Selection {
    pub(super) fn start(self, room: Room) -> Playback {
        Playback {
            room,
            qualities: self.qualities,
            sources: self.sources,
        }
    }
}

pub(super) fn select(mut tracks: Tracks, requested: Option<&str>) -> SiteResult<Selection> {
    let (_, lines) = tracks
        .iter_mut()
        .find(|(q, _)| requested.is_none_or(|id| id == q.id))
        .ok_or(SiteError::Unsupported)?;
    let sources = std::mem::take(lines);
    let qualities = tracks.into_iter().map(|(quality, _)| quality).collect();
    Ok(Selection { qualities, sources })
}

// UWP 对 rtmp_live 进行 HTML 解码。只还原查询串的分隔符，且单次解码，
// 不把签名值中的 %26 或 &amp;#38; 再解释为新的参数。
fn separators(input: &str) -> String {
    let mut parts = input.split('&');
    let mut out = String::with_capacity(input.len());
    out.push_str(parts.next().unwrap_or_default());
    for part in parts {
        out.push('&');
        out.push_str(
            ["amp;", "#38;", "#x26;", "#X26;"]
                .into_iter()
                .find_map(|entity| part.strip_prefix(entity))
                .unwrap_or(part),
        );
    }
    out
}

fn split_flv(entry: &Value) -> Option<String> {
    let base = entry["rtmp_url"].as_str()?;
    let path = entry["rtmp_live"].as_str()?;
    if base.is_empty()
        || path.is_empty()
        || base.contains(['?', '#'])
        || path.starts_with('/')
        || path.contains("://")
    {
        return None;
    }
    Some(format!(
        "{}/{}",
        base.trim_end_matches('/'),
        separators(path)
    ))
}

fn hls(url: &Url) -> bool {
    url.path()
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("m3u8"))
}

fn locked(row: &Value) -> bool {
    restricted(row)
        || [
            "drm",
            "drm_type",
            "is_drm",
            "encrypted",
            "is_encrypted",
            "need_sign",
            "is_paid",
            "diamondFan",
        ]
        .iter()
        .any(|key| {
            let value = &row[*key];
            !value.is_null()
                && value != false
                && number(value) != Some(0)
                && !value
                    .as_str()
                    .is_some_and(|s| s.is_empty() || s.eq_ignore_ascii_case("false"))
        })
}

fn declared_codec(row: &Value, playlist: bool) -> SiteResult<VideoCodec> {
    let mut declared = None;
    for name in ["video_codec", "codec"] {
        if let Some(value) = row.get(name).filter(|v| !v.is_null()) {
            let codec = value
                .as_str()
                .and_then(VideoCodec::declared)
                .ok_or(SiteError::Unsupported)?;
            if declared.replace(codec).is_some_and(|old| old != codec) {
                return Err(SiteError::Unsupported);
            }
        }
    }
    // 保留旧 FLV 响应中没有编码声明的兼容性。清单必须明确声明可解码的视频。
    if playlist {
        declared.ok_or(SiteError::Unsupported)
    } else {
        Ok(declared.unwrap_or(VideoCodec::Unknown))
    }
}

fn endpoint(raw: &str) -> SiteResult<Url> {
    if raw.len() > 8192
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(SiteError::Malformed);
    }
    let (_, rest) = raw.split_once("://").ok_or(SiteError::Malformed)?;
    if rest
        .split(['/', '?'])
        .next()
        .is_none_or(|host| host.is_empty() || host.contains('@'))
    {
        return Err(SiteError::Unsupported);
    }
    let mut url = Url::parse(raw).map_err(|_| SiteError::Malformed)?;
    if !matches!(url.scheme(), "https" | "http")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
        || (!url.path().ends_with(".flv") && !hls(&url))
        || !url.domain().is_some_and(|host| {
            (host.ends_with(".douyucdn.cn") || host.ends_with(".douyucdn2.cn"))
                && !host.split('.').any(str::is_empty)
        })
    {
        return Err(SiteError::Unsupported);
    }
    // 与虎牙相同，站点给出的 HTTP 线路也只尝试同一主机的 HTTPS，绝不明文重试。
    url.set_scheme("https").map_err(|_| SiteError::Malformed)?;
    Ok(url)
}

fn expiry(url: &Url, issued_at: Option<u64>) -> SiteResult<Option<u64>> {
    let mut expires: Option<u64> = None;
    for (key, value) in url.query_pairs() {
        let deadline = match key.as_ref() {
            "expires" | "expire" | "deadline" | "expire_time" => value.parse::<u64>(),
            "wsTime" | "txTime" => u64::from_str_radix(&value, 16),
            _ => continue,
        }
        .map_err(|_| SiteError::Malformed)?;
        // 刚申请的 H5 线路 expire 是有效秒数。旧详情直链无法确定签发时间，
        // 仍按绝对时间验证，且其它绝对截止时间（包括重复字段）始终取较早者。
        let deadline = match issued_at {
            // 部分普通档位的刚下发线路返回 0，未指定 TTL。换档仍需重新获取。
            Some(_) if key == "expire" && deadline == 0 => continue,
            Some(start) if key == "expire" && (1..=86400).contains(&deadline) => {
                start.checked_add(deadline).ok_or(SiteError::Malformed)?
            }
            _ => deadline,
        };
        expires = Some(expires.map_or(deadline, |old| old.min(deadline)));
    }
    Ok(expires)
}

fn source(
    url: &Url,
    id: &str,
    index: usize,
    issued_at: Option<u64>,
    video_codec: VideoCodec,
) -> SiteResult<Source> {
    let expires = expiry(url, issued_at)?;
    let data = json!({
        "url":url.as_str(),
        "headers":{"User-Agent":http::USER_AGENT,"Referer":WEB},
        "protocol":if hls(url) { "hls" } else { "http-flv" },
        "quality_id":id,
        "line_id":index.to_string(),
        "expires_at":expires,
    });
    let bytes = serde_json::to_vec(&data).map_err(|_| SiteError::Malformed)?;
    let stream = LiveStream::from_json(&bytes).map_err(|_| SiteError::Malformed)?;
    if stream.expired() {
        return Err(SiteError::Expired);
    }
    Ok(Source {
        label: if hls(url) {
            format!("线路 {index} · HLS")
        } else {
            format!("线路 {index}")
        },
        stream,
        video_codec,
    })
}

// 同档多条线路均不可用时，保留比“不支持”更具体的原因。
fn record_failure(reason: &mut Option<SiteError>, error: SiteError) {
    let priority = |e| match e {
        SiteError::Forbidden => 4,
        SiteError::Expired => 3,
        SiteError::Network | SiteError::Timeout => 2,
        SiteError::Malformed => 1,
        _ => 0,
    };
    if reason.is_none_or(|old| priority(error) > priority(old)) {
        *reason = Some(error);
    }
}

pub(super) fn tracks(response: &Value, requested: &str) -> SiteResult<Tracks> {
    let room = room_entry(response, requested)?;
    let args = &response["room_args"];
    if [response, room, &room["room_biz_all"], args]
        .into_iter()
        .any(locked)
    {
        return Err(SiteError::Forbidden);
    }
    if !live(room)? {
        return Err(SiteError::Offline);
    }
    // 不截掉可能声明受限的后续档位，也不解析无界列表。
    let rates: &[Value] = match &room["multirates"] {
        Value::Null => &[],
        Value::Array(rows) if rows.len() <= 32 => rows,
        _ => return Err(SiteError::Malformed),
    };
    if std::iter::once(args).chain(rates).any(|row| {
        row.get("room_id")
            .is_some_and(|id| number(id) != number(&room["room_id"]))
    }) {
        return Err(SiteError::Malformed);
    }
    let mut tracks = Tracks::new();
    let mut seen = HashSet::new();
    // 展示用 type 不是播放接口的 rate。没有完整线路时仍明确要求站点验证。
    // 同一档位可能同时出现在 room、room_args 和 multirates，先收集限制再选线路。
    let mut denied = HashSet::new();
    let mut reason = None;
    for row in rates.iter().filter(|row| locked(row)) {
        reason = Some(SiteError::Forbidden);
        // 没有明确 rate 就不能证明其它位置的候选不是受限档位；不以展示 type 代替。
        denied.insert(number(&row["rate"]).ok_or(SiteError::Forbidden)?);
    }
    // 只有显式下发的档位参与排序，不根据 CDN 列表拼接或追加取流请求。
    // UWP 优先 multirates 的顺序，同档位普通线路在 scdn 前。先排序再分配线路号。
    let mut candidates: Vec<_> = [room, args]
        .into_iter()
        .chain(rates)
        .filter_map(|row| Some((number(&row["rate"])?, row)))
        .filter(|(rate, _)| !denied.contains(rate))
        .collect();
    candidates.sort_by_key(|(rate, row)| {
        let order = rates
            .iter()
            .position(|r| number(&r["rate"]) == Some(*rate))
            .unwrap_or(rates.len());
        let secondary = row["cdn"]
            .as_str()
            .is_some_and(|cdn| cdn.starts_with("scdn"));
        (order, secondary)
    });
    let mut direct = Vec::new();
    for (rate, row) in candidates {
        // 访客资料的 live_url 可能只是标记，也可能与 UWP 使用的拆分地址并存。
        // 每种地址单独校验，只在同一条记录内配对，不借用另一档或另一路的字段。
        let primary = row["live_url"]
            .as_str()
            .filter(|s| !s.is_empty() && *s != "0" && !s.eq_ignore_ascii_case("false"))
            .map(|s| (separators(s), None));
        let split = split_flv(row).map(|s| (s, Some(false)));
        let playlists = ["hls_url", "m3u8_url", "hls", "m3u8"]
            .into_iter()
            .filter_map(|key| row[key].as_str().filter(|s| !s.is_empty()))
            .map(|s| (separators(s), Some(true)));
        for (raw, required_hls) in primary.into_iter().chain(split).chain(playlists) {
            let url = match endpoint(&raw) {
                Ok(url) => url,
                Err(error) => {
                    record_failure(&mut reason, error);
                    continue;
                }
            };
            let playlist = hls(&url);
            // 清单只接受独立提供的完整地址，禁止由 rtmp_url / rtmp_live 拼接。
            if required_hls.is_some_and(|expected| expected != playlist) {
                record_failure(&mut reason, SiteError::Unsupported);
                continue;
            }
            match declared_codec(row, playlist) {
                Ok(codec) => direct.push((playlist, rate, url, codec)),
                Err(error) => record_failure(&mut reason, error),
            }
        }
    }
    // 稳定排序，保留同一协议内的清晰度和 CDN 顺序。失效线路不会占用序号。
    direct.sort_by_key(|(playlist, ..)| *playlist);
    for (_, rate, url, codec) in direct {
        if seen.contains(&url) {
            continue;
        }
        let id = rate.to_string();
        let existing = tracks.iter_mut().find(|(q, _)| q.id == id);
        let index = existing.as_ref().map_or(1, |(_, lines)| lines.len() + 1);
        match source(&url, &id, index, None, codec) {
            Ok(line) => {
                seen.insert(url);
                if let Some((_, lines)) = existing {
                    lines.push(line);
                    continue;
                }
                let label = rates
                    .iter()
                    .find(|r| number(&r["rate"]) == Some(rate))
                    .map(|r| text(&r["name"], 24))
                    .filter(|s| !s.is_empty() && !s.contains(['/', '?', '=', '&']))
                    .unwrap_or_else(|| format!("清晰度 {rate}"));
                tracks.push((Quality { id, label }, vec![line]));
            }
            Err(error) => record_failure(&mut reason, error),
        }
    }
    if tracks.is_empty() {
        Err(reason.unwrap_or(SiteError::VerificationRequired))
    } else {
        Ok(tracks)
    }
}

pub(super) fn load(
    room: &Room,
    requested: Option<&str>,
    session: Option<&crate::account::AccountSession>,
    cancel: &AtomicBool,
) -> SiteResult<Selection> {
    http::check(cancel)?;
    if room.site != SITE || positive(&room.id).is_err() {
        return Err(SiteError::InvalidInput);
    }
    if !room.live {
        return Err(SiteError::Offline);
    }
    let response = fetch(&room.id, cancel)?;
    match tracks(&response, &room.id) {
        Ok(tracks) => select(tracks, requested),
        Err(SiteError::VerificationRequired) => {
            drop(response);
            web_selection(room, requested, requested.is_some(), session, cancel)
        }
        Err(error) => Err(error),
    }
}
