use super::{REFERER, array, number};
use crate::fields::text;
use crate::{Quality, SiteError, SiteResult, Source, VideoCodec, http};
use player_net::LiveStream;
use reqwest::Url;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

fn flag(value: &Value) -> bool {
    value
        .as_bool()
        .unwrap_or_else(|| number(value).is_some_and(|n| n != 0))
}

struct Candidate<'a> {
    line: &'a Value,
    codec: &'a Value,
    qn: u64,
    index: usize,
    hls: bool,
    video_codec: VideoCodec,
}

fn select(info: &Value, requested: Option<u64>) -> SiteResult<(Vec<u64>, Vec<Source>)> {
    if flag(&info["is_hidden"])
        || flag(&info["is_locked"])
        || (flag(&info["encrypted"]) && !flag(&info["pwd_verified"]))
    {
        return Err(SiteError::Forbidden);
    }
    if number(&info["live_status"]).ok_or(SiteError::Malformed)? != 1 {
        return Err(SiteError::Offline);
    }
    if info["playurl_info"].is_null() {
        return Err(SiteError::Forbidden);
    }
    let mut protected = false;
    // 同一响应可以同时提供 FLV、TS、fMP4 及两种编码。先收集引用，避免提前丢弃备线。
    let mut candidates = Vec::new();
    let mut invalid = None;
    for stream in array(&info["playurl_info"]["playurl"]["stream"])?
        .iter()
        .take(16)
    {
        let hls = match stream["protocol_name"].as_str() {
            Some("http_stream") => false,
            Some("http_hls") => true,
            _ => continue,
        };
        let Some(formats) = stream["format"].as_array() else {
            continue;
        };
        for format in formats.iter().take(16) {
            if !matches!(
                (hls, format["format_name"].as_str()),
                (false, Some("flv")) | (true, Some("ts" | "fmp4"))
            ) {
                continue;
            }
            let Some(codecs) = format["codec"].as_array() else {
                continue;
            };
            for codec in codecs.iter().take(16) {
                let Some(name) = codec["codec_name"].as_str() else {
                    continue;
                };
                let Some(video_codec) = VideoCodec::declared(name) else {
                    continue;
                };
                if flag(&codec["drm"]) {
                    protected = true;
                    continue;
                }
                // 占位项或全过期线路不能遮住同一响应里可播放的另一种编码。
                if codec["current_qn"].is_null() && codec["url_info"].is_null() {
                    continue;
                }
                let Ok(qn) = actual(codec) else {
                    invalid.get_or_insert(SiteError::Malformed);
                    continue;
                };
                if requested.is_some_and(|q| q != qn) {
                    protected = true;
                    continue;
                }
                let Some(lines) = codec["url_info"].as_array() else {
                    invalid.get_or_insert(SiteError::Malformed);
                    continue;
                };
                for (i, line) in lines.iter().take(16).enumerate() {
                    if candidates.len() >= 256 {
                        return Err(SiteError::Malformed);
                    }
                    candidates.push(Candidate {
                        line,
                        codec,
                        qn,
                        index: i + 1,
                        hls,
                        video_codec,
                    });
                }
            }
        }
    }
    // 普通 CDN 优先于 mcdn。相同优先级沿用平台下发顺序。
    candidates.sort_by_key(|c| {
        let mcdn = c.line["host"]
            .as_str()
            .is_some_and(|host| host.contains("mcdn"));
        (mcdn, c.hls, c.video_codec)
    });
    let mut sources = Vec::new();
    let mut seen = HashSet::new();
    let mut tiers = BTreeSet::new();
    let mut selected = None;
    let mut next = [1; 2];
    for candidate in candidates {
        let Candidate {
            line,
            codec,
            qn,
            index,
            hls,
            video_codec,
        } = candidate;
        let sequence = &mut next[usize::from(hls)];
        let index = index.max(*sequence);
        let path = codec["base_url"].as_str().unwrap_or_default();
        match source(line, path, qn, index, hls, video_codec) {
            Ok((route, url)) => {
                // 只展示实际下发的档位和它明确支持的低档，不能把访客降档前的高档标成可用。
                tiers.insert(qn);
                if let Some(allowed) = codec["accept_qn"].as_array() {
                    tiers.extend(
                        allowed
                            .iter()
                            .take(32)
                            .filter_map(number)
                            .filter(|n| (1..qn).contains(n)),
                    );
                }
                if *selected.get_or_insert(qn) == qn && sources.len() < 16 && seen.insert(url) {
                    *sequence = index + 1;
                    sources.push(route);
                }
            }
            Err(err) if invalid != Some(SiteError::Expired) => invalid = Some(err),
            Err(_) => {}
        }
    }
    if let Some(current) = selected {
        tiers.remove(&current);
        let mut ids = vec![current];
        ids.extend(tiers.into_iter().rev().take(31));
        return Ok((ids, sources));
    }
    if let Some(error) = invalid {
        return Err(error);
    }
    Err(if protected {
        SiteError::Forbidden
    } else {
        SiteError::Unsupported
    })
}

fn actual(codec: &Value) -> SiteResult<u64> {
    number(&codec["current_qn"])
        .filter(|qn| *qn != 0)
        .ok_or(SiteError::Malformed)
}

pub(super) fn qualities(info: &Value) -> SiteResult<Vec<Quality>> {
    initial(info).map(|(qualities, _)| qualities)
}

pub(super) fn initial(info: &Value) -> SiteResult<(Vec<Quality>, Vec<Source>)> {
    let (ids, sources) = select(info, None)?;
    let descriptions = info["playurl_info"]["playurl"]["g_qn_desc"].as_array();
    Ok((
        ids.into_iter()
            .map(|qn| {
                let label = descriptions
                    .and_then(|v| v.iter().find(|entry| number(&entry["qn"]) == Some(qn)))
                    .map(|entry| text(&entry["desc"], 24))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("清晰度 {qn}"));
                Quality {
                    id: qn.to_string(),
                    label,
                }
            })
            .collect(),
        sources,
    ))
}

fn source(
    line: &Value,
    path: &str,
    qn: u64,
    index: usize,
    hls: bool,
    video_codec: VideoCodec,
) -> SiteResult<(Source, Url)> {
    let host = line["host"].as_str().ok_or(SiteError::Malformed)?;
    let extra = match line.get("extra") {
        None | Some(Value::Null) => "",
        Some(value) => value.as_str().ok_or(SiteError::Malformed)?,
    };
    if host.len() + path.len() + extra.len() > 8192 || !path.starts_with('/') {
        return Err(SiteError::Malformed);
    }
    let url = format!("{host}{path}{extra}");
    let parsed = Url::parse(&url).map_err(|_| SiteError::Malformed)?;
    if parsed.scheme() != "https"
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
        || !parsed.path().ends_with(if hls { ".m3u8" } else { ".flv" })
        || !parsed.host_str().is_some_and(|domain| {
            domain.ends_with(".bilivideo.com") || domain.ends_with(".bilivideo.cn")
        })
    {
        return Err(SiteError::Unsupported);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| SiteError::Expired)?
        .as_secs();
    let mut expires = number(&line["stream_ttl"])
        .filter(|&n| n != 0)
        .and_then(|n| now.checked_add(n));
    for (key, value) in parsed.query_pairs() {
        if key == "expires" || key == "deadline" {
            let deadline = value.parse::<u64>().map_err(|_| SiteError::Malformed)?;
            expires = Some(expires.map_or(deadline, |old| old.min(deadline)));
        }
    }
    let protocol = if hls { "hls" } else { "http-flv" };
    let id = if hls {
        format!("hls-{index}")
    } else {
        index.to_string()
    };
    let data = json!({
        "url": url,
        "headers": {"User-Agent": http::USER_AGENT, "Referer": REFERER},
        "protocol": protocol,
        "quality_id": qn.to_string(),
        "line_id": id,
        "expires_at": expires,
    });
    let bytes = serde_json::to_vec(&data).map_err(|_| SiteError::Malformed)?;
    let stream = LiveStream::from_json(&bytes)
        .and_then(|s| {
            if hls {
                Ok(s)
            } else {
                s.with_public_cdn(&["bilivideo.com", "bilivideo.cn"])
            }
        })
        .map_err(|_| SiteError::Malformed)?;
    if stream.expired() {
        return Err(SiteError::Expired);
    }
    Ok((
        Source {
            label: if hls {
                format!("HLS 线路 {index}")
            } else {
                format!("线路 {index}")
            },
            stream,
            video_codec,
        },
        parsed,
    ))
}

pub(super) fn sources(info: &Value, requested: u64) -> SiteResult<Vec<Source>> {
    select(info, Some(requested)).map(|(_, sources)| sources)
}
