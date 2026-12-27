//! 原生扫码。每次用户发起登录都使用独立会话，确认后复用各站只读核验。
use super::*;
use std::{
    sync::{Arc, atomic::Ordering},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const DOUYU_ORIGIN: &str = "https://passport.douyu.com";
const HUYA_ORIGIN: &str = "https://udblgn.huya.com";

// 回调请求没有 Cookie、自动跳转或来自调用方的自定义请求头。
pub(crate) enum ScanRequest<'a> {
    DouyuGenerate,
    DouyuPoll(&'a str),
    DouyuConfirm(&'a str),
    Huya {
        session: u128,
        poll: Option<(&'a str, &'a str)>,
    },
}

fn timestamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn douyu_callback(raw: &str) -> Result<Url> {
    if raw.len() > 4096
        || raw
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(AccountError::Malformed);
    }
    let mut url = Url::parse(raw).map_err(|_| AccountError::Malformed)?;
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.host_str() != Some("www.douyu.com")
        || url.path() != "/api/passport/login"
        || url.query().is_none_or(str::is_empty)
        || url.query_pairs().any(|(name, _)| name == "callback")
    {
        return Err(AccountError::Malformed);
    }
    url.query_pairs_mut()
        .append_pair("callback", "appClient_json_callback");
    Ok(url)
}

impl ScanRequest<'_> {
    pub(super) fn build(self, client: &Client) -> Result<reqwest::Request> {
        let req = match self {
            Self::Huya { session, poll } => return huya_request(client, session, poll),
            Self::DouyuGenerate => client
                .post("https://passport.douyu.com/scan/generateCode")
                .header(header::ORIGIN, DOUYU_ORIGIN)
                .form(&[("client_id", "1"), ("isMultiAccount", "0")]),
            Self::DouyuPoll(key) => client
                .get("https://passport.douyu.com/japi/scan/auth")
                .query(&[("time", timestamp().to_string().as_str()), ("code", key)]),
            Self::DouyuConfirm(raw) => client.get(douyu_callback(raw)?),
        };
        req.header(header::USER_AGENT, crate::Douyu::WEB_USER_AGENT)
            .header(header::REFERER, SiteId::Douyu.web_login_spec().login_url)
            .header("X-Requested-With", "XMLHttpRequest")
            .build()
            .map_err(|_| AccountError::Malformed)
    }
}

fn huya_request(
    client: &Client,
    session: u128,
    poll: Option<(&str, &str)>,
) -> Result<reqwest::Request> {
    let (endpoint, uri, data) = match poll {
        None => ("getQrId", "70001", serde_json::json!({})),
        Some((key, _)) => (
            "tryQrLogin",
            "70003",
            serde_json::json!({
                "qrId": key, "remember": "0", "behavior": "", "page": "https://www.huya.com/"
            }),
        ),
    };
    let body = serde_json::json!({
        "uri": uri, "version": "2.2", "context": "WB---", "appId": "5002",
        "lcid": "2052", "byPass": "3", "sdid": session.to_string(),
        "requestId": timestamp().to_string(), "data": data
    });
    let mut req = client
        .post(format!("{HUYA_ORIGIN}/qrLgn/{endpoint}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, BROWSER_UA)
        .header(header::REFERER, "https://udblgn.huya.com/")
        .header(header::ORIGIN, HUYA_ORIGIN)
        .body(body.to_string());
    if let Some((_, cookie)) = poll {
        let mut header = HeaderValue::from_str(cookie).map_err(|_| AccountError::Malformed)?;
        header.set_sensitive(true);
        req = req.header(header::COOKIE, header);
    }
    req.build().map_err(|_| AccountError::Malformed)
}

fn scan_reply(api: &impl Api, request: ScanRequest<'_>, cancel: &AtomicBool) -> Result<Reply> {
    let reply = api.get(Call::Scan(request), cancel)?;
    match reply.status {
        200 => Ok(reply),
        429 => Err(AccountError::RateLimited),
        301..=399 | 401 | 403 | 412 => Err(AccountError::Forbidden),
        408 | 504 => Err(AccountError::Timeout),
        _ => Err(AccountError::Network),
    }
}

fn scan_json(reply: &Reply, code: &str) -> Result<(i64, Value)> {
    let mut doc: Value = serde_json::from_slice(&reply.raw).map_err(|_| AccountError::Malformed)?;
    let status = doc[code]
        .as_i64()
        .or_else(|| doc[code].as_str()?.parse().ok())
        .ok_or(AccountError::Malformed)?;
    if matches!(status, 429 | -429) {
        return Err(AccountError::RateLimited);
    }
    Ok((status, doc["data"].take()))
}

enum Protocol {
    Bilibili,
    Douyu,
    Huya {
        session: u128,
        cookie: Zeroizing<String>,
    },
}

#[derive(Clone)]
pub struct QrLogin(Arc<Qr>);

struct Qr {
    protocol: Protocol,
    url: Zeroizing<String>,
    key: Zeroizing<String>,
    issued: Instant,
    finished: AtomicBool,
}

#[derive(Debug)]
pub enum LoginPoll {
    Waiting,
    Scanned,
    Expired,
    Confirmed(AccountSession),
}

impl fmt::Debug for QrLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("QrLogin(..)")
    }
}

impl QrLogin {
    pub fn create(cancel: &AtomicBool) -> Result<Self> {
        Self::for_site(SiteId::Bilibili, cancel)
    }

    pub fn for_site(site: SiteId, cancel: &AtomicBool) -> Result<Self> {
        Self::begin_using(site, &Network, cancel)
    }

    pub(super) fn begin_using(site: SiteId, api: &impl Api, cancel: &AtomicBool) -> Result<Self> {
        check(cancel)?;
        match site {
            SiteId::Bilibili => Self::from_response(api.get(Call::BiliGenerate, cancel)?),
            SiteId::Douyu => {
                let reply = scan_reply(api, ScanRequest::DouyuGenerate, cancel)?;
                let (status, data) = scan_json(&reply, "error")?;
                if status != 0 {
                    return Err(AccountError::Forbidden);
                }
                let key = scan_key(&data["code"])?;
                let url =
                    format!("https://m.douyu.com/topic/scan-login-middle-page?scan_code={key}");
                if data["url"].as_str() != Some(&url) {
                    return Err(AccountError::Malformed);
                }
                Ok(Self::new(Protocol::Douyu, key, url))
            }
            SiteId::Huya => {
                let session = timestamp();
                let reply = scan_reply(
                    api,
                    ScanRequest::Huya {
                        session,
                        poll: None,
                    },
                    cancel,
                )?;
                let (status, data) = scan_json(&reply, "returnCode")?;
                if status != 0 {
                    return Err(AccountError::Forbidden);
                }
                let key = scan_key(&data["qrId"])?;
                // 仅向同一登录主机回送本次二维码的绑定标识，绝不进入账号存储。
                let cookie = reply
                    .headers
                    .get_all(header::SET_COOKIE)
                    .iter()
                    .filter_map(|h| h.to_str().ok()?.split(';').next())
                    .find(|pair| {
                        pair.strip_prefix("web_qrlogin_confirm_id=")
                            .is_some_and(|value| valid_cookie_value(value, 128))
                    })
                    .ok_or(AccountError::Malformed)?;
                // 官方 getQrImg 对应的固定确认页，本地编码以复用所有客户端的二维码矩阵。
                let url = format!("https://aq.huya.com/r/confirm.html?k={key}&id");
                Ok(Self::new(
                    Protocol::Huya {
                        session,
                        cookie: Zeroizing::new(cookie.to_owned()),
                    },
                    key,
                    url,
                ))
            }
            SiteId::Douyin => Err(AccountError::Unsupported),
        }
    }

    pub(crate) fn from_response(res: Reply) -> Result<Self> {
        let data = res.bili_data()?;
        let key = scan_key(&data["qrcode_key"])?;
        let raw = data["url"].as_str().ok_or(AccountError::Malformed)?;
        if raw.len() > 2048
            || raw.chars().any(|c| c.is_whitespace() || c.is_control())
            || raw.contains('\\')
        {
            return Err(AccountError::Malformed);
        }
        let url = Url::parse(raw).map_err(|_| AccountError::Malformed)?;
        let mut keys = url.query_pairs().filter(|(name, _)| name == "qrcode_key");
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
            || url.fragment().is_some()
            || !matches!(
                (url.host_str(), url.path()),
                (Some("passport.bilibili.com"), "/h5-app/passport/login/scan")
                    | (Some("account.bilibili.com"), "/h5/account-h5/auth/scan-web")
            )
            || !keys.next().is_some_and(|(_, v)| v == key)
            || keys.next().is_some()
        {
            return Err(AccountError::Malformed);
        }
        Ok(Self::new(Protocol::Bilibili, key, raw.to_owned()))
    }

    fn new(protocol: Protocol, key: &str, url: String) -> Self {
        Self(Arc::new(Qr {
            protocol,
            key: Zeroizing::new(key.to_owned()),
            url: Zeroizing::new(url),
            issued: Instant::now(),
            finished: AtomicBool::new(false),
        }))
    }

    /// 只交给本地二维码编码器，禁止写入文件、日志或第三方图片服务。
    pub fn qr_url(&self) -> &str {
        &self.0.url
    }

    /// 调用方每 3 秒串行轮询一次。
    pub fn poll(&self, cancel: &AtomicBool) -> Result<LoginPoll> {
        self.poll_using(&Network, cancel)
    }

    pub(crate) fn poll_using(&self, api: &impl Api, cancel: &AtomicBool) -> Result<LoginPoll> {
        check(cancel)?;
        let lifetime = if matches!(self.0.protocol, Protocol::Huya { .. }) {
            300
        } else {
            180
        };
        if self.0.finished.load(Ordering::Acquire)
            || self.0.issued.elapsed() >= Duration::from_secs(lifetime)
        {
            return Ok(LoginPoll::Expired);
        }
        let result = match self.0.protocol {
            Protocol::Bilibili => self.poll_bili(api, cancel),
            Protocol::Douyu => self.poll_douyu(api, cancel),
            Protocol::Huya {
                session,
                ref cookie,
            } => self.poll_huya(api, session, cookie, cancel),
        };
        if matches!(
            result,
            Ok(LoginPoll::Expired) | Err(AccountError::Cancelled)
        ) {
            self.0.finished.store(true, Ordering::Release);
        }
        check(cancel)?;
        result
    }

    fn poll_bili(&self, api: &impl Api, cancel: &AtomicBool) -> Result<LoginPoll> {
        let reply = api.get(Call::BiliPoll(&self.0.key), cancel)?;
        let code = reply.bili_data()?["code"]
            .as_i64()
            .ok_or(AccountError::Malformed)?;
        match code {
            86101 => Ok(LoginPoll::Waiting),
            86090 => Ok(LoginPoll::Scanned),
            86038 => Ok(LoginPoll::Expired),
            0 => {
                if self.0.finished.swap(true, Ordering::AcqRel) {
                    return Ok(LoginPoll::Expired);
                }
                let cred = bili_confirmed_cookie(&reply.headers)?;
                drop(reply);
                let profile = verify_bili_using(api, &cred, cancel)?;
                Ok(LoginPoll::Confirmed(AccountSession::new(
                    SiteId::Bilibili,
                    profile,
                    cred,
                )))
            }
            _ => Err(AccountError::Forbidden),
        }
    }

    fn poll_douyu(&self, api: &impl Api, cancel: &AtomicBool) -> Result<LoginPoll> {
        let reply = scan_reply(api, ScanRequest::DouyuPoll(&self.0.key), cancel)?;
        let (status, data) = scan_json(&reply, "error")?;
        match status {
            -2 => Ok(LoginPoll::Waiting),
            1 => Ok(LoginPoll::Scanned),
            -1 => Ok(LoginPoll::Expired),
            0 => {
                if self.0.finished.swap(true, Ordering::AcqRel) {
                    return Ok(LoginPoll::Expired);
                }
                let url = data["url"].as_str().ok_or(AccountError::Malformed)?;
                let callback = scan_reply(api, ScanRequest::DouyuConfirm(url), cancel)?;
                let cred = confirmed_cookie(SiteId::Douyu, &[&reply, &callback])?;
                let profile = verify_douyu_using(api, &cred, cancel)?;
                Ok(LoginPoll::Confirmed(AccountSession::new(
                    SiteId::Douyu,
                    profile,
                    cred,
                )))
            }
            _ => Err(AccountError::Forbidden),
        }
    }

    fn poll_huya(
        &self,
        api: &impl Api,
        session: u128,
        cookie: &str,
        cancel: &AtomicBool,
    ) -> Result<LoginPoll> {
        let reply = scan_reply(
            api,
            ScanRequest::Huya {
                session,
                poll: Some((&self.0.key, cookie)),
            },
            cancel,
        )?;
        let (status, data) = scan_json(&reply, "returnCode")?;
        if status != 0 {
            return Err(AccountError::Forbidden);
        }
        match data["stage"].as_i64() {
            Some(0 | 4) => Ok(LoginPoll::Waiting),
            Some(1) => Ok(LoginPoll::Scanned),
            Some(5 | 6) => Ok(LoginPoll::Expired),
            Some(7) => Err(AccountError::Cancelled),
            Some(2 | 3) => {
                if self.0.finished.swap(true, Ordering::AcqRel) {
                    return Ok(LoginPoll::Expired);
                }
                let cred = confirmed_cookie(SiteId::Huya, &[&reply])?;
                let profile = verify_huya_using(api, &cred, cancel)?;
                Ok(LoginPoll::Confirmed(AccountSession::new(
                    SiteId::Huya,
                    profile,
                    cred,
                )))
            }
            Some(_) => Err(AccountError::Forbidden),
            None => Err(AccountError::Malformed),
        }
    }
}

fn scan_key(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|key| {
            !key.is_empty()
                && key.len() <= 128
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
        .ok_or(AccountError::Malformed)
}

fn confirmed_cookie(site: SiteId, replies: &[&Reply]) -> Result<NormalizedCredential> {
    let mut fields = BTreeMap::new();
    for reply in replies {
        for header in reply.headers.get_all(header::SET_COOKIE) {
            let raw = header.to_str().map_err(|_| AccountError::Malformed)?;
            let pair = raw.split(';').next().ok_or(AccountError::Malformed)?;
            let (key, value) = pair.split_once('=').ok_or(AccountError::Malformed)?;
            if value.is_empty() {
                fields.remove(key);
            } else {
                fields.insert(key.to_owned(), Zeroizing::new(value.to_owned()));
            }
        }
    }
    normalize_cookie(site, &build_header(&fields))
}
