use super::{WEB, array, number, text};
use crate::{Quality, SiteError, SiteResult, Source, VideoCodec, http};
use reqwest::Url;
use serde_json::{Value, json};

pub(super) fn qualities(stream: &Value) -> SiteResult<Vec<Quality>> {
    let entries = array(&stream["vMultiStreamInfo"])?;
    let mut result = Vec::new();
    for entry in entries.iter().take(32) {
        if number(&entry["iCodecType"]) != Some(0) {
            continue;
        }
        // 与 UWP LiveRoomVM.LoadData 一致。不支持 HDR 时须在码率去重前
        // 排除该项，否则同码率普通档会被遮住。
        let label = text(&entry["sDisplayName"], 32);
        if label.is_empty() || label.to_ascii_uppercase().contains("HDR") {
            continue;
        }
        let Some(rate) = number(&entry["iBitRate"]).filter(|n| *n <= i32::MAX as u64) else {
            continue;
        };
        let id = rate.to_string();
        if !result.iter().any(|q: &Quality| q.id == id) {
            result.push(Quality { id, label });
        }
    }
    if result.is_empty() {
        // 仅在站点未返回任何码率列表时回退默认原画，避免把仅含 HDR 的房间误当作普通档。
        let has_lines = stream["data"][0]["gameStreamInfoList"]
            .as_array()
            .is_some_and(|list| !list.is_empty());
        if entries.is_empty() && has_lines {
            return Ok(vec![Quality {
                id: "0".into(),
                label: "原画".into(),
            }]);
        }
        Err(SiteError::Unsupported)
    } else {
        Ok(result)
    }
}

fn source(line: &Value, ratio: &str, index: usize) -> SiteResult<Source> {
    // 只处理通过公开房间检查的 FLV 信息，最终地址不写入历史或日志。
    let value = |key: &str| {
        line[key]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(SiteError::Malformed)
    };
    let mut base = Url::parse(value("sFlvUrl")?).map_err(|_| SiteError::Malformed)?;
    if !matches!(base.scheme(), "http" | "https")
        || !base.host_str().is_some_and(|s| s.ends_with(".huya.com"))
        || base.port().is_some()
        || !base.username().is_empty()
        || base.password().is_some()
        || base.query().is_some()
        || base.fragment().is_some()
        || line["sFlvUrlSuffix"] != "flv"
    {
        return Err(SiteError::Unsupported);
    }
    base.set_scheme("https").map_err(|_| SiteError::Malformed)?;
    let name = value("sStreamName")?;
    if name.len() > 512
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
    {
        return Err(SiteError::Malformed);
    }
    let query = value("sFlvAntiCode")?;
    if query.len() > 6144 || query.chars().any(char::is_control) {
        return Err(SiteError::Malformed);
    }
    // 页面可能仅 HTML 转义了参数分隔符，不要重新编码已签查询。
    let query = query.replace("&amp;", "&");
    if query.contains(['#', '?']) || query.contains("&amp;") {
        return Err(SiteError::Malformed);
    }
    let url = format!("{}/{name}.flv?{query}", base.as_str().trim_end_matches('/'));
    let mut parsed = Url::parse(&url).map_err(|_| SiteError::Malformed)?;
    let mut expiry = None;
    let mut signed = false;
    let mut existing_ratio = false;
    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "wsTime" => {
                expiry = Some(u64::from_str_radix(&v, 16).map_err(|_| SiteError::Malformed)?)
            }
            "wsSecret" => signed = !v.is_empty(),
            "ratio" => existing_ratio = true,
            _ => {}
        }
    }
    if existing_ratio && parsed.query_pairs().any(|(k, _)| k == "seqid") {
        // 已展开且硬编码了 ratio 的地址不强行覆盖签名，保留原样兼容。
    } else if existing_ratio && !parsed.query_pairs().any(|(k, _)| k == "fm") {
        return Err(SiteError::Unsupported);
    }
    if !signed || expiry.is_none() {
        return Err(SiteError::Forbidden);
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| SiteError::Expired)?;
    if expiry.is_some_and(|time| time <= now.as_secs()) {
        return Err(SiteError::Expired);
    }
    super::template::expand(
        &mut parsed,
        name,
        number(&line["lChannelId"]),
        now.as_millis() as u64,
    )?;
    if ratio != "0" {
        parsed.query_pairs_mut().append_pair("ratio", ratio);
    }
    // 模板展开时显式请求 264。完整的旧式线路可能没有编码信息，不能根据档位猜测。
    let video_codec = parsed.query_pairs().find(|(key, _)| key == "codec").map_or(
        VideoCodec::Unknown,
        |(_, value)| match value.as_ref() {
            "264" => VideoCodec::Avc,
            "265" => VideoCodec::Hevc,
            _ => VideoCodec::Unknown,
        },
    );
    let data = json!({
        "url":parsed.as_str(),
        "headers":{"User-Agent":http::USER_AGENT,"Referer":WEB},
        "line_id":index.to_string(),
        "quality_id":ratio,
        "expires_at":expiry,
    });
    let stream = http::media_stream(&data)?;
    let cdn = line["sCdnType"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 8 && s.bytes().all(|b| b.is_ascii_alphanumeric()));
    let label = match cdn {
        Some(cdn) => format!("线路 {index} ({cdn})"),
        None => format!("线路 {index}"),
    };
    Ok(Source {
        label,
        stream,
        video_codec,
    })
}

pub(super) fn sources(stream: &Value, quality: &Quality) -> SiteResult<Vec<Source>> {
    if !qualities(stream)?.iter().any(|q| q.id == quality.id) {
        return Err(SiteError::Unsupported);
    }
    let mut sources = Vec::new();
    let mut reason: Option<SiteError> = None;
    let mut lines: Vec<_> = array(&stream["data"][0]["gameStreamInfoList"])?
        .iter()
        .take(16)
        .collect();
    // 优先使用稳定低抖动的 TX / AL 线路，HS 置后作为备选。
    lines.sort_by_key(|line| match line["sCdnType"].as_str() {
        Some("TX") => 0,
        Some("AL") => 1,
        Some("HS") => 2,
        _ => 3,
    });
    for entry in lines {
        match source(entry, &quality.id, sources.len() + 1) {
            Ok(item) => sources.push(item),
            Err(err) => {
                if err == SiteError::Expired
                    || (reason != Some(SiteError::Expired)
                        && (reason.is_none() || err != SiteError::Malformed))
                {
                    reason = Some(err);
                }
            }
        }
    }
    if sources.is_empty() {
        Err(reason.unwrap_or(SiteError::Unsupported))
    } else {
        Ok(sources)
    }
}
