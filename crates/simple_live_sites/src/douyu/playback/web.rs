//! 公开播放接口对照 AllLive.Core/DouyuPlayback.cs 和
//! https://github.com/streamlink/streamlink/blob/master/src/streamlink/plugins/douyu.py
//! 只接收平台返回的 JSON 参数，不加载脚本、第三方服务或账号凭据。
use super::{
    Selection, WEB, codec_allowed, endpoint, hls, locked, number, source, split_flv, text,
};
use crate::{
    Quality, Room, SiteError, SiteResult,
    douyu::{browser, cookie, data},
    http,
};
use reqwest::{Client, Url, header};
use serde_json::Value;
use std::{
    collections::HashSet,
    future::Future,
    pin::Pin,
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
) -> SiteResult<[(&'static str, String); 12]> {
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
        ("cdn", cdn.to_owned()),
        ("ver", "Douyu_new".into()),
        ("rate", rate.to_owned()),
        ("hevc", "0".into()),
        ("iar", "0".into()),
        ("fa", "0".into()),
        ("ive", "0".into()),
        ("sov", "0".into()),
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

trait Api {
    fn fetch<'a>(
        &'a self,
        rate: &'a str,
        cdn: &'a str,
    ) -> Pin<Box<dyn Future<Output = SiteResult<Value>> + 'a>>;
}

impl Api for Session<'_> {
    fn fetch<'a>(
        &'a self,
        rate: &'a str,
        cdn: &'a str,
    ) -> Pin<Box<dyn Future<Output = SiteResult<Value>> + 'a>> {
        Box::pin(Session::request(self, rate, cdn))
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
    if hls(&url) || !codec_allowed(body, false) {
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
    let mut line = source(url, selected, index, Some(started))?;
    // 斗鱼 hs-h5 / hw-h5 通过 302 分配 HTTPS FLV 边缘节点。与虎牙 TX 一样，
    // 只授权给本次返回的特定线路，跨域跳转由 player-net 移除原站请求头。
    let domains: &'static [&'static str] = match body["rtmp_cdn"].as_str() {
        Some("hs-h5") => &["bytefcdnrd.com"],
        Some("hw-h5") => &["livehwc4.com"],
        _ => &[],
    };
    if !domains.is_empty() {
        line.stream = line
            .stream
            .with_public_cdn(domains)
            .map_err(|_| SiteError::Malformed)?;
    }
    Ok(line)
}

fn record(failure: &mut Option<SiteError>, error: SiteError) {
    // 同一批候选均不可用时，拒绝优先于失效，其次为格式错误和不支持的编码。
    let priority = |error| match error {
        SiteError::Forbidden => 3,
        SiteError::Expired => 2,
        SiteError::Malformed => 1,
        _ => 0,
    };
    if failure.is_none_or(|old| priority(error) > priority(old)) {
        *failure = Some(error);
    }
}

fn add_line(
    body: &Value,
    selected: &str,
    started: u64,
    sources: &mut Vec<crate::Source>,
    seen: &mut HashSet<Url>,
    failure: &mut Option<SiteError>,
) {
    let url = match address(body, selected) {
        Ok(url) => url,
        Err(error) => return record(failure, error),
    };
    if seen.contains(&url) {
        return;
    }
    match line(body, selected, &url, sources.len() + 1, started) {
        Ok(source) => {
            seen.insert(url);
            sources.push(source);
        }
        Err(error) => record(failure, error),
    }
}

async fn selection(
    api: &impl Api,
    requested: Option<&str>,
    alternatives_needed: bool,
    started: u64,
) -> SiteResult<Selection> {
    let first = api.fetch("0", "").await?;
    let menu = qualities(&first)?;
    let default = &menu.first().ok_or(SiteError::Unsupported)?.id;
    let selected = requested.unwrap_or(default);
    let body = if selected == default {
        first
    } else {
        if !menu.iter().any(|q| q.id == selected) {
            return Err(SiteError::Unsupported);
        }
        let result = api.fetch(selected, "").await?;
        qualities(&result)?;
        result
    };
    let names = alternatives(&body);
    let mut sources = Vec::new();
    let mut seen = HashSet::new();
    let mut failure = None;
    // 主线路可能因证书等限制被 endpoint 拒绝，但接口仍声明了其它 CDN。
    // 主线路不可用时要按顺序继续尝试，不能把它的错误直接返回。
    add_line(
        &body,
        selected,
        started,
        &mut sources,
        &mut seen,
        &mut failure,
    );
    if alternatives_needed || sources.is_empty() {
        // 备用线路总共最多等待 1.5 秒，单个 CDN 失败不丢弃已取得的线路。
        let _ = tokio::time::timeout(Duration::from_millis(1500), async {
            for cdn in names {
                let result = match api.fetch(selected, cdn).await {
                    Ok(result) => result,
                    Err(SiteError::Network | SiteError::Timeout | SiteError::Expired) => continue,
                    Err(_) => break,
                };
                if qualities(&result).is_err() {
                    break;
                }
                add_line(
                    &result,
                    selected,
                    started,
                    &mut sources,
                    &mut seen,
                    &mut failure,
                );
                if !alternatives_needed && !sources.is_empty() {
                    break;
                }
            }
        })
        .await;
    }
    if sources.is_empty() {
        return Err(failure.unwrap_or(SiteError::Unsupported));
    }
    Ok(Selection {
        qualities: menu,
        sources,
    })
}

pub(in crate::douyu) fn web_selection(
    room: &Room,
    requested: Option<&str>,
    alternatives_needed: bool,
    cancel: &AtomicBool,
) -> SiteResult<Selection> {
    http::wait(cancel, async {
        let visitor = match cookie::device_id() {
            Some(id) => id,
            None => {
                let mut random = [0; 16];
                getrandom::fill(&mut random).map_err(|_| SiteError::Network)?;
                format!("{:032x}", u128::from_be_bytes(random))
            }
        };
        let session = Session {
            client: browser::playback_client()?,
            id: &room.id,
            cancel,
            visitor,
        };
        // LiveStream 在本机判断过期，以本轮申请开始时间计算相对有效期，计入网络耗时。
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| SiteError::Malformed)?
            .as_secs();
        let result = selection(&session, requested, alternatives_needed, started).await;
        http::check(cancel)?;
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{cell::RefCell, collections::HashMap};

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
        assert_eq!(fields[6].1, "3");
        assert_eq!(fields[4].1, "edge");
        assert_eq!(fields[5].1, "Douyu_new");
        assert_eq!(fields[8].1, "0");
        assert_eq!(fields[10].1, "0");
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
        assert!(!source(&url, "4", 1, None).unwrap().stream.is_hls());
        body["rtmp_url"] = json!("https://fixture.douyucdn2.cn.invalid");
        assert_eq!(address(&body, "4").err(), Some(SiteError::Unsupported));
        body["multirates"][3]["diamondFan"] = json!(1);
        assert_eq!(qualities(&body).err(), Some(SiteError::Forbidden));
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

    struct Mock {
        bodies: HashMap<(String, String), Value>,
        calls: RefCell<Vec<(String, String)>>,
    }

    impl Mock {
        fn new(bodies: &[(&str, &str, Value)]) -> Self {
            Self {
                bodies: bodies
                    .iter()
                    .map(|(rate, cdn, body)| (((*rate).into(), (*cdn).into()), body.clone()))
                    .collect(),
                calls: RefCell::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<(String, String)> {
            self.calls.borrow().clone()
        }
    }

    impl Api for Mock {
        fn fetch<'a>(
            &'a self,
            rate: &'a str,
            cdn: &'a str,
        ) -> Pin<Box<dyn Future<Output = SiteResult<Value>> + 'a>> {
            self.calls
                .borrow_mut()
                .push((rate.to_owned(), cdn.to_owned()));
            let result = self
                .bodies
                .get(&(rate.to_owned(), cdn.to_owned()))
                .cloned()
                .ok_or(SiteError::Unsupported);
            Box::pin(async move { result })
        }
    }

    fn web_body(cdn: &str, host: &str) -> Value {
        json!({
            "rate":4,
            "multirates":[{"rate":0,"name":"原画"},{"rate":4,"name":"蓝光"}],
            "rtmp_cdn":cdn,
            "rtmp_url":format!("https://{host}/live"),
            "rtmp_live":"a.flv?expire=600",
            "cdnsWithName":[{"cdn":"scdnculinsy"},{"cdn":"hw-h5"},{"cdn":"hs-h5"}]
        })
    }

    fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    #[test]
    fn rejected_default_cdn_falls_back_to_declared_alternatives() {
        let started = now();
        let mock = Mock::new(&[
            (
                "0",
                "",
                web_body("scdnculinsy", "stream-shenyang.edgesrv.com"),
            ),
            ("4", "hw-h5", web_body("hw-h5", "hwa.douyucdn2.cn")),
        ]);
        for alternatives_needed in [false, true] {
            mock.calls.borrow_mut().clear();
            let cancel = AtomicBool::new(false);
            let selected = http::wait(
                &cancel,
                selection(&mock, None, alternatives_needed, started),
            )
            .unwrap();
            assert_eq!(selected.qualities.len(), 1);
            assert_eq!(selected.sources.len(), 1);
            assert_eq!(selected.sources[0].label, "线路 1");
            assert_eq!(selected.sources[0].stream.quality_id(), "4");
            assert!(!selected.sources[0].stream.is_hls());
            let expected = if alternatives_needed {
                vec![
                    ("0".to_owned(), String::new()),
                    ("4".to_owned(), "hw-h5".to_owned()),
                    ("4".to_owned(), "hs-h5".to_owned()),
                ]
            } else {
                vec![
                    ("0".to_owned(), String::new()),
                    ("4".to_owned(), "hw-h5".to_owned()),
                ]
            };
            assert_eq!(mock.calls(), expected);
        }
    }

    #[test]
    fn unplayable_alternative_does_not_hide_a_later_declared_cdn() {
        let mock = Mock::new(&[
            (
                "0",
                "",
                web_body("scdnculinsy", "stream-shenyang.edgesrv.com"),
            ),
            (
                "4",
                "hw-h5",
                web_body("hw-h5", "stream-shenyang.edgesrv.com"),
            ),
            ("4", "hs-h5", web_body("hs-h5", "huosa.douyucdn2.cn")),
        ]);
        let cancel = AtomicBool::new(false);
        let selected = http::wait(&cancel, selection(&mock, None, false, now())).unwrap();
        assert_eq!(selected.sources.len(), 1);
        assert_eq!(selected.sources[0].label, "线路 1");
        assert_eq!(
            mock.calls(),
            [
                ("0".to_owned(), String::new()),
                ("4".to_owned(), "hw-h5".to_owned()),
                ("4".to_owned(), "hs-h5".to_owned()),
            ]
        );
    }

    #[test]
    fn unavailable_cdns_keep_the_site_error() {
        let mock = Mock::new(&[(
            "0",
            "",
            web_body("scdnculinsy", "stream-shenyang.edgesrv.com"),
        )]);
        let cancel = AtomicBool::new(false);
        assert_eq!(
            http::wait(&cancel, selection(&mock, None, false, now())).err(),
            Some(SiteError::Unsupported)
        );
    }
}
