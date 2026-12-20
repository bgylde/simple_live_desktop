//! 公开播放接口对照 AllLive.Core/DouyuPlayback.cs 和
//! https://github.com/streamlink/streamlink/blob/master/src/streamlink/plugins/douyu.py
//! 只接收平台返回的 JSON 参数，不加载脚本、第三方服务或账号凭据。
use super::{
    Selection, WEB, declared_codec, endpoint, hls, locked, number, source, split_flv, text,
};
use crate::{Quality, Room, SiteError, SiteResult, douyu::data, http};
use reqwest::{Client, Url, header};
use serde_json::Value;
use std::{
    collections::HashSet,
    sync::atomic::AtomicBool,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const PARAMETERS: &str = "https://www.douyu.com/wgapi/livenc/liveweb/websec/getEncryption";
const PLAY: &str = "https://www.douyu.com/lapi/live/getH5PlayV1/";
const MAX_LINES: usize = 4;

fn field<'a>(obj: &'a Value, key: &str, limit: usize) -> SiteResult<&'a str> {
    obj[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= limit)
        .ok_or(SiteError::Malformed)
}

fn timestamp(headers: &header::HeaderMap) -> SiteResult<u64> {
    if let Some(date) = headers
        .get(header::DATE)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| chrono::DateTime::parse_from_rfc2822(s).ok())
        .and_then(|ts| u64::try_from(ts.timestamp()).ok())
    {
        return Ok(date);
    }
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|t| t.as_secs())
        .map_err(|_| SiteError::Malformed)
}

fn form(
    params: &Value,
    id: &str,
    visitor: &str,
    time: u64,
    rate: &str,
    cdn: &str,
) -> SiteResult<[(&'static str, String); 9]> {
    let rounds = number(&params["enc_time"])
        .filter(|&n| n <= 32)
        .ok_or(SiteError::Malformed)?;
    let suffix = match number(&params["is_special"]) {
        Some(0) => format!("{id}{time}"),
        Some(1) => String::new(),
        _ => return Err(SiteError::Malformed),
    };
    let key = field(params, "key", 1024)?;
    let mut value = field(params, "rand_str", 1024)?.to_owned();
    for _ in 0..rounds {
        value.push_str(key);
        value = format!("{:x}", md5::compute(value));
    }
    let auth = md5::compute(format!("{value}{key}{suffix}"));
    Ok([
        ("enc_data", field(params, "enc_data", 8192)?.to_owned()),
        ("auth", format!("{auth:x}")),
        ("did", visitor.to_owned()),
        ("tt", time.to_string()),
        ("rate", rate.to_owned()),
        ("cdn", cdn.to_owned()),
        ("hevc", "0".into()),
        ("fa", "0".into()),
        ("ive", "0".into()),
    ])
}

// 一次进房或换档内复用访客标识和 HTTPS 连接。不同房间及并发请求不共享临时参数。
struct Session<'a> {
    client: Client,
    id: &'a str,
    visitor: String,
    cancel: &'a AtomicBool,
}

impl Session<'_> {
    async fn request(&self, rate: &str, cdn: &str) -> SiteResult<Value> {
        http::check(self.cancel)?;
        let referer = format!("{WEB}{}", self.id);
        let response = self
            .client
            .get(PARAMETERS)
            .query(&[("did", &self.visitor)])
            .header(header::REFERER, &referer)
            .send()
            .await
            .map_err(http::network)?;
        let ts = timestamp(response.headers())?;
        let bytes = http::read_body(response, self.cancel).await?;
        let params: Value = serde_json::from_slice(&bytes).map_err(|_| SiteError::Malformed)?;
        let body = form(
            authorized(&params, self.id)?,
            self.id,
            &self.visitor,
            ts,
            rate,
            cdn,
        )?;
        http::check(self.cancel)?;
        let response = self
            .client
            .post(format!("{PLAY}{}", self.id))
            .header(header::REFERER, referer)
            .form(&body)
            .send()
            .await
            .map_err(http::network)?;
        let bytes = http::read_body(response, self.cancel).await?;
        let mut response: Value =
            serde_json::from_slice(&bytes).map_err(|_| SiteError::Malformed)?;
        authorized(&response, self.id)?;
        Ok(response["data"].take())
    }
}

fn authorized<'a>(response: &'a Value, id: &str) -> SiteResult<&'a Value> {
    let body = data(response)?;
    if locked(response) || locked(body) {
        return Err(SiteError::Forbidden);
    }
    if !body.is_object()
        || body
            .get("room_id")
            .is_some_and(|v| number(v) != id.parse::<u64>().ok())
    {
        return Err(SiteError::Malformed);
    }
    Ok(body)
}

fn rate(row: &Value) -> Option<u64> {
    number(&row["rate"]).filter(|&id| id <= u32::MAX as u64)
}

fn qualities(body: &Value) -> SiteResult<Vec<Quality>> {
    let actual = rate(body).ok_or(SiteError::Malformed)?;
    let rows: &[Value] = match &body["multirates"] {
        Value::Null => &[],
        Value::Array(rows) if rows.len() <= 32 => rows,
        _ => return Err(SiteError::Malformed),
    };
    let mut seen = HashSet::new();
    for row in rows.iter().filter(|row| locked(row)) {
        seen.insert(rate(row).ok_or(SiteError::Forbidden)?);
    }
    if seen.contains(&actual) {
        return Err(SiteError::Forbidden);
    }
    // 请求 rate=0 时访客可能实际获得普通画质。未获配的高档不加入菜单。
    let mut qualities = Vec::new();
    let start = rows
        .iter()
        .position(|row| rate(row) == Some(actual))
        .unwrap_or_else(|| {
            qualities.push(Quality {
                id: actual.to_string(),
                label: "默认".into(),
            });
            0
        });
    for row in &rows[start..] {
        let Some(id) = rate(row) else { continue };
        if (id == 0 && actual != 0) || !seen.insert(id) {
            continue;
        }
        let name = text(&row["name"], 24);
        let label = if name.is_empty() || name.contains(['/', '?', '=', '&']) {
            format!("清晰度 {id}")
        } else {
            name
        };
        qualities.push(Quality {
            id: id.to_string(),
            label,
        });
    }
    Ok(qualities)
}

fn alternatives(body: &Value) -> Vec<&str> {
    let Some(rows) = body["cdnsWithName"]
        .as_array()
        .filter(|rows| rows.len() <= 32)
    else {
        return Vec::new();
    };
    let mut seen = HashSet::from([body["rtmp_cdn"].as_str().unwrap_or_default()]);
    for row in rows.iter().filter(|row| locked(row)) {
        if let Some(cdn) = row["cdn"].as_str() {
            seen.insert(cdn);
        }
    }
    let mut names: Vec<_> = rows
        .iter()
        .filter_map(|row| field(row, "cdn", 64).ok())
        .filter(|name| {
            name.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        })
        .filter(|name| seen.insert(*name))
        .collect();
    names.sort_by_key(|name| name.starts_with("scdn"));
    names.truncate(MAX_LINES - 1);
    names
}

fn address(body: &Value, selected: &str) -> SiteResult<Url> {
    if rate(body).ok_or(SiteError::Malformed)?.to_string() != selected {
        return Err(SiteError::Unsupported);
    }
    if body["rtmp_url"].is_null() && body["rtmp_live"].is_null() {
        return Err(SiteError::VerificationRequired);
    }
    let raw = split_flv(body).ok_or(SiteError::Malformed)?;
    let url = endpoint(&raw)?;
    if hls(&url) {
        return Err(SiteError::Unsupported);
    }
    Ok(url)
}

fn line(
    body: &Value,
    selected: &str,
    url: &Url,
    index: usize,
    started: u64,
) -> SiteResult<crate::Source> {
    let mut line = source(
        url,
        selected,
        index,
        Some(started),
        declared_codec(body, false)?,
    )?;
    // 这两条 H5 线路会通过 302 分配不同的 HTTPS FLV 边缘节点。只允许各自
    // 已验证的域，不合并白名单。player-net 跨域时移除原站请求头。
    line.stream = match body["rtmp_cdn"].as_str() {
        Some("hs-h5") => line.stream.with_public_cdn(&["bytefcdnrd.com"]),
        Some("hw-h5") => line.stream.with_public_cdn(&["livehwc4.com"]),
        _ => return Ok(line),
    }
    .map_err(|_| SiteError::Malformed)?;
    Ok(line)
}

pub(in crate::douyu) fn web_selection(
    room: &Room,
    requested: Option<&str>,
    alternatives_needed: bool,
    cancel: &AtomicBool,
) -> SiteResult<Selection> {
    http::wait(cancel, async {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| SiteError::Network)?;
        let session = Session {
            client: http::client()?,
            id: &room.id,
            cancel,
            visitor: format!("{:032x}", u128::from_be_bytes(random)),
        };
        // LiveStream 在本机判断过期，以本轮申请开始时间计算相对有效期，计入网络耗时。
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| SiteError::Malformed)?
            .as_secs();
        let first = session.request("0", "").await?;
        let menu = qualities(&first)?;
        let default = &menu.first().ok_or(SiteError::Unsupported)?.id;
        let selected = requested.unwrap_or(default);
        let body = if selected == default {
            first
        } else {
            if !menu.iter().any(|q| q.id == selected) {
                return Err(SiteError::Unsupported);
            }
            let result = session.request(selected, "").await?;
            qualities(&result)?;
            result
        };
        let primary = address(&body, selected)?;
        let mut sources = vec![line(&body, selected, &primary, 1, started)?];
        if alternatives_needed {
            let mut seen = HashSet::from([primary]);
            // 备用线路总共最多等待 1.5 秒，单个 CDN 超时不丢弃已取得的主线路。
            let _ = tokio::time::timeout(Duration::from_millis(1500), async {
                for cdn in alternatives(&body) {
                    let result = match session.request(selected, cdn).await {
                        Ok(result) => result,
                        Err(SiteError::Network | SiteError::Timeout | SiteError::Expired) => {
                            continue;
                        }
                        Err(_) => break,
                    };
                    if qualities(&result).is_err() {
                        break;
                    }
                    if let Ok(url) = address(&result, selected)
                        && !seen.contains(&url)
                        && let Ok(line) = line(&result, selected, &url, sources.len() + 1, started)
                    {
                        seen.insert(url);
                        sources.push(line);
                    }
                }
            })
            .await;
        }
        http::check(cancel)?;
        Ok(Selection {
            qualities: menu,
            sources,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn playback_request_matches_core_and_preserves_form_values() {
        let mut headers = header::HeaderMap::new();
        headers.insert(
            header::DATE,
            header::HeaderValue::from_static("Tue, 14 Nov 2023 22:13:20 GMT"),
        );
        let ts = timestamp(&headers).unwrap();
        assert_eq!(ts, 1_700_000_000);
        let mut params = json!({
            "key":"key","rand_str":"seed","enc_time":1,"is_special":0,"enc_data":"a+b=="
        });
        let fields = form(&params, "321", "visitor", ts, "0", "").unwrap();
        assert_eq!(fields[1].1, "d0b14fcbf275afaeae30144cf7291334");
        let request = http::client()
            .unwrap()
            .post(PLAY)
            .form(&fields)
            .build()
            .unwrap();
        let bytes = request.body().unwrap().as_bytes().unwrap();
        assert!(bytes.starts_with(b"enc_data=a%2Bb%3D%3D&"));
        params["is_special"] = json!(1);
        let fields = form(&params, "321", "visitor", ts, "3", "edge").unwrap();
        assert_eq!(fields[1].1, "ca28c4f4601e1d239c6568ac571462f6");
        assert_eq!(fields[4].1, "3");
        assert_eq!(fields[5].1, "edge");
        params["enc_time"] = json!(33);
        assert!(form(&params, "321", "visitor", ts, "0", "").is_err());
        params["enc_time"] = json!(1);
        params["is_special"] = json!(2);
        assert!(form(&params, "321", "visitor", ts, "0", "").is_err());
    }

    #[test]
    fn real_rate_is_first_and_high_or_paid_options_are_not_advertised() {
        let mut body = json!({
            "rate":"4", "multirates":[
                {"rate":0,"name":"原画"},{"rate":8},{"rate":4,"name":"蓝光"},
                {"rate":4},{"rate":3,"name":"高清"},{"rate":2},{"rate":2,"diamondFan":1}
            ],
            "rtmp_url":"https://fixture.douyucdn2.cn/live/", "rtmp_live":"a.flv?x=a+b==&amp;tag=1",
            "rtmp_cdn":"main", "cdnsWithName":[
                {"cdn":"main"},{"cdn":"scdn-2"},{"cdn":"edge"},{"cdn":"edge"},
                {"cdn":"bad/path"},{"cdn":"private","need_login":true}
            ]
        });
        let menu = qualities(&body).unwrap();
        assert_eq!(menu.len(), 2);
        assert_eq!(menu[0].id, "4");
        assert_eq!(menu[0].label, "蓝光");
        assert_eq!(menu[1].id, "3");
        assert_eq!(alternatives(&body), ["edge", "scdn-2"]);
        assert_eq!(address(&body, "0").err(), Some(SiteError::Unsupported));
        let url = address(&body, "4").unwrap();
        assert_eq!(url.query(), Some("x=a+b==&tag=1"));
        let primary = line(&body, "4", &url, 1, 4_102_444_800).unwrap();
        assert!(!primary.stream.is_hls());
        assert_eq!(primary.video_codec, crate::VideoCodec::Unknown);
        body["video_codec"] = json!("AVC");
        assert_eq!(
            line(&body, "4", &url, 1, 4_102_444_800)
                .unwrap()
                .video_codec,
            crate::VideoCodec::Avc
        );
        body["codec"] = json!("hevc");
        assert_eq!(
            line(&body, "4", &url, 1, 4_102_444_800).err(),
            Some(SiteError::Unsupported)
        );
        body["rtmp_url"] = json!("https://fixture.douyucdn2.cn.invalid");
        assert_eq!(address(&body, "4").err(), Some(SiteError::Unsupported));
        body["multirates"][3]["diamondFan"] = json!(1);
        assert_eq!(qualities(&body).err(), Some(SiteError::Forbidden));
    }

    #[test]
    fn public_cdn_is_scoped_to_the_returned_h5_route() {
        let url = endpoint("https://fixture.douyucdn2.cn/live.flv").unwrap();
        let stream = |route: &str| {
            line(&json!({"rtmp_cdn":route}), "4", &url, 1, 4_102_444_800)
                .unwrap()
                .stream
        };
        let direct = stream("");
        assert_eq!(stream("hw-h5-extra"), direct);
        assert_eq!(stream("hw"), direct);
        assert_eq!(
            stream("hw-h5"),
            direct.clone().with_public_cdn(&["livehwc4.com"]).unwrap()
        );
        assert_eq!(
            stream("hs-h5"),
            direct.with_public_cdn(&["bytefcdnrd.com"]).unwrap()
        );
    }

    #[test]
    fn wrong_room_or_denial_never_yields_lines() {
        let mut response = json!({"error":0, "data":{"room_id":321,"rate":4}});
        assert_eq!(
            authorized(&response, "322").err(),
            Some(SiteError::Malformed)
        );
        assert_eq!(
            address(authorized(&response, "321").unwrap(), "4").err(),
            Some(SiteError::VerificationRequired)
        );
        response["data"]["is_paid"] = json!(1);
        assert_eq!(
            authorized(&response, "321").err(),
            Some(SiteError::Forbidden)
        );
        response["data"]["is_paid"] = json!(0);
        response["code"] = json!(429);
        assert_eq!(
            authorized(&response, "321").err(),
            Some(SiteError::RateLimited)
        );
    }

    #[test]
    fn relative_expiry_is_only_valid_on_fresh_h5_lines() {
        use super::super::expiry;
        let mut url = endpoint("https://fixture.douyucdn2.cn/live.flv?expire=300").unwrap();
        let start = 1_700_000_000;
        assert_eq!(expiry(&url, Some(start)).unwrap(), Some(start + 300));
        assert_eq!(expiry(&url, None).unwrap(), Some(300));
        url.set_query(Some("expire=0"));
        assert_eq!(expiry(&url, Some(start)).unwrap(), None);
        assert_eq!(expiry(&url, None).unwrap(), Some(0));
        url.set_query(Some("expire=0&deadline=1"));
        assert_eq!(expiry(&url, Some(start)).unwrap(), Some(1));
        url.set_query(Some("expire=300&deadline=1"));
        assert_eq!(expiry(&url, Some(start)).unwrap(), Some(1));
        url.set_query(Some("expire=1600000000"));
        assert_eq!(expiry(&url, Some(start)).unwrap(), Some(1_600_000_000));
    }
}
