//! 用户主动发起的 WebDAV 列表和 Flutter 备份传输。阻塞入口应在后台执行。
//! 上传必须消费该地址刚预览过的版本；取消或网络故障后不要自动重放 PUT。
use crate::backup::{Backup, MAX_ARCHIVE};
use reqwest::{
    Client, RequestBuilder, Response,
    header::{self, HeaderMap, HeaderValue},
    redirect, retry,
};
use serde_json::value::RawValue;
use simple_live_exchange::{
    List, MISSING_ROOM_TEXT, decode_keywords, decode_room_row, export_photo, valid_room_item,
};
use std::{
    fmt,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::{runtime::Builder, time::timeout};
use url::Url;
use zeroize::Zeroizing;

const LIMIT: usize = 8 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(8);

/// 错误不含请求地址、账号、凭据、JSON、ETag 或服务端响应文本。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidAddress,
    Credential,
    Unauthorized,
    Redirect,
    Conflict,
    NoStrongEtag,
    TooLarge,
    InvalidJson,
    InvalidArchive,
    Cancelled,
    Timeout,
    Network,
    Server,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidAddress => "请填写 HTTPS 文件地址，不含账号、查询参数或片段",
            #[cfg(target_os = "macos")]
            Self::Credential => "请检查钥匙串访问权限和账号，确保此服务只有一个匹配的密码项",
            #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
            Self::Credential => {
                "请检查 Secret Service、解锁默认密钥环，并确保此服务只有一个匹配的密码项且账号未变"
            }
            #[cfg(windows)]
            Self::Credential => "未找到可用的 Windows 普通凭据，或预览后账号已改变",
            #[cfg(any(
                target_env = "ohos",
                not(any(windows, target_os = "macos", target_os = "linux"))
            ))]
            Self::Credential => "请检查本次填写的 WebDAV 用户名和密码",
            Self::Unauthorized => "服务拒绝访问，请检查账号和授权",
            Self::Redirect => "同步不接受重定向，请填写最终文件地址",
            Self::Conflict => "远端文件已改变或写入受限，请重新预览后确认",
            Self::NoStrongEtag => "服务未提供强 ETag，只能下载",
            Self::TooLarge => "同步文件超过大小限制（列表 8 MiB，备份 32 MiB）",
            Self::InvalidArchive => "不是有效的 Simple Live ZIP 备份",
            Self::InvalidJson => "同步文件不是有效的 UTF-8 JSON",
            Self::Cancelled => "同步已取消。如已发送上传请求，请重新预览确认结果",
            Self::Timeout => "同步超时，请重新预览确认结果",
            Self::Network => "同步连接失败，请检查网络与证书后重新预览",
            Self::Server => "服务未确认同步结果，请重新预览",
        })
    }
}

impl std::error::Error for Error {}

fn endpoint(input: &str) -> Result<Url, Error> {
    let (scheme, rest) = input.split_once("://").ok_or(Error::InvalidAddress)?;
    let authority = rest.split('/').next().unwrap_or_default();
    // URL 解析可能归一化多余的斜杠、空用户名及控制字符，先检查原始形式。
    if input.len() > 4096
        || input.chars().any(|c| c.is_control() || c.is_whitespace())
        || input.contains(['\\', '?', '#'])
        || !scheme.eq_ignore_ascii_case("https")
        || authority.is_empty()
        || authority.contains('@')
    {
        return Err(Error::InvalidAddress);
    }
    let url = Url::parse(input).map_err(|_| Error::InvalidAddress)?;
    if url.scheme() != "https"
        || !url.has_host()
        || url.port() == Some(0)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path().ends_with('/')
    {
        return Err(Error::InvalidAddress);
    }
    Ok(url)
}

/// Flutter 将 WebDAV 地址视为根目录，在其下读写 simple_live_app/backup.zip。
/// 同时允许指定完整的 ZIP 路径或旧版客户端的单列表 JSON 文件。
pub fn address(input: &str) -> Result<String, Error> {
    let raw = input.trim();
    let lower = raw.to_ascii_lowercase();
    if lower.ends_with(".zip") || lower.ends_with(".json") {
        return endpoint(raw).map(Into::into);
    }
    let root = raw.trim_end_matches('/');
    let suffix = if root.ends_with("/simple_live_app") {
        "/backup.zip"
    } else {
        "/simple_live_app/backup.zip"
    };
    let url = endpoint(&format!("{root}{suffix}"))?;
    if url.path() == "/"
        || raw
            .split_once("://")
            .is_none_or(|(_, rest)| rest.is_empty() || rest.starts_with('/'))
    {
        return Err(Error::InvalidAddress);
    }
    Ok(url.into())
}

fn archive(url: &Url) -> bool {
    url.path().to_ascii_lowercase().ends_with(".zip")
}

fn target(url: &Url) -> String {
    format!(
        "simple_live_desktop/WebDAV/{}",
        url.origin().ascii_serialization()
    )
}

/// 返回系统凭据目标（macOS 钥匙串和 Linux Secret Service 中的服务名称），不读取凭据。
pub fn credential_target(url: &str) -> Result<String, Error> {
    Ok(target(&endpoint(url)?))
}

#[derive(Clone)]
struct Credentials {
    user: Zeroizing<String>,
    password: Zeroizing<String>,
}

// Windows“添加普通凭据”的密码为 UTF-16LE，有些写入方会在末尾保留一个 NUL。
#[cfg(any(windows, test))]
fn decode_password(blob: &[u8]) -> Result<Zeroizing<String>, Error> {
    if !blob.len().is_multiple_of(2) {
        return Err(Error::Credential);
    }
    let bytes = blob.strip_suffix(&[0, 0]).unwrap_or(blob);
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_le_bytes);
    let mut password = Zeroizing::new(String::with_capacity(bytes.len() * 2));
    for ch in char::decode_utf16(units) {
        let ch = ch.map_err(|_| Error::Credential)?;
        if ch.is_control() {
            return Err(Error::Credential);
        }
        password.push(ch);
    }
    if password.is_empty() {
        return Err(Error::Credential);
    }
    Ok(password)
}

#[cfg(all(windows, not(test)))]
fn credentials(url: &Url) -> Result<Credentials, Error> {
    use keyring::{credential::CredentialApi, windows::WinCredential};
    let name = target(url);
    let item = WinCredential::new_with_target(Some(&name), "simple_live_desktop", "WebDAV")
        .map_err(|_| Error::Credential)?;
    // WinCredential 构造参数中的用户只是元数据，实际账号来自该目标的 Windows UserName。
    let read_user = || {
        item.get_credential()
            .map(|entry| Zeroizing::new(entry.username))
            .map_err(|_| Error::Credential)
    };
    let user = read_user()?;
    if user.is_empty() || user.contains(':') || user.chars().any(char::is_control) {
        return Err(Error::Credential);
    }
    let blob = Zeroizing::new(item.get_secret().map_err(|_| Error::Credential)?);
    if user != read_user()? {
        return Err(Error::Credential);
    }
    Ok(Credentials {
        user,
        password: decode_password(&blob)?,
    })
}

// 钥匙串中每个 HTTPS 来源对应一个通用密码项，账户栏填写 WebDAV 用户名。
// 只查询该服务的属性，不读取其他服务。匹配到多个账户时不猜测或轮流尝试。
#[cfg(all(target_os = "macos", not(test)))]
fn credentials(url: &Url) -> Result<Credentials, Error> {
    use security_framework::{
        item::{ItemClass, ItemSearchOptions, Limit},
        passwords::{PasswordOptions, generic_password},
    };
    let service = target(url);
    let entries = ItemSearchOptions::new()
        .class(ItemClass::generic_password())
        .service(&service)
        .load_attributes(true)
        .limit(Limit::All)
        .search()
        .map_err(|_| Error::Credential)?;
    let [entry] = entries.as_slice() else {
        return Err(Error::Credential);
    };
    let attrs = entry.simplify_dict().ok_or(Error::Credential)?;
    keychain_entry(&service, attrs, |account| {
        generic_password(PasswordOptions::new_generic_password(&service, account))
            .map_err(|_| Error::Credential)
    })
}

#[cfg(any(target_os = "macos", test))]
fn keychain_entry(
    service: &str,
    mut attrs: std::collections::HashMap<String, String>,
    read: impl FnOnce(&str) -> Result<Vec<u8>, Error>,
) -> Result<Credentials, Error> {
    let user = checked_user(service, attrs.remove("svce"), attrs.remove("acct"))?;
    let blob = Zeroizing::new(read(&user)?);
    utf8_credentials(user, &blob)
}

#[cfg(any(
    target_os = "macos",
    all(target_os = "linux", not(target_env = "ohos")),
    test
))]
fn checked_user(
    service: &str,
    actual: Option<String>,
    account: Option<String>,
) -> Result<Zeroizing<String>, Error> {
    let user = Zeroizing::new(account.ok_or(Error::Credential)?);
    if actual.as_deref() != Some(service)
        || user.is_empty()
        || user.contains(':')
        || user.chars().any(char::is_control)
    {
        return Err(Error::Credential);
    }
    Ok(user)
}

fn utf8_credentials(user: Zeroizing<String>, blob: &[u8]) -> Result<Credentials, Error> {
    let password = std::str::from_utf8(blob).map_err(|_| Error::Credential)?;
    if password.is_empty() || password.chars().any(char::is_control) {
        return Err(Error::Credential);
    }
    Ok(Credentials {
        user,
        password: Zeroizing::new(password.to_owned()),
    })
}

#[cfg(any(all(target_os = "linux", not(target_env = "ohos")), test))]
fn secret_service_user(
    service: &str,
    mut attrs: std::collections::HashMap<String, String>,
) -> Result<Zeroizing<String>, Error> {
    checked_user(service, attrs.remove("service"), attrs.remove("username"))
}

#[cfg(all(target_os = "linux", not(target_env = "ohos"), not(test)))]
use secret_service_credentials as credentials;

// 仅查询默认密钥环中当前 HTTPS 来源的唯一项，不在读取时创建或解锁密钥环。
#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
fn secret_service_credentials(url: &Url) -> Result<Credentials, Error> {
    use oo7::dbus::Service;
    let service = target(url);
    let denied = |_| Error::Credential;
    let read = async {
        let bus = Service::encrypted().await.map_err(denied)?;
        let ring = bus
            .with_alias(Service::DEFAULT_COLLECTION)
            .await
            .map_err(denied)?
            .ok_or(Error::Credential)?;
        if ring.is_locked().await.map_err(denied)? {
            return Err(Error::Credential);
        }
        let items = ring
            .search_items(&[("service", service.as_str())])
            .await
            .map_err(denied)?;
        let [item] = items.as_slice() else {
            return Err(Error::Credential);
        };
        let user = secret_service_user(&service, item.attributes().await.map_err(denied)?)?;
        let secret = item.secret().await.map_err(denied)?;
        if user != secret_service_user(&service, item.attributes().await.map_err(denied)?)? {
            return Err(Error::Credential);
        }
        utf8_credentials(user, secret.as_bytes())
    };
    smol::block_on(smol::future::or(read, async {
        smol::Timer::after(DEADLINE).await;
        Err(Error::Credential)
    }))
}

#[cfg(any(
    not(any(windows, target_os = "macos", target_os = "linux")),
    target_env = "ohos",
    test
))]
fn credentials(_: &Url) -> Result<Credentials, Error> {
    Err(Error::Credential)
}

enum Condition {
    Create,
    Replace(HeaderValue),
    ReadOnly,
}

fn condition(headers: &HeaderMap) -> Condition {
    let mut tags = headers.get_all(header::ETAG).iter();
    let Some(tag) = tags.next() else {
        return Condition::ReadOnly;
    };
    let bytes = tag.as_bytes();
    // 只接受单个强实体标签。弱标签、* 和标签列表都不能作为覆盖条件。
    if tags.next().is_some()
        || bytes.len() < 2
        || !bytes.starts_with(b"\"")
        || !bytes.ends_with(b"\"")
        || !bytes[1..bytes.len() - 1]
            .iter()
            .all(|&b| matches!(b, 0x21 | 0x23..=0x7e | 0x80..=0xff))
    {
        return Condition::ReadOnly;
    }
    let mut value = tag.clone();
    value.set_sensitive(true);
    Condition::Replace(value)
}

/// 只在本次预览到确认之间持有地址、账号标识和远端版本，不持有密码。
/// 业务层还需验证 JSON 结构并向用户展示差异。放弃同步时直接丢弃本对象。
pub struct Preview {
    url: Url,
    archive: bool,
    account: Option<Zeroizing<String>>,
    body: Option<Vec<u8>>,
    condition: Condition,
}

impl fmt::Debug for Preview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Preview([redacted])")
    }
}

fn check(cancel: &AtomicBool) -> Result<(), Error> {
    if cancel.load(Ordering::Acquire) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

fn network(err: reqwest::Error) -> Error {
    if err.is_timeout() {
        Error::Timeout
    } else {
        Error::Network
    }
}

fn status(code: u16) -> Error {
    match code {
        300..=399 => Error::Redirect,
        401 | 403 | 407 => Error::Unauthorized,
        408 | 504 => Error::Timeout,
        409 | 412 | 423 | 428 => Error::Conflict,
        413 => Error::TooLarge,
        _ => Error::Server,
    }
}

fn validate(body: &[u8]) -> Result<(), Error> {
    if body.len() > LIMIT {
        return Err(Error::TooLarge);
    }
    // 仅检查单一 JSON 值，不为任意远端数组构建第二份 DOM。
    serde_json::from_slice::<&RawValue>(body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(body))
        .map(|_| ())
        .map_err(|_| Error::InvalidJson)
}

/// 导入允许逐条跳过，整份替换则要求每行均符合所选 UWP 列表的字段约定。
/// 返回 None 时只允许预览与追加，不以“零条新增”等同于远端空文件。
pub fn list_len(data: &[u8], list: List) -> Option<usize> {
    if list == List::Keywords {
        return decode_keywords(data).map(|v| v.words.len() + v.duplicates);
    }
    visit_rooms(data, list, |_| Some(()))
}

/// 只对通过校验的记录副本补齐旧 Flutter 必需的字符串。保留预览原文和显式空串。
pub fn export_rooms(data: &[u8], list: List) -> Option<Vec<u8>> {
    let mut out = vec![b'['];
    visit_rooms(data, list, |mut row| {
        let face = row["face"].as_str();
        let path = export_photo(face);
        if Some(path) != face {
            row["face"] = path.into();
        }
        if row["userName"].is_null() {
            row["userName"] = MISSING_ROOM_TEXT.into();
        }
        if out.len() > 1 {
            out.push(b',');
        }
        serde_json::to_writer(&mut out, &row).ok()?;
        (out.len() < LIMIT).then_some(())
    })?;
    out.push(b']');
    Some(out)
}

fn visit_rooms(
    data: &[u8],
    list: List,
    mut visit: impl FnMut(serde_json::Value) -> Option<()>,
) -> Option<usize> {
    if list == List::Keywords || data.len() > LIMIT {
        return None;
    }
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let mut rest = data
        .trim_ascii()
        .strip_prefix(b"[")?
        .strip_suffix(b"]")?
        .trim_ascii();
    let mut count = 0;
    // 一次只解码一行，避免不可信数组在检查 5 万行上限前展开成整棵 JSON 树。
    while !rest.is_empty() {
        if count == 50_000 {
            return None;
        }
        if count > 0 {
            rest = rest.strip_prefix(b",")?.trim_ascii_start();
        }
        let raw = serde_json::Deserializer::from_slice(rest)
            .into_iter::<&RawValue>()
            .next()?
            .ok()?
            .get();
        let row = decode_room_row(raw)?;
        if !valid_room_item(&row, list) {
            return None;
        }
        visit(row)?;
        count += 1;
        rest = rest[raw.len()..].trim_ascii_start();
    }
    Some(count)
}

fn client(url: &Url) -> Result<Client, Error> {
    // 单元测试仅允许私有测试辅助函数连接本机模拟端点。公开入口始终要求 HTTPS。
    if cfg!(test) && url.host_str() != Some("127.0.0.1") {
        return Err(Error::InvalidAddress);
    }
    Client::builder()
        .https_only(!cfg!(test))
        .no_proxy()
        .redirect(redirect::Policy::none())
        .retry(retry::never())
        .http1_only()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .timeout(DEADLINE)
        .user_agent("simple_live_desktop/WebDAV")
        .build()
        .map_err(network)
}

fn authorize(request: RequestBuilder, auth: Option<&Credentials>) -> RequestBuilder {
    let request = request.header(header::CACHE_CONTROL, "no-cache, no-store");
    match auth {
        Some(item) => request.basic_auth(item.user.as_str(), Some(item.password.as_str())),
        None => request,
    }
}

fn run<T>(
    cancel: &AtomicBool,
    operation: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    check(cancel)?;
    let runtime = Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .map_err(|_| Error::Network)?;
    let result = runtime.block_on(async {
        let mut pending = std::pin::pin!(operation);
        loop {
            check(cancel)?;
            if let Ok(done) = timeout(Duration::from_millis(20), &mut pending).await {
                return done;
            }
        }
    });
    // 不让系统 DNS 的阻塞调用延长取消等待。已发送的 PUT 可能已被服务器接受。
    runtime.shutdown_background();
    result
}

async fn read_body(
    mut response: Response,
    cancel: &AtomicBool,
    is_zip: bool,
) -> Result<Vec<u8>, Error> {
    let limit = if is_zip { MAX_ARCHIVE } else { LIMIT };
    let size = response.content_length().unwrap_or_default();
    if size > limit as u64 {
        return Err(Error::TooLarge);
    }
    let mut body = Vec::with_capacity(size as usize);
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        check(cancel)?;
        if chunk.len() > limit - body.len() {
            return Err(Error::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    if !is_zip {
        validate(&body)?;
    }
    check(cancel)?;
    Ok(body)
}

fn download(url: Url, auth: Option<Credentials>, cancel: &AtomicBool) -> Result<Preview, Error> {
    run(cancel, async move {
        let archive = archive(&url);
        let request = authorize(client(&url)?.get(url.clone()), auth.as_ref());
        let account = auth.map(|item| item.user);
        let response = request.send().await.map_err(network)?;
        let (body, condition) = match response.status().as_u16() {
            404 => (None, Condition::Create),
            200 => {
                let version = condition(response.headers());
                (Some(read_body(response, cancel, archive).await?), version)
            }
            code => return Err(status(code)),
        };
        Ok(Preview {
            url,
            archive,
            account,
            body,
            condition,
        })
    })
}

/// 仅在用户确认读取后调用。匿名模式不会查询系统凭据。404 表示可条件新建。
pub fn preview(url: &str, use_credential: bool, cancel: &AtomicBool) -> Result<Preview, Error> {
    check(cancel)?;
    let url = endpoint(url)?;
    let auth = use_credential.then(|| credentials(&url)).transpose()?;
    download(url, auth, cancel)
}

/// 移动端一次性授权。凭据只在本次预览到确认之间存在，不读取或写入系统密钥环。
pub struct SessionPreview {
    remote: Preview,
    auth: Option<Credentials>,
}

fn temporary(user: String, password: Vec<u8>) -> Result<Option<Credentials>, Error> {
    let user = Zeroizing::new(user);
    let password = Zeroizing::new(password);
    if user.is_empty() && password.is_empty() {
        return Ok(None);
    }
    if user.is_empty()
        || user.len() > 1024
        || user.contains(':')
        || user.chars().any(char::is_control)
        || password.len() > 4096
    {
        return Err(Error::Credential);
    }
    utf8_credentials(user, &password).map(Some)
}

pub fn preview_once(
    input: &str,
    user: String,
    password: Vec<u8>,
    cancel: &AtomicBool,
) -> Result<SessionPreview, Error> {
    let auth = temporary(user, password)?;
    check(cancel)?;
    let url = endpoint(&address(input)?)?;
    SessionPreview::read(url, auth, cancel)
}

impl SessionPreview {
    fn read(url: Url, auth: Option<Credentials>, cancel: &AtomicBool) -> Result<Self, Error> {
        let remote = download(url, auth.clone(), cancel)?;
        let auth = auth.filter(|_| remote.can_upload());
        Ok(Self { remote, auth })
    }

    pub fn can_upload(&self) -> bool {
        self.remote.can_upload()
    }

    pub fn is_archive(&self) -> bool {
        self.remote.archive
    }

    pub fn take_body(&mut self) -> Option<Vec<u8>> {
        self.remote.body.take()
    }

    /// 消费同一份远端版本与登录状态。发生冲突、取消或超时后必须重新获取预览。
    pub fn upload(self, data: Vec<u8>, cancel: &AtomicBool) -> Result<(), Error> {
        self.remote
            .upload_with(data, cancel, |_| self.auth.ok_or(Error::Credential))
    }
}

impl Preview {
    /// None 表示远端文件不存在。
    pub fn bytes(&self) -> Option<&[u8]> {
        self.body.as_deref()
    }

    pub fn can_upload(&self) -> bool {
        !matches!(self.condition, Condition::ReadOnly)
    }

    /// 仅在用户确认本次预览后调用。冲突、取消、超时后需重新预览，不能强制覆盖。
    pub fn upload(self, json: Vec<u8>, cancel: &AtomicBool) -> Result<(), Error> {
        self.upload_with(json, cancel, credentials)
    }

    fn upload_with(
        self,
        json: Vec<u8>,
        cancel: &AtomicBool,
        read: impl FnOnce(&Url) -> Result<Credentials, Error>,
    ) -> Result<(), Error> {
        check(cancel)?;
        let (name, value) = match self.condition {
            Condition::Create => (header::IF_NONE_MATCH, HeaderValue::from_static("*")),
            Condition::Replace(tag) => (header::IF_MATCH, tag),
            Condition::ReadOnly => return Err(Error::NoStrongEtag),
        };
        drop(self.body);
        let content_type = if self.archive {
            let backup = Backup::decode(&json).map_err(|_| Error::InvalidArchive)?;
            if backup.has_other_files || !backup.recognized() {
                return Err(Error::InvalidArchive);
            }
            "application/zip"
        } else {
            validate(&json)?;
            "application/json"
        };
        let auth = match self.account {
            Some(expected) => {
                let current = read(&self.url)?;
                if expected != current.user {
                    return Err(Error::Credential);
                }
                Some(current)
            }
            None => None,
        };
        run(cancel, async move {
            let http = client(&self.url)?;
            if name == header::IF_NONE_MATCH
                && self.url.path().ends_with("/simple_live_app/backup.zip")
            {
                let folder = self.url.join("./").map_err(|_| Error::InvalidAddress)?;
                let mkcol = reqwest::Method::from_bytes(b"MKCOL").map_err(|_| Error::Network)?;
                let response = authorize(http.request(mkcol, folder), auth.as_ref())
                    .send()
                    .await
                    .map_err(network)?;
                match response.status().as_u16() {
                    200..=299 | 405 => (),
                    code => return Err(status(code)),
                }
                check(cancel)?;
            }
            let request = authorize(http.put(self.url), auth.as_ref());
            drop(auth);
            let response = request
                .header(name, value)
                .header(header::CONTENT_TYPE, content_type)
                .body(json)
                .send()
                .await
                .map_err(network)?;
            match response.status().as_u16() {
                200 | 201 | 204 => Ok(()),
                code => Err(status(code)),
            }
        })
    }
}

#[cfg(test)]
mod tests;
