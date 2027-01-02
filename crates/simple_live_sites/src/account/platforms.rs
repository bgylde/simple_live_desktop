//! 四平台 Cookie 白名单规范化、官方只读账号核验、Web 登录配置与原生扫码协议。
mod qr;
use super::{
    AccountError, AccountProfile, AccountSession, Result, SiteId, VaultSecret, check,
    decode_fields_map, now_unix, parse_positive_u64,
};
use crate::{bilibili, douyin, fields, http};
use base64::Engine as _;
pub use qr::{LoginPoll, QrLogin};
use reqwest::{
    Client, Url,
    header::{self, HeaderMap, HeaderValue},
    redirect, retry,
};
use serde_json::Value;
use std::{collections::BTreeMap, fmt, pin::pin, sync::atomic::AtomicBool, time::Duration};
use tokio::{runtime::Builder, time::timeout};
use zeroize::Zeroizing;

const BILI_GENERATE: &str = "https://passport.bilibili.com/x/passport-login/web/qrcode/generate";
const BILI_POLL: &str = "https://passport.bilibili.com/x/passport-login/web/qrcode/poll";
const BILI_PROFILE: &str = "https://api.bilibili.com/x/member/web/account";
const DOUYU_USER_INFO: &str = "https://www.douyu.com/member/cp/getUserInfo";
const DOUYU_FOLLOW_CHECK: &str = "https://www.douyu.com/wgapi/livenc/liveweb/follow/list";
const HUYA_SUBSCRIBE_CHECK: &str = "https://fw.huya.com/dispatch";
const DOUYIN_USER_ME: &str = "https://live.douyin.com/webcast/user/me/";
const DOUYIN_LIVE_HOME: &str = "https://live.douyin.com/";

const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const MAX_BODY: usize = 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug)]
pub struct WebLoginSpec {
    pub site: SiteId,
    pub user_agent: Option<&'static str>,
    pub login_url: &'static str,
    pub qr_login_url: &'static str,
    pub allowed_hosts: &'static [&'static str],
    pub cookie_urls: &'static [&'static str],
    pub required_cookies: &'static [&'static str],
    pub native_qr: bool,
}

impl WebLoginSpec {
    /// 检查某个 HTTPS 主机是否在当前平台的官方白名单中。
    pub fn allows_host(&self, host: &str) -> bool {
        let host = host.trim().to_ascii_lowercase();
        self.allowed_hosts.iter().any(|allowed| {
            let allowed = allowed.to_ascii_lowercase();
            host == allowed || host.ends_with(&format!(".{allowed}"))
        })
    }

    /// 检查从 WebView 采集到的原始 Cookie 文本是否已具备完成登录的必备字段。
    pub fn has_required_cookies(&self, raw_cookie: &str) -> bool {
        validate_cookie_fields(self.site, raw_cookie)
    }
}

pub fn web_login_spec(site: SiteId) -> WebLoginSpec {
    match site {
        SiteId::Bilibili => WebLoginSpec {
            site,
            user_agent: None,
            login_url: "https://passport.bilibili.com/login",
            qr_login_url: "https://passport.bilibili.com/login",
            allowed_hosts: &[
                "passport.bilibili.com",
                "account.bilibili.com",
                "m.bilibili.com",
                "www.bilibili.com",
                "live.bilibili.com",
                "bilibili.com",
            ],
            cookie_urls: &[
                "https://api.bilibili.com/",
                "https://www.bilibili.com/",
                "https://live.bilibili.com/",
            ],
            required_cookies: &["SESSDATA"],
            native_qr: site.supports_native_qr(),
        },
        SiteId::Douyu => WebLoginSpec {
            site,
            user_agent: Some(crate::Douyu::WEB_USER_AGENT),
            login_url: "https://passport.douyu.com/member/login",
            qr_login_url: "https://passport.douyu.com/member/login",
            allowed_hosts: &[
                "passport.douyu.com",
                "www.douyu.com",
                "m.douyu.com",
                "douyu.com",
            ],
            // 优先读取主站，补齐移动网页的账号字段，不拼入仅限 passport 的临时凭据。
            cookie_urls: &["https://www.douyu.com/", "https://m.douyu.com/"],
            // 候选字段，仅用 has_required_cookies 判断两种登录方式是否完整。
            required_cookies: &["acf_uid", "acf_auth", "m_uid", "acf_jwt_token"],
            native_qr: site.supports_native_qr(),
        },
        SiteId::Huya => WebLoginSpec {
            site,
            user_agent: Some(BROWSER_UA),
            login_url: "https://i.huya.com/",
            qr_login_url: "https://i.huya.com/",
            allowed_hosts: &[
                "www.huya.com",
                "m.huya.com",
                "i.huya.com",
                "udb.huya.com",
                "udblgn.huya.com",
                "udb3lgn.huya.com",
                "aq.huya.com",
                "huya.com",
            ],
            cookie_urls: &[
                "https://www.huya.com/",
                "https://i.huya.com/",
                "https://udb.huya.com/",
            ],
            required_cookies: &["yyuid", "udb_passdata"],
            native_qr: site.supports_native_qr(),
        },
        SiteId::Douyin => WebLoginSpec {
            site,
            user_agent: Some(BROWSER_UA),
            login_url: "https://creator.douyin.com/",
            qr_login_url: "https://creator.douyin.com/",
            allowed_hosts: &[
                "creator.douyin.com",
                "live.douyin.com",
                "www.douyin.com",
                "m.douyin.com",
                "sso.douyin.com",
                "passport.douyin.com",
                "login.douyin.com",
                "douyin.com",
                "verify.snssdk.com",
                "rmc.bytedance.com",
            ],
            cookie_urls: &[
                "https://live.douyin.com/",
                "https://www.douyin.com/",
                "https://douyin.com/",
            ],
            required_cookies: &["sessionid"],
            native_qr: site.supports_native_qr(),
        },
    }
}

#[derive(Clone)]
pub struct NormalizedCredential {
    pub(crate) header: Zeroizing<String>,
    fields: BTreeMap<String, Zeroizing<String>>,
    pub(crate) visitor_only: bool,
}

impl fmt::Debug for NormalizedCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NormalizedCredential(..)")
    }
}

impl NormalizedCredential {
    pub(crate) fn get(&self, name: &str) -> Option<Zeroizing<String>> {
        self.fields.get(name).cloned()
    }
}

/// 快速检查原始 Cookie 文本是否包含对应平台登录所需的最小字段（供 WebView 轮询判定）。
pub fn validate_cookie_fields(site: SiteId, raw: &str) -> bool {
    match normalize_cookie(site, raw) {
        Ok(cred) => !cred.visitor_only,
        Err(_) => false,
    }
}

fn token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn valid_cookie_value(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && value
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b',' | b';' | b'\\'))
}

fn strip_cookie_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.len() >= 7 && trimmed.as_bytes()[..7].eq_ignore_ascii_case(b"cookie:") {
        trimmed[7..].trim_start()
    } else {
        trimmed
    }
}

fn parse_cookie_map(raw: &str, max_bytes: usize) -> Result<BTreeMap<String, Zeroizing<String>>> {
    let raw = strip_cookie_prefix(raw);
    if raw.is_empty() {
        return Err(AccountError::Incomplete);
    }
    if raw.len() > max_bytes {
        return Err(AccountError::TooLong);
    }
    if raw.bytes().any(|b| b.is_ascii_control()) {
        return Err(AccountError::Malformed);
    }
    let mut pairs: BTreeMap<String, Zeroizing<String>> = BTreeMap::new();
    for part in raw.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some((name, value)) = part.split_once('=') else {
            return Err(AccountError::Malformed);
        };
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() || !name.bytes().all(token_byte) {
            return Err(AccountError::Malformed);
        }
        if let Some(old) = pairs.get(name) {
            if old.as_str() != value {
                return Err(AccountError::Malformed);
            }
            continue;
        }
        pairs.insert(name.to_owned(), Zeroizing::new(value.to_owned()));
    }
    Ok(pairs)
}

fn build_header(fields: &BTreeMap<String, Zeroizing<String>>) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::new());
    for (k, v) in fields {
        if !out.is_empty() {
            out.push_str("; ");
        }
        out.push_str(k);
        out.push('=');
        out.push_str(v.as_str());
    }
    out
}

/// 按平台白名单解析并规范化用户提交或 WebView 采集的 Cookie。
pub fn normalize_cookie(site: SiteId, raw: &str) -> Result<NormalizedCredential> {
    match site {
        SiteId::Bilibili => normalize_bilibili(raw),
        SiteId::Douyu => normalize_douyu(raw),
        SiteId::Huya => normalize_huya(raw),
        SiteId::Douyin => normalize_douyin(raw),
    }
}

fn normalize_bilibili(raw: &str) -> Result<NormalizedCredential> {
    let all = parse_cookie_map(raw, 16384)?;
    let mut kept = BTreeMap::new();
    for key in ["SESSDATA", "DedeUserID", "buvid3", "buvid4", "bili_jct"] {
        if let Some(val) = all.get(key) {
            if key == "DedeUserID" {
                parse_positive_u64(val)?;
            } else if !valid_cookie_value(val, 2048) {
                return Err(AccountError::Malformed);
            }
            kept.insert(key.to_owned(), val.clone());
        }
    }
    if !kept.contains_key("SESSDATA") {
        return Err(AccountError::Incomplete);
    }
    let header = build_header(&kept);
    Ok(NormalizedCredential {
        header,
        fields: kept,
        visitor_only: false,
    })
}

fn normalize_douyu(raw: &str) -> Result<NormalizedCredential> {
    let all = parse_cookie_map(raw, 16384)?;
    let mut kept = BTreeMap::new();
    for (k, v) in all {
        if k.starts_with("acf_")
            || matches!(
                k.as_str(),
                "dy_did"
                    | "dy_accounts_main"
                    | "ltp0"
                    | "m_did"
                    | "m_uid"
                    | "m_nickname"
                    | "m_ct"
                    | "m_ltkid"
                    | "m_biz"
                    | "m_stk"
            )
        {
            if v.is_empty() {
                continue;
            }
            if v.len() > 2048 || v.bytes().any(|b| !b.is_ascii_graphic() || b == b';') {
                return Err(AccountError::Malformed);
            }
            kept.insert(k, v);
        }
    }
    // 移动网页使用主站 JWT。弹幕令牌和用户资料都不能单独作为登录凭据。
    let classic = kept.contains_key("acf_uid") && kept.contains_key("acf_auth");
    let jwt = kept.contains_key("acf_jwt_token");
    if !classic && !jwt {
        return Err(AccountError::Incomplete);
    }
    let uid = kept
        .get("acf_uid")
        .or_else(|| kept.get("m_uid"))
        .ok_or(AccountError::Incomplete)?;
    parse_positive_u64(uid)?;
    if kept.get("m_uid").is_some_and(|mobile| mobile != uid) {
        return Err(AccountError::Malformed);
    }
    let header = build_header(&kept);
    if header.len() > 4096 {
        return Err(AccountError::TooLong);
    }
    Ok(NormalizedCredential {
        header,
        fields: kept,
        visitor_only: false,
    })
}

fn normalize_huya(raw: &str) -> Result<NormalizedCredential> {
    let all = parse_cookie_map(raw, 16384)?;
    const ALLOW: &[&str] = &[
        "yyuid",
        "udb_passdata",
        "udb_biztoken",
        "udb_n",
        "udb_uid",
        "huya_ua",
        "guid",
        "__yamid_tt1",
        "__yamid_new",
        "LBS",
    ];
    let mut kept = BTreeMap::new();
    for &key in ALLOW {
        if let Some(val) = all.get(key) {
            if val.is_empty() {
                continue;
            }
            if key == "yyuid" {
                parse_positive_u64(val)?;
            } else if val.len() > 2048 || val.bytes().any(|b| !b.is_ascii_graphic() || b == b';') {
                return Err(AccountError::Malformed);
            }
            kept.insert(key.to_owned(), val.clone());
        }
    }
    let has_uid = kept.contains_key("yyuid");
    let has_token = kept.contains_key("udb_passdata") || kept.contains_key("udb_biztoken");
    if !has_uid || !has_token {
        return Err(AccountError::Incomplete);
    }
    let header = build_header(&kept);
    if header.len() > 4096 {
        return Err(AccountError::TooLong);
    }
    Ok(NormalizedCredential {
        header,
        fields: kept,
        visitor_only: false,
    })
}

fn normalize_douyin(raw: &str) -> Result<NormalizedCredential> {
    let trimmed = strip_cookie_prefix(raw);
    if trimmed.is_empty() {
        return Err(AccountError::Incomplete);
    }
    // 兼容旧版 Android 只填单个 ttwid 值（无 '=' 或仅有 ttwid=...）
    if !trimmed.contains(';') {
        if let Some(value) = trimmed.strip_prefix("ttwid=") {
            return douyin_visitor_only(value);
        }
        if !trimmed.contains('=') {
            return douyin_visitor_only(trimmed);
        }
    }
    let all = parse_cookie_map(trimmed, 16384)?;
    const ALLOW: &[&str] = &[
        "sessionid",
        "sessionid_ss",
        "ttwid",
        "sid_guard",
        "uid_tt",
        "uid_tt_ss",
        "odin_tt",
        "passport_csrf_token",
        "passport_csrf_token_default",
        "s_v_web_id",
        "msToken",
        "csrf_session_id",
        "__ac_nonce",
        "__ac_signature",
        "UIFID",
        "webid",
        "bd_ticket_guard_client_data",
    ];
    let mut kept = BTreeMap::new();
    for &key in ALLOW {
        if let Some(val) = all.get(key) {
            if val.is_empty() {
                continue;
            }
            if val.len() > 2048 || val.bytes().any(|b| !b.is_ascii_graphic() || b == b';') {
                return Err(AccountError::Malformed);
            }
            kept.insert(key.to_owned(), val.clone());
        }
    }
    let has_session = kept.contains_key("sessionid") || kept.contains_key("sessionid_ss");
    if !has_session {
        if all.len() == 1
            && let Some(ttwid) = kept.get("ttwid")
        {
            return douyin_visitor_only(ttwid.as_str());
        }
        return Err(AccountError::Incomplete);
    }
    let header = build_header(&kept);
    if header.len() > 8192 {
        return Err(AccountError::TooLong);
    }
    Ok(NormalizedCredential {
        header,
        fields: kept,
        visitor_only: false,
    })
}

fn douyin_visitor_only(value: &str) -> Result<NormalizedCredential> {
    let value = value.trim();
    if value.trim_end_matches('=').is_empty()
        || value.trim_end_matches('=').contains('=')
        || !valid_cookie_value(value, 1024)
    {
        return Err(AccountError::Malformed);
    }
    let mut fields = BTreeMap::new();
    fields.insert("ttwid".to_owned(), Zeroizing::new(value.to_owned()));
    let header = build_header(&fields);
    Ok(NormalizedCredential {
        header,
        fields,
        visitor_only: true,
    })
}

fn percent_decode_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        if bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out)
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn fallback_douyu_name(cred: &NormalizedCredential, uid: &str) -> String {
    for key in ["acf_nickname", "m_nickname", "acf_username"] {
        if let Some(raw) = cred.get(key) {
            let decoded = percent_decode_lossy(raw.as_str());
            if !decoded.is_empty() {
                return decoded;
            }
        }
    }
    format!("斗鱼用户 {uid}")
}

fn fallback_huya_name(cred: &NormalizedCredential, uid: &str) -> String {
    if let Some(raw) = cred.get("udb_n") {
        // udb_n 有时为 URL 编码字符串或 Base64 UTF-8 字符串
        let unescaped = percent_decode_lossy(raw.as_str());
        if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(unescaped.as_bytes())
            && let Ok(name) = std::str::from_utf8(&decoded)
        {
            let clean: String = name
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(64)
                .collect();
            if !clean.is_empty() {
                return clean;
            }
        }
        if !unescaped.is_empty() {
            return unescaped;
        }
    }
    format!("虎牙用户 {uid}")
}

pub(crate) fn bili_confirmed_cookie(headers: &HeaderMap) -> Result<NormalizedCredential> {
    let mut kept = BTreeMap::new();
    for header in headers.get_all(header::SET_COOKIE).iter() {
        let raw = header.to_str().map_err(|_| AccountError::Malformed)?;
        let pair = raw.split(';').next().ok_or(AccountError::Malformed)?;
        let Some((key, value)) = pair.split_once('=') else {
            return Err(AccountError::Malformed);
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "SESSDATA" | "DedeUserID" | "buvid3" | "buvid4" => {
                if kept.contains_key(key) {
                    return Err(AccountError::Malformed);
                }
                if key == "DedeUserID" {
                    parse_positive_u64(value)?;
                } else if !valid_cookie_value(value, 2048) {
                    return Err(AccountError::Malformed);
                }
                kept.insert(key.to_owned(), Zeroizing::new(value.to_owned()));
            }
            _ => {}
        }
    }
    if !kept.contains_key("SESSDATA") {
        return Err(AccountError::Malformed);
    }
    let header = build_header(&kept);
    Ok(NormalizedCredential {
        header,
        fields: kept,
        visitor_only: false,
    })
}

pub(crate) fn verify_credential(
    site: SiteId,
    cred: &NormalizedCredential,
    cancel: &AtomicBool,
) -> Result<AccountProfile> {
    check(cancel)?;
    match site {
        SiteId::Bilibili => verify_bili_using(&Network, cred, cancel),
        SiteId::Douyu => verify_douyu_using(&Network, cred, cancel),
        SiteId::Huya => verify_huya_using(&Network, cred, cancel),
        SiteId::Douyin => {
            if cred.visitor_only {
                Ok(AccountProfile {
                    site: SiteId::Douyin,
                    user_id: "visitor".into(),
                    display_name: "自定义访客 ttwid".into(),
                    visitor_only: true,
                    verified_at: now_unix(),
                })
            } else {
                verify_douyin_using(&Network, cred, cancel)
            }
        }
    }
}

pub(crate) fn verify_bili_using(
    api: &impl Api,
    cred: &NormalizedCredential,
    cancel: &AtomicBool,
) -> Result<AccountProfile> {
    let ticket = cred.get("SESSDATA").ok_or(AccountError::Malformed)?;
    let expected = cred
        .get("DedeUserID")
        .map(|s| parse_positive_u64(s.as_str()))
        .transpose()?;
    check(cancel)?;
    let reply = api.get(Call::BiliProfile(ticket.as_str()), cancel)?;
    let data = reply.bili_data()?;
    let id = fields::required(&data["mid"]).map_err(|_| AccountError::Malformed)?;
    let name = fields::text(&data["uname"], 64);
    if name.is_empty() || expected.is_some_and(|uid| uid != id) {
        return Err(AccountError::Malformed);
    }
    check(cancel)?;
    Ok(AccountProfile {
        site: SiteId::Bilibili,
        user_id: id.to_string(),
        display_name: name,
        visitor_only: false,
        verified_at: now_unix(),
    })
}

pub(crate) fn verify_douyu_using(
    api: &impl Api,
    cred: &NormalizedCredential,
    cancel: &AtomicBool,
) -> Result<AccountProfile> {
    let expected_uid = cred
        .get("acf_uid")
        .or_else(|| cred.get("m_uid"))
        .ok_or(AccountError::Incomplete)?;
    check(cancel)?;
    // 移动网页登录后可能仍有旧的会员中心 Cookie，主站 JWT 优先走只读关注接口。
    if cred.fields.contains_key("acf_jwt_token")
        && (cred.fields.contains_key("m_uid") || !cred.fields.contains_key("acf_auth"))
    {
        return verify_douyu_follow(api, cred, expected_uid.as_str(), cancel);
    }
    match api.get(Call::DouyuUserInfo(cred.header.as_str()), cancel) {
        Ok(reply) => {
            check_douyu_status(&reply)?;
            if reply.status == 200
                && let Ok(doc) = serde_json::from_slice::<Value>(&reply.raw)
            {
                return parse_douyu_user_info(&doc, expected_uid.as_str(), cred);
            }
            // 回退只读关注列表校验
            verify_douyu_follow(api, cred, expected_uid.as_str(), cancel)
        }
        Err(AccountError::Malformed) => {
            verify_douyu_follow(api, cred, expected_uid.as_str(), cancel)
        }
        Err(err) => Err(err),
    }
}

fn check_douyu_status(reply: &Reply) -> Result<()> {
    match reply.status {
        401 => Err(AccountError::Expired),
        301..=399 => {
            // 只识别官方登录跳转，不跟随重定向，也不把验证页或服务维护当作退出登录。
            let login = reply
                .headers
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| Url::parse(DOUYU_USER_INFO).ok()?.join(value).ok())
                .is_some_and(|url| {
                    matches!(url.host_str(), Some("www.douyu.com" | "passport.douyu.com"))
                        && url.path().trim_end_matches('/') == "/member/login"
                });
            Err(if login {
                AccountError::Expired
            } else {
                AccountError::Forbidden
            })
        }
        403 | 412 => Err(AccountError::Forbidden),
        429 => Err(AccountError::RateLimited),
        408 | 504 => Err(AccountError::Timeout),
        500..=599 => Err(AccountError::Network),
        _ => Ok(()),
    }
}

fn parse_douyu_user_info(
    doc: &Value,
    expected_uid: &str,
    cred: &NormalizedCredential,
) -> Result<AccountProfile> {
    let code = doc
        .get("error")
        .or_else(|| doc.get("code"))
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()));
    match code {
        Some(0) => {
            let data = doc.get("data").unwrap_or(doc);
            if let Some(uid) = data.get("uid").or_else(|| data.get("userId")) {
                let uid = fields::number(uid).ok_or(AccountError::Malformed)?;
                if uid == 0 || uid != parse_positive_u64(expected_uid)? {
                    return Err(AccountError::Expired);
                }
            }
            let name = ["nickname", "uname", "username", "nickName"]
                .into_iter()
                .map(|k| fields::text(&data[k], 64))
                .find(|s| !s.is_empty())
                .unwrap_or_else(|| fallback_douyu_name(cred, expected_uid));
            Ok(AccountProfile {
                site: SiteId::Douyu,
                user_id: expected_uid.to_owned(),
                display_name: name,
                visitor_only: false,
                verified_at: now_unix(),
            })
        }
        Some(-1 | 1001 | 401) => Err(AccountError::Expired),
        Some(-429 | 429) => Err(AccountError::RateLimited),
        Some(_) => Err(AccountError::Forbidden),
        None => Err(AccountError::Malformed),
    }
}

fn verify_douyu_follow(
    api: &impl Api,
    cred: &NormalizedCredential,
    expected_uid: &str,
    cancel: &AtomicBool,
) -> Result<AccountProfile> {
    let reply = api.get(Call::DouyuFollowCheck(cred.header.as_str()), cancel)?;
    check_douyu_status(&reply)?;
    if reply.status != 200 {
        return Err(AccountError::Forbidden);
    }
    let doc: Value = serde_json::from_slice(&reply.raw).map_err(|_| AccountError::Malformed)?;
    parse_douyu_user_info(&doc, expected_uid, cred)
}

pub(crate) fn verify_huya_using(
    api: &impl Api,
    cred: &NormalizedCredential,
    cancel: &AtomicBool,
) -> Result<AccountProfile> {
    let uid = cred.get("yyuid").ok_or(AccountError::Incomplete)?;
    parse_positive_u64(uid.as_str())?;
    check(cancel)?;
    let reply = api.get(
        Call::HuyaSubscribeCheck(cred.header.as_str(), uid.as_str()),
        cancel,
    )?;
    if reply.status == 401 {
        return Err(AccountError::Expired);
    }
    if reply.status == 429 {
        return Err(AccountError::RateLimited);
    }
    if reply.status != 200 {
        return Err(AccountError::Forbidden);
    }
    let doc: Value = serde_json::from_slice(&reply.raw).map_err(|_| AccountError::Malformed)?;
    match doc.get("status").and_then(Value::as_i64) {
        Some(1000 | 200 | 0) => Ok(AccountProfile {
            site: SiteId::Huya,
            user_id: uid.as_str().to_owned(),
            display_name: fallback_huya_name(cred, uid.as_str()),
            visitor_only: false,
            verified_at: now_unix(),
        }),
        Some(1401 | 401) => Err(AccountError::Expired),
        Some(429) => Err(AccountError::RateLimited),
        Some(_) => Err(AccountError::Forbidden),
        None => Err(AccountError::Malformed),
    }
}

pub(crate) fn verify_douyin_using(
    api: &impl Api,
    cred: &NormalizedCredential,
    cancel: &AtomicBool,
) -> Result<AccountProfile> {
    check(cancel)?;
    match api.get(Call::DouyinUserMe(cred.header.as_str()), cancel) {
        Ok(reply) if reply.status == 200 => {
            if let Ok(doc) = serde_json::from_slice::<Value>(&reply.raw) {
                return parse_douyin_user_me(&doc);
            }
            verify_douyin_page_fallback(api, cred, cancel)
        }
        Ok(reply) if reply.status == 401 => Err(AccountError::Expired),
        Ok(reply) if reply.status == 429 => Err(AccountError::RateLimited),
        Ok(_) => verify_douyin_page_fallback(api, cred, cancel),
        Err(AccountError::Cancelled) => Err(AccountError::Cancelled),
        Err(err) if err.is_transient() => Err(err),
        Err(_) => verify_douyin_page_fallback(api, cred, cancel),
    }
}

fn parse_douyin_user_me(doc: &Value) -> Result<AccountProfile> {
    match doc.get("status_code").and_then(Value::as_i64) {
        Some(0) => {
            let data = doc.get("data").ok_or(AccountError::Malformed)?;
            let uid = ["id_str", "sec_uid", "id"]
                .into_iter()
                .find_map(|k| match &data[k] {
                    Value::String(s) if !s.is_empty() && s != "0" => Some(s.clone()),
                    Value::Number(n) if n.as_u64().is_some_and(|v| v > 0) => Some(n.to_string()),
                    _ => None,
                })
                .ok_or(AccountError::Malformed)?;
            let name = fields::text(&data["nickname"], 64);
            let display_name = if name.is_empty() {
                format!("抖音用户 {uid}")
            } else {
                name
            };
            Ok(AccountProfile {
                site: SiteId::Douyin,
                user_id: uid,
                display_name,
                visitor_only: false,
                verified_at: now_unix(),
            })
        }
        Some(20003 | 401 | 8) => Err(AccountError::Expired),
        Some(429) => Err(AccountError::RateLimited),
        Some(_) => Err(AccountError::Forbidden),
        None => Err(AccountError::Malformed),
    }
}

fn verify_douyin_page_fallback(
    api: &impl Api,
    cred: &NormalizedCredential,
    cancel: &AtomicBool,
) -> Result<AccountProfile> {
    let reply = api.get(Call::DouyinLiveHome(cred.header.as_str()), cancel)?;
    if reply.status == 401 {
        return Err(AccountError::Expired);
    }
    if reply.status == 429 {
        return Err(AccountError::RateLimited);
    }
    if reply.status != 200 {
        return Err(AccountError::Forbidden);
    }
    let doc = std::str::from_utf8(&reply.raw).map_err(|_| AccountError::Malformed)?;
    let user = douyin::embedded(doc, "userStore").map_err(|_| AccountError::Forbidden)?;
    let odin = &user["odin"];
    let logged_in = odin["is_login"] == true || fields::number(&odin["is_login"]) == Some(1);
    if !logged_in {
        return Err(AccountError::Expired);
    }
    let uid = odin["user_unique_id"]
        .as_str()
        .filter(|s| !s.is_empty() && *s != "0")
        .or_else(|| {
            user["userInfo"]["id_str"]
                .as_str()
                .filter(|s| !s.is_empty())
        })
        .ok_or(AccountError::Malformed)?
        .to_owned();
    let name = fields::text(&user["userInfo"]["nickname"], 64);
    Ok(AccountProfile {
        site: SiteId::Douyin,
        user_id: uid.clone(),
        display_name: if name.is_empty() {
            format!("抖音用户 {uid}")
        } else {
            name
        },
        visitor_only: false,
        verified_at: now_unix(),
    })
}

pub(crate) fn bili_play(
    cookie: &str,
    params: &[(&str, &str)],
    cancel: &AtomicBool,
) -> Result<JsonReply> {
    let reply = Network.get(Call::BiliPlay(cookie, params), cancel)?;
    if reply.status == 429 {
        return Err(AccountError::RateLimited);
    }
    if matches!(reply.status, 301..=399 | 401 | 403 | 412) {
        return Err(AccountError::Forbidden);
    }
    if reply.status != 200 {
        return Err(AccountError::Network);
    }
    let document = serde_json::from_slice(&reply.raw).map_err(|_| AccountError::Malformed)?;
    Ok(JsonReply { document })
}

pub(crate) struct JsonReply {
    pub(crate) document: Value,
}

// 请求类型决定完整目的地址，不存在“给任意 URL 附 Cookie”的入口。
pub(crate) enum Call<'a> {
    Scan(qr::ScanRequest<'a>),
    BiliGenerate,
    BiliPoll(&'a str),
    BiliProfile(&'a str),
    BiliPlay(&'a str, &'a [(&'a str, &'a str)]),
    DouyuUserInfo(&'a str),
    DouyuFollowCheck(&'a str),
    HuyaSubscribeCheck(&'a str, &'a str),
    DouyinUserMe(&'a str),
    DouyinLiveHome(&'a str),
}

impl Call<'_> {
    pub(crate) fn build(self, client: &Client) -> Result<reqwest::Request> {
        let (req, cookie, ua) = match self {
            Self::Scan(scan) => return scan.build(client),
            Self::BiliGenerate => (client.get(BILI_GENERATE), None, http::USER_AGENT),
            Self::BiliPoll(key) => (
                client.get(BILI_POLL).query(&[("qrcode_key", key)]),
                None,
                http::USER_AGENT,
            ),
            Self::BiliProfile(ticket) => (
                client.get(BILI_PROFILE),
                Some(Zeroizing::new(format!("SESSDATA={ticket}"))),
                http::USER_AGENT,
            ),
            Self::BiliPlay(cookie, params) => (
                client
                    .get(bilibili::PLAY)
                    .query(params)
                    .header(header::REFERER, "https://live.bilibili.com/"),
                Some(Zeroizing::new(cookie.to_owned())),
                http::USER_AGENT,
            ),
            Self::DouyuUserInfo(cookie) => (
                client
                    .get(DOUYU_USER_INFO)
                    .header(header::REFERER, "https://www.douyu.com/"),
                Some(Zeroizing::new(cookie.to_owned())),
                crate::Douyu::WEB_USER_AGENT,
            ),
            Self::DouyuFollowCheck(cookie) => (
                client
                    .get(DOUYU_FOLLOW_CHECK)
                    .query(&[("page", "1"), ("limit", "1")])
                    .header(header::REFERER, "https://www.douyu.com/"),
                Some(Zeroizing::new(cookie.to_owned())),
                crate::Douyu::WEB_USER_AGENT,
            ),
            Self::HuyaSubscribeCheck(cookie, uid) => (
                client
                    .get(HUYA_SUBSCRIBE_CHECK)
                    .query(&[("do", "subscribeList"), ("from", "huya.web"), ("uid", uid)])
                    .header(header::REFERER, "https://www.huya.com/"),
                Some(Zeroizing::new(cookie.to_owned())),
                BROWSER_UA,
            ),
            Self::DouyinUserMe(cookie) => (
                client
                    .get(DOUYIN_USER_ME)
                    .query(&[
                        ("aid", "6383"),
                        ("app_name", "douyin_web"),
                        ("device_platform", "web"),
                    ])
                    .header(header::REFERER, "https://live.douyin.com/"),
                Some(Zeroizing::new(cookie.to_owned())),
                BROWSER_UA,
            ),
            Self::DouyinLiveHome(cookie) => (
                client
                    .get(DOUYIN_LIVE_HOME)
                    .header(header::REFERER, "https://live.douyin.com/"),
                Some(Zeroizing::new(cookie.to_owned())),
                BROWSER_UA,
            ),
        };
        let mut request = req
            .header(header::USER_AGENT, ua)
            .build()
            .map_err(|_| AccountError::Malformed)?;
        if let Some(secret) = cookie {
            let mut value =
                HeaderValue::from_str(secret.as_str()).map_err(|_| AccountError::Malformed)?;
            value.set_sensitive(true);
            request.headers_mut().insert(header::COOKIE, value);
        }
        Ok(request)
    }

    fn expects_bili_json(&self) -> bool {
        matches!(
            self,
            Self::BiliGenerate | Self::BiliPoll(_) | Self::BiliProfile(_)
        )
    }
}

pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) raw: VaultSecret,
    pub(crate) headers: HeaderMap,
}

impl Reply {
    pub(crate) fn bili_data(&self) -> Result<Value> {
        match self.status {
            200 => {}
            301..=399 | 401 | 403 | 412 => return Err(AccountError::Forbidden),
            429 => return Err(AccountError::RateLimited),
            408 | 504 => return Err(AccountError::Timeout),
            _ => return Err(AccountError::Network),
        }
        let doc: Value = serde_json::from_slice(&self.raw).map_err(|_| AccountError::Malformed)?;
        match doc["code"].as_i64() {
            Some(0) => doc.get("data").cloned().ok_or(AccountError::Malformed),
            Some(-101 | -102) => Err(AccountError::Expired),
            Some(-509 | -429) => Err(AccountError::RateLimited),
            Some(_) => Err(AccountError::Forbidden),
            None => Err(AccountError::Malformed),
        }
    }
}

pub(crate) trait Api {
    fn get(&self, call: Call<'_>, cancel: &AtomicBool) -> Result<Reply>;
}

struct Network;

impl Api for Network {
    fn get(&self, call: Call<'_>, cancel: &AtomicBool) -> Result<Reply> {
        check(cancel)?;
        let runtime = Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .map_err(|_| AccountError::Network)?;
        let result = runtime.block_on(cancellable(request(call), cancel));
        runtime.shutdown_background();
        result
    }
}

pub(crate) async fn cancellable<T>(
    work: impl Future<Output = Result<T>>,
    cancel: &AtomicBool,
) -> Result<T> {
    let mut request = pin!(timeout(DEADLINE, work));
    loop {
        check(cancel)?;
        if let Ok(result) = timeout(Duration::from_millis(20), &mut request).await {
            check(cancel)?;
            return result.map_err(|_| AccountError::Timeout)?;
        }
    }
}

pub(crate) fn client() -> Result<Client> {
    Client::builder()
        .https_only(true)
        .http1_only()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .retry(retry::never())
        .referer(false)
        .timeout(DEADLINE)
        .build()
        .map_err(|_| AccountError::Network)
}

fn transport_error(error: reqwest::Error) -> AccountError {
    if error.is_timeout() {
        AccountError::Timeout
    } else {
        AccountError::Network
    }
}

async fn request(call: Call<'_>) -> Result<Reply> {
    let is_bili = call.expects_bili_json();
    let client = client()?;
    let req = call.build(&client)?;
    let mut res = client.execute(req).await.map_err(transport_error)?;
    let status = res.status().as_u16();
    if is_bili && status != 200 {
        return Err(match status {
            301..=399 | 401 | 403 | 412 => AccountError::Forbidden,
            429 => AccountError::RateLimited,
            408 | 504 => AccountError::Timeout,
            _ => AccountError::Network,
        });
    }
    if status == 408 || status == 504 {
        return Err(AccountError::Timeout);
    }
    if matches!(status, 301..=399) {
        return Ok(Reply {
            status,
            raw: Zeroizing::new(Vec::new()),
            headers: std::mem::take(res.headers_mut()),
        });
    }
    if res
        .content_length()
        .is_some_and(|len| len > MAX_BODY as u64)
    {
        return Err(AccountError::Malformed);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(part) = res.chunk().await.map_err(transport_error)? {
        if part.len() > MAX_BODY - bytes.len() {
            return Err(AccountError::Malformed);
        }
        bytes.extend_from_slice(&part);
    }
    Ok(Reply {
        status,
        raw: bytes,
        headers: std::mem::take(res.headers_mut()),
    })
}

// Unused helper suppression kept clean
#[allow(dead_code)]
fn _use_decode_map() {
    let _ = decode_fields_map([]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{cell::RefCell, collections::VecDeque, sync::atomic::Ordering};

    fn json_reply(status: u16, doc: Value) -> Reply {
        Reply {
            status,
            raw: Zeroizing::new(serde_json::to_vec(&doc).unwrap()),
            headers: HeaderMap::new(),
        }
    }

    fn scan(url: &str) -> Result<QrLogin> {
        QrLogin::from_response(json_reply(
            200,
            json!({"code":0,"data":{"url":url,"qrcode_key":"fixture"}}),
        ))
    }

    fn qr() -> QrLogin {
        scan("https://passport.bilibili.com/h5-app/passport/login/scan?qrcode_key=fixture").unwrap()
    }

    fn bili_account(id: u64) -> Reply {
        json_reply(200, json!({"code":0,"data":{"mid":id,"uname":"本地测试"}}))
    }

    fn poll(code: i64) -> Reply {
        json_reply(200, json!({"code":0,"data":{"code":code}}))
    }

    fn bili_success() -> Reply {
        let mut res = poll(0);
        for value in [
            "SESSDATA=fixture%2Fok==; Secure; HttpOnly",
            "DedeUserID=7; Secure",
            "buvid3=test-b3; Secure",
            "bili_jct=ignored; Secure",
        ] {
            res.headers
                .append(header::SET_COOKIE, HeaderValue::from_static(value));
        }
        res
    }

    struct Mock(RefCell<VecDeque<Reply>>);

    impl Mock {
        fn new(replies: impl IntoIterator<Item = Reply>) -> Self {
            Self(RefCell::new(replies.into_iter().collect()))
        }
    }

    impl Api for Mock {
        fn get(&self, _call: Call<'_>, cancel: &AtomicBool) -> Result<Reply> {
            check(cancel)?;
            Ok(self.0.borrow_mut().pop_front().expect("unexpected request"))
        }
    }

    #[test]
    fn bilibili_cookie_normalization_keeps_whitelisted_fields_only() {
        let cred = normalize_cookie(
            SiteId::Bilibili,
            "Cookie: x=unused; SESSDATA=sample%2Fabc==; DedeUserID=42; buvid3=b3; buvid4=b4;",
        )
        .unwrap();
        assert!(!cred.visitor_only);
        assert_eq!(
            cred.get("SESSDATA").as_deref().map(String::as_str),
            Some("sample%2Fabc==")
        );
        assert_eq!(
            cred.get("DedeUserID").as_deref().map(String::as_str),
            Some("42")
        );
        assert_eq!(
            cred.get("buvid3").as_deref().map(String::as_str),
            Some("b3")
        );
        assert!(cred.get("x").is_none());
        assert_eq!(
            normalize_cookie(SiteId::Bilibili, "DedeUserID=42").unwrap_err(),
            AccountError::Incomplete
        );
        assert_eq!(
            normalize_cookie(SiteId::Bilibili, "SESSDATA=a; SESSDATA=b").unwrap_err(),
            AccountError::Malformed
        );
    }

    #[test]
    fn douyu_huya_douyin_cookie_normalization_and_no_echo() {
        // Douyu
        let dy = normalize_cookie(
            SiteId::Douyu,
            "Cookie: acf_uid=42; acf_auth=abc; dy_did=dev1; PHPSESSID=drop",
        )
        .unwrap();
        assert!(dy.get("PHPSESSID").is_none());
        assert_eq!(dy.get("acf_uid").as_deref().map(String::as_str), Some("42"));
        let err = normalize_cookie(SiteId::Douyu, "acf_auth=secret-token").unwrap_err();
        assert_eq!(err, AccountError::Incomplete);
        assert!(!err.to_string().contains("secret-token"));

        // Huya
        let hy = normalize_cookie(
            SiteId::Huya,
            "yyuid=12345; udb_passdata=pass; udb_n=5rWL6K%2BV; other=ignored",
        )
        .unwrap();
        assert!(hy.get("other").is_none());
        assert_eq!(fallback_huya_name(&hy, "12345"), "测试");
        assert_eq!(
            normalize_cookie(SiteId::Huya, "yyuid=12345").unwrap_err(),
            AccountError::Incomplete
        );
        assert!(normalize_cookie(SiteId::Huya, "yyuid=12345; udb_biztoken=tok").is_ok());

        // Douyin full login and legacy visitor ttwid
        let d = normalize_cookie(
            SiteId::Douyin,
            "sessionid=sess123; ttwid=tt1; unrelated=drop",
        )
        .unwrap();
        assert!(!d.visitor_only);
        assert!(d.get("unrelated").is_none());
        assert!(validate_cookie_fields(
            SiteId::Douyin,
            "sessionid=s; ttwid=t"
        ));
        assert!(!validate_cookie_fields(
            SiteId::Douyin,
            "ttwid=only-visitor"
        ));

        let v = normalize_cookie(SiteId::Douyin, "ttwid=1%7Csample").unwrap();
        assert!(v.visitor_only);
        assert_eq!(
            v.get("ttwid").as_deref().map(String::as_str),
            Some("1%7Csample")
        );
        assert!(
            normalize_cookie(SiteId::Douyin, "1%7Csample")
                .unwrap()
                .visitor_only
        );
        assert!(normalize_cookie(SiteId::Douyin, "ttwid=a=b").is_err());
    }

    #[test]
    fn bilibili_qr_and_verify_flow() {
        let api = Mock::new([poll(86101), poll(86090), bili_success(), bili_account(7)]);
        let cancel = AtomicBool::new(false);
        let qr = qr();
        assert!(!format!("{qr:?}").contains("fixture"));
        assert!(matches!(
            qr.poll_using(&api, &cancel),
            Ok(LoginPoll::Waiting)
        ));
        assert!(matches!(
            qr.poll_using(&api, &cancel),
            Ok(LoginPoll::Scanned)
        ));
        let LoginPoll::Confirmed(session) = qr.poll_using(&api, &cancel).unwrap() else {
            panic!("expected confirmed");
        };
        assert_eq!(session.name(), "本地测试");
        assert_eq!(session.user_id(), 7);
        assert_eq!(
            session.field("buvid3").as_deref().map(String::as_str),
            Some("test-b3")
        );
        assert!(matches!(
            qr.poll_using(&api, &cancel),
            Ok(LoginPoll::Expired)
        ));
    }

    #[test]
    fn douyu_qr_requires_callback_and_verified_identity() {
        const URL: &str = "https://m.douyu.com/topic/scan-login-middle-page?scan_code=fixture";
        let cancel = AtomicBool::new(false);
        let mut callback = json_reply(200, json!({}));
        for cookie in [
            "acf_uid=42; Secure",
            "acf_auth=fixture; HttpOnly",
            "temporary=drop",
        ] {
            callback
                .headers
                .append(header::SET_COOKIE, HeaderValue::from_static(cookie));
        }
        let api = Mock::new([
            json_reply(200, json!({"error":0,"data":{"code":"fixture","url":URL}})),
            json_reply(200, json!({"error":-2})),
            json_reply(200, json!({"error":1})),
            json_reply(
                200,
                json!({"error":0,"data":{"url":"https://www.douyu.com/api/passport/login?code=fixture"}}),
            ),
            callback,
            json_reply(200, json!({"error":0,"data":{"uid":42}})),
        ]);
        let qr = QrLogin::begin_using(SiteId::Douyu, &api, &cancel).unwrap();
        assert_eq!(qr.qr_url(), URL);
        assert!(matches!(
            qr.poll_using(&api, &cancel),
            Ok(LoginPoll::Waiting)
        ));
        assert!(matches!(
            qr.poll_using(&api, &cancel),
            Ok(LoginPoll::Scanned)
        ));
        let LoginPoll::Confirmed(session) = qr.poll_using(&api, &cancel).unwrap() else {
            panic!("expected confirmation");
        };
        assert_eq!(session.site(), SiteId::Douyu);
        assert_eq!(session.user_id_str(), "42");
        assert!(session.field("temporary").is_none());
        assert!(matches!(
            qr.poll_using(&api, &cancel),
            Ok(LoginPoll::Expired)
        ));
        assert!(api.0.borrow().is_empty());
    }

    fn huya_code() -> Reply {
        let mut reply = json_reply(200, json!({"returnCode":"0","data":{"qrId":"fixture"}}));
        reply.headers.append(
            header::SET_COOKIE,
            HeaderValue::from_static("web_qrlogin_confirm_id=synthetic; Path=/; Secure; HttpOnly"),
        );
        reply
    }

    fn huya_stage(stage: i64) -> Reply {
        json_reply(200, json!({"returnCode":0,"data":{"stage":stage}}))
    }

    #[test]
    fn huya_qr_uses_transient_binding_and_verifies_before_confirmation() {
        let cancel = AtomicBool::new(false);
        let mut confirmed = huya_stage(2);
        for cookie in ["yyuid=42; Secure", "udb_biztoken=fixture; HttpOnly"] {
            confirmed
                .headers
                .append(header::SET_COOKIE, HeaderValue::from_static(cookie));
        }
        let api = Mock::new([
            huya_code(),
            huya_stage(0),
            huya_stage(1),
            confirmed,
            json_reply(200, json!({"status":1000})),
        ]);
        let qr = QrLogin::begin_using(SiteId::Huya, &api, &cancel).unwrap();
        assert_eq!(
            qr.qr_url(),
            "https://aq.huya.com/r/confirm.html?k=fixture&id"
        );
        assert!(!format!("{qr:?}").contains("fixture"));
        assert!(matches!(
            qr.poll_using(&api, &cancel),
            Ok(LoginPoll::Waiting)
        ));
        assert!(matches!(
            qr.poll_using(&api, &cancel),
            Ok(LoginPoll::Scanned)
        ));
        let LoginPoll::Confirmed(session) = qr.poll_using(&api, &cancel).unwrap() else {
            panic!("expected confirmation");
        };
        assert_eq!(session.site(), SiteId::Huya);
        assert_eq!(session.user_id_str(), "42");
        assert!(session.field("web_qrlogin_confirm_id").is_none());
        assert!(matches!(
            qr.poll_using(&api, &cancel),
            Ok(LoginPoll::Expired)
        ));
        assert!(api.0.borrow().is_empty());
    }

    #[test]
    fn qr_rejects_invalid_destinations_incomplete_sessions_and_reuse() {
        let cancel = AtomicBool::new(false);
        let api = Mock::new([
            json_reply(
                200,
                json!({"error":0,"data":{"code":"fixture","url":"https://example.invalid/"}}),
            ),
            json_reply(
                200,
                json!({"returnCode":0,"data":{"qrId":"missingBinding"}}),
            ),
            huya_code(),
            huya_stage(2),
            huya_code(),
            huya_stage(6),
            huya_code(),
            huya_stage(7),
            json_reply(429, json!({})),
        ]);
        for site in [SiteId::Douyu, SiteId::Huya] {
            assert_eq!(
                QrLogin::begin_using(site, &api, &cancel).unwrap_err(),
                AccountError::Malformed
            );
        }
        let begin = || QrLogin::begin_using(SiteId::Huya, &api, &cancel).unwrap();
        let missing = begin();
        assert!(matches!(
            missing.poll_using(&api, &cancel),
            Err(AccountError::Incomplete)
        ));
        assert!(matches!(
            missing.poll_using(&api, &cancel),
            Ok(LoginPoll::Expired)
        ));
        let expired = begin();
        assert!(matches!(
            expired.poll_using(&api, &cancel),
            Ok(LoginPoll::Expired)
        ));
        assert!(matches!(
            expired.poll_using(&api, &cancel),
            Ok(LoginPoll::Expired)
        ));
        assert!(matches!(
            begin().poll_using(&api, &cancel),
            Err(AccountError::Cancelled)
        ));
        assert_eq!(
            QrLogin::begin_using(SiteId::Douyu, &api, &cancel).unwrap_err(),
            AccountError::RateLimited
        );
        cancel.store(true, Ordering::Release);
        for site in SiteId::ALL {
            assert_eq!(
                QrLogin::begin_using(site, &api, &cancel).unwrap_err(),
                AccountError::Cancelled
            );
        }
    }

    #[test]
    fn qr_requests_are_isolated_to_official_endpoints() {
        use qr::ScanRequest;
        let client = client().unwrap();
        for target in [
            "http://www.douyu.com/api/passport/login?code=fixture",
            "https://www.douyu.com.evil.example/api/passport/login?code=fixture",
            "https://www.douyu.com/logout?code=fixture",
            "https://www.douyu.com/api/passport/login?callback=other",
            "https://user@www.douyu.com/api/passport/login?code=fixture",
            "https://www.douyu.com:8080/api/passport/login?code=fixture",
        ] {
            assert!(ScanRequest::DouyuConfirm(target).build(&client).is_err());
        }
        for request in [
            ScanRequest::DouyuGenerate,
            ScanRequest::DouyuPoll("fixture"),
            ScanRequest::DouyuConfirm("https://www.douyu.com/api/passport/login?code=fixture"),
            ScanRequest::Huya {
                session: 1,
                poll: None,
            },
        ] {
            let request = request.build(&client).unwrap();
            assert!(!request.headers().contains_key(header::COOKIE));
            assert_eq!(request.url().scheme(), "https");
        }
        let poll = ScanRequest::Huya {
            session: 1,
            poll: Some(("fixture", "web_qrlogin_confirm_id=synthetic")),
        }
        .build(&client)
        .unwrap();
        assert_eq!(
            poll.url().as_str(),
            "https://udblgn.huya.com/qrLgn/tryQrLogin"
        );
        assert!(poll.headers()[header::COOKIE].is_sensitive());
        assert!(!format!("{poll:?}").contains("synthetic"));
    }

    #[test]
    fn douyu_huya_douyin_verify_responses() {
        let cancel = AtomicBool::new(false);
        // Douyu success + fallback + expired
        let dy_cred = normalize_cookie(SiteId::Douyu, "acf_uid=42; acf_auth=x").unwrap();
        let dy_ok = Mock::new([json_reply(
            200,
            json!({"error": 0, "data": {"uid": 42, "nickname": "斗鱼测试"}}),
        )]);
        assert_eq!(
            verify_douyu_using(&dy_ok, &dy_cred, &cancel)
                .unwrap()
                .display_name,
            "斗鱼测试"
        );
        let mut login = json_reply(302, Value::Null);
        login
            .headers
            .insert(header::LOCATION, HeaderValue::from_static("/member/login"));
        let dy_exp = Mock::new([login]);
        assert_eq!(
            verify_douyu_using(&dy_exp, &dy_cred, &cancel).unwrap_err(),
            AccountError::Expired
        );
        let dy_fb = Mock::new([
            json_reply(404, json!({})),
            json_reply(200, json!({"error": 0, "data": {"list": []}})),
        ]);
        assert_eq!(
            verify_douyu_using(&dy_fb, &dy_cred, &cancel)
                .unwrap()
                .user_id,
            "42"
        );

        // Huya success + expired
        let hy_cred = normalize_cookie(SiteId::Huya, "yyuid=100; udb_passdata=p").unwrap();
        let hy_ok = Mock::new([json_reply(200, json!({"status": 1000, "data": {}}))]);
        assert_eq!(
            verify_huya_using(&hy_ok, &hy_cred, &cancel)
                .unwrap()
                .user_id,
            "100"
        );
        let hy_exp = Mock::new([json_reply(
            200,
            json!({"status": 1401, "message": "未登录"}),
        )]);
        assert_eq!(
            verify_huya_using(&hy_exp, &hy_cred, &cancel).unwrap_err(),
            AccountError::Expired
        );

        // Douyin success + expired + page fallback
        let d_cred = normalize_cookie(SiteId::Douyin, "sessionid=s; ttwid=t").unwrap();
        let d_ok = Mock::new([json_reply(
            200,
            json!({"status_code": 0, "data": {"id_str": "88", "nickname": "抖音测试"}}),
        )]);
        assert_eq!(
            verify_douyin_using(&d_ok, &d_cred, &cancel)
                .unwrap()
                .display_name,
            "抖音测试"
        );
        let d_exp = Mock::new([json_reply(200, json!({"status_code": 20003, "data": {}}))]);
        assert_eq!(
            verify_douyin_using(&d_exp, &d_cred, &cancel).unwrap_err(),
            AccountError::Expired
        );
    }

    #[test]
    fn douyu_mobile_login_keeps_device_and_session_across_restore() {
        struct MobileApi;
        impl Api for MobileApi {
            fn get(&self, call: Call<'_>, cancel: &AtomicBool) -> Result<Reply> {
                check(cancel)?;
                let Call::DouyuFollowCheck(cookie) = call else {
                    panic!("移动登录应使用只读关注接口");
                };
                assert!(cookie.contains("acf_jwt_token=a.b.c") && cookie.contains("m_uid=42"));
                Ok(json_reply(200, json!({"code":0,"data":{"list":[]}})))
            }
        }
        let site = SiteId::Douyu;
        let cancel = AtomicBool::new(false);
        let raw = "dy_did=web; m_did=phone; dy_did=web; dy_accounts_main=1; m_uid=42; \
                   m_nickname=mobile; m_ct=1; m_ltkid=2; m_biz=3; m_stk=fixture; \
                   m_icon=ignored; acf_jwt_token=a.b.c; acf_dmjwt_token=d.e.f";
        let cred = normalize_cookie(site, raw).unwrap();
        assert!(cred.get("m_icon").is_none());
        assert_eq!(cred.header.matches("dy_did=").count(), 1);
        let profile = verify_douyu_using(&MobileApi, &cred, &cancel).unwrap();
        assert_eq!(profile.display_name, "mobile");
        assert_eq!(profile.user_id, "42");
        let session = AccountSession::new(site, profile, cred);
        let saved = session.serialize_secret().unwrap();
        let stored = super::super::decode_stored_secret(site, &saved).unwrap();
        assert!(stored.header.as_str() == session.sync_cookie().unwrap().as_str());
        for name in ["m_uid", "m_did", "dy_did", "m_stk", "acf_jwt_token"] {
            assert!(stored.get(name).is_some());
        }
        let expired = Mock::new([json_reply(200, json!({"error":-1}))]);
        assert_eq!(
            verify_douyu_using(&expired, &stored, &cancel),
            Err(AccountError::Expired)
        );
        for invalid in [
            "m_uid=42; acf_dmjwt_token=a.b.c",
            "m_uid=42; m_stk=fixture",
            "m_uid=42; acf_jwt_token=a.b…c.d",
            "m_uid=42; acf_uid=43; acf_jwt_token=a.b.c",
            "m_uid=42; acf_jwt_token=a.b.c; dy_did=web; dy_did=other",
            "acf_jwt_token=a.b.c",
        ] {
            assert!(!validate_cookie_fields(site, invalid));
        }
    }

    #[test]
    fn douyu_web_login_and_playback_use_the_same_origin_and_browser() {
        let spec = web_login_spec(SiteId::Douyu);
        assert_eq!(
            spec.cookie_urls,
            ["https://www.douyu.com/", "https://m.douyu.com/"]
        );
        assert!(!spec.has_required_cookies("acf_uid=0; acf_auth=incomplete"));
        let client = client().unwrap();
        for call in [
            Call::DouyuUserInfo("fixture"),
            Call::DouyuFollowCheck("fixture"),
        ] {
            let req = call.build(&client).unwrap();
            assert_eq!(req.url().host_str(), Some("www.douyu.com"));
            assert_eq!(
                req.headers()[header::USER_AGENT],
                crate::Douyu::WEB_USER_AGENT
            );
            assert!(req.headers()[header::COOKIE].is_sensitive());
        }
    }

    #[test]
    fn douyu_unavailable_or_restricted_verification_is_not_expiry() {
        let cancel = AtomicBool::new(false);
        let cred = normalize_cookie(SiteId::Douyu, "acf_uid=42; acf_auth=x").unwrap();
        for (status, reason) in [
            (302, AccountError::Forbidden),
            (403, AccountError::Forbidden),
            (429, AccountError::RateLimited),
            (503, AccountError::Network),
            (401, AccountError::Expired),
        ] {
            for fallback in [false, true] {
                let mut replies = vec![];
                if fallback {
                    replies.push(json_reply(404, Value::Null));
                }
                let mut reply = json_reply(status, Value::Null);
                reply
                    .headers
                    .insert(header::LOCATION, HeaderValue::from_static("/verify"));
                replies.push(reply);
                assert_eq!(
                    verify_douyu_using(&Mock::new(replies), &cred, &cancel),
                    Err(reason)
                );
            }
        }
        for uid in [0, 43] {
            let other = Mock::new([json_reply(200, json!({"error":0,"data":{"uid":uid}}))]);
            assert_eq!(
                verify_douyu_using(&other, &cred, &cancel),
                Err(AccountError::Expired)
            );
        }
    }

    #[test]
    fn web_login_spec_host_allowlist() {
        for site in SiteId::ALL {
            let spec = web_login_spec(site);
            assert_eq!(spec.native_qr, site.supports_native_qr());
            if site != SiteId::Bilibili {
                let ua = spec.user_agent.unwrap();
                assert!(!ua.contains("Mobile") && !ua.contains("Android"));
            }
            if site == SiteId::Douyin {
                assert_eq!(spec.qr_login_url, "https://creator.douyin.com/");
            }
            assert!(spec.allows_host(spec.allowed_hosts[0]));
            assert!(!spec.allows_host("evil.example"));
            assert!(!spec.allows_host(&format!("{}.evil.example", spec.allowed_hosts[0])));
        }
    }

    #[test]
    fn build_only_no_redirects_or_cross_origin_cookies() {
        let client = client().unwrap();
        for call in [Call::BiliGenerate, Call::BiliPoll("fixture")] {
            let request = call.build(&client).unwrap();
            assert!(!request.headers().contains_key(header::COOKIE));
            assert_eq!(request.url().host_str(), Some("passport.bilibili.com"));
        }
        let req = Call::BiliProfile("fixture").build(&client).unwrap();
        assert!(req.headers()[header::COOKIE].is_sensitive());
        assert!(!format!("{req:?}").contains("fixture"));
    }

    #[test]
    fn cancellation_interrupts_pending_io() {
        let cancel = AtomicBool::new(false);
        let work = async {
            cancel.store(true, Ordering::Release);
            std::future::pending::<Result<()>>().await
        };
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        assert_eq!(
            runtime.block_on(cancellable(work, &cancel)),
            Err(AccountError::Cancelled)
        );
    }
}
