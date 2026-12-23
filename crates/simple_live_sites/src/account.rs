//! B 站扫码、网页登录和手动 Cookie 登录。所有操作仅由用户显式触发，需在后台线程调用。
//! 扫码、确认、保存、恢复和忘记是分开的操作。没有自动登录、凭据导出或刷新。
use crate::{SiteError, SiteResult, bilibili, fields, http};
use reqwest::{
    Client, Url,
    header::{self, HeaderMap, HeaderValue},
    redirect, retry,
};
use serde_json::Value;
use std::{
    fmt,
    pin::pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{runtime::Builder, time::timeout};
use zeroize::Zeroizing;

const GENERATE: &str = "https://passport.bilibili.com/x/passport-login/web/qrcode/generate";
const POLL: &str = "https://passport.bilibili.com/x/passport-login/web/qrcode/poll";
const PROFILE: &str = "https://api.bilibili.com/x/member/web/account";
const MAX_BODY: usize = 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(8);

type Result<T> = std::result::Result<T, AccountError>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountError {
    Cancelled,
    Expired,
    Forbidden,
    RateLimited,
    Malformed,
    Storage,
    Network,
    Timeout,
}

impl fmt::Display for AccountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Cancelled => "登录操作已取消",
            Self::Expired => "登录已失效，请重新扫码",
            Self::Forbidden => "平台限制访问或需要额外验证",
            Self::RateLimited => "请求过于频繁，请稍后再试",
            Self::Malformed => "无法识别登录响应",
            #[cfg(target_os = "macos")]
            Self::Storage => "无法访问登录凭据，请检查钥匙串及访问权限",
            #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
            Self::Storage => "无法访问登录凭据，请检查 Secret Service 并解锁默认密钥环",
            #[cfg(windows)]
            Self::Storage => "无法访问 Windows 凭据管理器",
            #[cfg(any(
                target_env = "ohos",
                not(any(windows, target_os = "macos", target_os = "linux"))
            ))]
            Self::Storage => "无法访问系统凭据存储",
            Self::Network => "账号服务网络错误",
            Self::Timeout => "账号服务响应超时",
        })
    }
}

impl std::error::Error for AccountError {}

#[derive(Clone)]
pub struct QrLogin(Arc<Qr>);

struct Qr {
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
    Confirmed(Session),
}

#[derive(Clone)]
pub struct Session {
    id: u64,
    name: Arc<str>,
    ticket: Arc<Mutex<Option<Zeroizing<String>>>>,
}

impl fmt::Debug for QrLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("QrLogin(..)")
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Session(..)")
    }
}

fn check(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(AccountError::Cancelled)
    } else {
        Ok(())
    }
}

impl QrLogin {
    pub fn create(cancel: &AtomicBool) -> Result<Self> {
        let res = Network.get(Call::Generate, cancel)?;
        Self::from_response(res)
    }

    fn from_response(res: Reply) -> Result<Self> {
        let data = res.data()?;
        let key = data["qrcode_key"].as_str().ok_or(AccountError::Malformed)?;
        let raw = data["url"].as_str().ok_or(AccountError::Malformed)?;
        if key.is_empty()
            || key.len() > 128
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || raw.len() > 2048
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
        Ok(Self(Arc::new(Qr {
            key: Zeroizing::new(key.to_owned()),
            url: Zeroizing::new(raw.to_owned()),
            issued: Instant::now(),
            finished: AtomicBool::new(false),
        })))
    }

    /// 只交给本地二维码编码器。不要写入文件、日志或第三方图片服务。
    pub fn qr_url(&self) -> &str {
        &self.0.url
    }

    /// 调用方每 3 秒串行轮询一次。二维码刷新时，先取消当前请求并丢弃原会话。
    pub fn poll(&self, cancel: &AtomicBool) -> Result<LoginPoll> {
        self.poll_using(&Network, cancel)
    }

    fn poll_using(&self, api: &impl Api, cancel: &AtomicBool) -> Result<LoginPoll> {
        check(cancel)?;
        if self.0.finished.load(Ordering::Acquire)
            || self.0.issued.elapsed() >= Duration::from_secs(180)
        {
            return Ok(LoginPoll::Expired);
        }
        let reply = api.get(Call::Poll(&self.0.key), cancel)?;
        let code = reply.data()?["code"]
            .as_i64()
            .ok_or(AccountError::Malformed)?;
        match code {
            86101 => Ok(LoginPoll::Waiting),
            86090 => Ok(LoginPoll::Scanned),
            86038 => {
                self.0.finished.store(true, Ordering::Release);
                Ok(LoginPoll::Expired)
            }
            0 => {
                if self.0.finished.swap(true, Ordering::AcqRel) {
                    return Ok(LoginPoll::Expired);
                }
                let (ticket, expected) = confirmed_cookie(&reply.headers)?;
                drop(reply);
                let session = Session::verify(api, ticket, expected, cancel)?;
                Ok(LoginPoll::Confirmed(session))
            }
            _ => Err(AccountError::Forbidden),
        }
    }
}

impl Session {
    /// 仅处理用户本次明确提交的 Cookie，复用扫码后的官方账号校验。
    pub fn from_cookie(input: Vec<u8>, cancel: &AtomicBool) -> Result<Self> {
        let input = Zeroizing::new(input);
        check(cancel)?;
        let raw = std::str::from_utf8(&input).map_err(|_| AccountError::Malformed)?;
        let (ticket, expected) = submitted_cookie(raw)?;
        drop(input);
        Self::verify(&Network, ticket, expected, cancel)
    }

    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn user_id(&self) -> u64 {
        self.id
    }

    /// 仅供用户显式确认的局域网账号同步使用。只包含只读会话 Cookie，不含 CSRF 或刷新令牌。
    pub fn sync_cookie(&self) -> Result<Zeroizing<String>> {
        let ticket = self.credential()?;
        Ok(Zeroizing::new(format!(
            "SESSDATA={}; DedeUserID={}",
            ticket.as_str(),
            self.id
        )))
    }

    /// 退出当前账号，所有副本共享的内存凭据立即失效。已保存的系统凭据由 forget 单独删除。
    pub fn revoke(&self) {
        self.ticket
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .take();
    }

    pub(crate) fn check_active(&self) -> SiteResult<()> {
        if self.ticket.lock().is_ok_and(|ticket| ticket.is_some()) {
            Ok(())
        } else {
            Err(SiteError::Expired)
        }
    }

    fn credential(&self) -> Result<Zeroizing<String>> {
        self.ticket
            .lock()
            .map_err(|_| AccountError::Expired)?
            .clone()
            .ok_or(AccountError::Expired)
    }

    fn verify(
        api: &impl Api,
        ticket: Zeroizing<String>,
        expected: Option<u64>,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        check(cancel)?;
        let reply = api.get(Call::Profile(&ticket), cancel)?;
        let data = reply.data()?;
        let id = fields::required(&data["mid"]).map_err(|_| AccountError::Malformed)?;
        let name = fields::text(&data["uname"], 64);
        if name.is_empty() || expected.is_some_and(|uid| uid != id) {
            return Err(AccountError::Malformed);
        }
        check(cancel)?;
        Ok(Self {
            id,
            name: name.into(),
            ticket: Arc::new(Mutex::new(Some(ticket))),
        })
    }

    /// 用户明确选择保存后调用。仅使用本应用的固定凭据项。
    pub fn save(&self, cancel: &AtomicBool) -> Result<()> {
        self.save_to(&SystemVault, cancel)
    }

    /// 仅供受信任的平台安全存储适配器调用。保存动作必须由用户显式发起。
    pub fn save_to(&self, vault: &impl Vault, cancel: &AtomicBool) -> Result<()> {
        check(cancel)?;
        let ticket = self.credential()?;
        let mut secret = Zeroizing::new(Vec::with_capacity(8 + ticket.len()));
        secret.extend_from_slice(&self.id.to_be_bytes());
        secret.extend_from_slice(ticket.as_bytes());
        check(cancel)?;
        vault.write(&secret)
    }

    /// 用户主动恢复账号时重新核验。无保存记录返回 None，过期和网络失败分开报告。
    pub fn restore(cancel: &AtomicBool) -> Result<Option<Self>> {
        Self::restore_with(&SystemVault, cancel)
    }

    /// 平台只提供解密后的存储项。恢复仍需通过官方接口核验原账号。
    pub fn restore_with(vault: &impl Vault, cancel: &AtomicBool) -> Result<Option<Self>> {
        Self::restore_from(vault, &Network, cancel)
    }

    fn restore_from(
        vault: &impl Vault,
        api: &impl Api,
        cancel: &AtomicBool,
    ) -> Result<Option<Self>> {
        check(cancel)?;
        let Some(secret) = vault.read()? else {
            return Ok(None);
        };
        let (mid, bytes) = secret.split_at_checked(8).ok_or(AccountError::Storage)?;
        let id = u64::from_be_bytes(mid.try_into().map_err(|_| AccountError::Storage)?);
        if id == 0 {
            return Err(AccountError::Storage);
        }
        let ticket = std::str::from_utf8(bytes).map_err(|_| AccountError::Storage)?;
        let ticket = validated_ticket(ticket).map_err(|_| AccountError::Storage)?;
        Self::verify(api, ticket, Some(id), cancel).map(Some)
    }

    /// 删除本应用的本地保存项，重复调用安全。调用方同时取消旧请求并释放所有会话副本。
    pub fn forget(cancel: &AtomicBool) -> Result<()> {
        Self::forget_in(&SystemVault, cancel)
    }

    pub fn forget_in(vault: &impl Vault, cancel: &AtomicBool) -> Result<()> {
        check(cancel)?;
        vault.delete()
    }

    pub(crate) fn play(&self, params: &[(&str, &str)], cancel: &AtomicBool) -> SiteResult<Value> {
        let ticket = self.credential().map_err(|_| SiteError::Expired)?;
        let result = Network
            .get(Call::Play(&ticket, params), cancel)
            .map(|reply| reply.document)
            .map_err(|e| match e {
                AccountError::Cancelled => SiteError::Cancelled,
                AccountError::Expired => SiteError::Expired,
                AccountError::RateLimited => SiteError::RateLimited,
                AccountError::Network => SiteError::Network,
                AccountError::Timeout => SiteError::Timeout,
                AccountError::Forbidden => SiteError::Forbidden,
                _ => SiteError::Malformed,
            });
        self.check_active()?;
        result
    }
}

// 只读 API 仅需会话 Cookie。不保留 CSRF、刷新令牌、页面跳转 URL 或其他 Set-Cookie。
fn confirmed_cookie(headers: &HeaderMap) -> Result<(Zeroizing<String>, Option<u64>)> {
    let items = headers.get_all(header::SET_COOKIE).iter().map(|header| {
        let raw = header.to_str().map_err(|_| AccountError::Malformed)?;
        raw.split(';').next().ok_or(AccountError::Malformed)
    });
    session_parts(items)
}

fn submitted_cookie(raw: &str) -> Result<(Zeroizing<String>, Option<u64>)> {
    if raw.len() > 16384 || raw.chars().any(char::is_control) {
        return Err(AccountError::Malformed);
    }
    let raw = raw.trim();
    let raw = raw.strip_prefix("Cookie:").unwrap_or(raw);
    session_parts(
        raw.split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(Ok),
    )
}

fn session_parts<'a>(
    items: impl Iterator<Item = Result<&'a str>>,
) -> Result<(Zeroizing<String>, Option<u64>)> {
    let mut ticket = None;
    let mut id = None;
    for item in items {
        let item = item?;
        let (key, value) = item.split_once('=').ok_or(AccountError::Malformed)?;
        match key.trim() {
            "SESSDATA" if ticket.is_none() => ticket = Some(validated_ticket(value)?),
            "DedeUserID" if id.is_none() => {
                id = Some(fields::positive(value).map_err(|_| AccountError::Malformed)?)
            }
            "SESSDATA" | "DedeUserID" => return Err(AccountError::Malformed),
            _ => {}
        }
    }
    Ok((ticket.ok_or(AccountError::Malformed)?, id))
}

#[test]
fn submitted_cookie_retains_only_one_matching_session() {
    let (ticket, expected) =
        submitted_cookie("Cookie: x=unused; SESSDATA=sample%2Fabc==; DedeUserID=42;").unwrap();
    assert_eq!(expected, Some(42));
    assert_eq!(ticket.as_str(), "sample%2Fabc==");
    for invalid in [
        "",
        "DedeUserID=42",
        "SESSDATA=x; SESSDATA=x",
        "SESSDATA=x\r\ny=1",
        "SESSDATA=x; DedeUserID=0",
    ] {
        assert!(submitted_cookie(invalid).is_err());
    }
    assert!(matches!(
        Session::from_cookie(Vec::new(), &AtomicBool::new(true)),
        Err(AccountError::Cancelled)
    ));
}

fn validated_ticket(value: &str) -> Result<Zeroizing<String>> {
    if value.is_empty()
        || value.len() > 2048
        || !value
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b',' | b';' | b'\\'))
    {
        return Err(AccountError::Malformed);
    }
    Ok(Zeroizing::new(value.to_owned()))
}

// 请求的类型决定完整目的地址。不存在“给任意 URL 附 Cookie”的入口。
enum Call<'a> {
    Generate,
    Poll(&'a str),
    Profile(&'a str),
    Play(&'a str, &'a [(&'a str, &'a str)]),
}

impl Call<'_> {
    fn build(self, client: &Client) -> Result<reqwest::Request> {
        let (req, secret) = match self {
            Self::Generate => (client.get(GENERATE), None),
            Self::Poll(key) => (client.get(POLL).query(&[("qrcode_key", key)]), None),
            Self::Profile(ticket) => (client.get(PROFILE), Some(ticket)),
            Self::Play(ticket, params) => (
                client
                    .get(bilibili::PLAY)
                    .query(params)
                    .header(header::REFERER, "https://live.bilibili.com/"),
                Some(ticket),
            ),
        };
        let mut request = req.build().map_err(|_| AccountError::Malformed)?;
        if let Some(secret) = secret {
            let cookie = Zeroizing::new(format!("SESSDATA={secret}"));
            let mut value = HeaderValue::from_str(&cookie).map_err(|_| AccountError::Malformed)?;
            value.set_sensitive(true);
            request.headers_mut().insert(header::COOKIE, value);
        }
        Ok(request)
    }
}

struct Reply {
    document: Value,
    headers: HeaderMap,
}

impl Reply {
    fn data(&self) -> Result<&Value> {
        match self.document["code"].as_i64() {
            Some(0) => self.document.get("data").ok_or(AccountError::Malformed),
            Some(-101 | -102) => Err(AccountError::Expired),
            Some(-509 | -429) => Err(AccountError::RateLimited),
            Some(_) => Err(AccountError::Forbidden),
            None => Err(AccountError::Malformed),
        }
    }
}

trait Api {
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

async fn cancellable<T>(work: impl Future<Output = Result<T>>, cancel: &AtomicBool) -> Result<T> {
    let mut request = pin!(timeout(DEADLINE, work));
    loop {
        check(cancel)?;
        if let Ok(result) = timeout(Duration::from_millis(20), &mut request).await {
            check(cancel)?;
            return result.map_err(|_| AccountError::Timeout)?;
        }
    }
}

fn client() -> Result<Client> {
    Client::builder()
        .https_only(true)
        .http1_only()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .retry(retry::never())
        .referer(false)
        .user_agent(http::USER_AGENT)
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

fn status(code: u16) -> Result<()> {
    match code {
        200 => Ok(()),
        301..=399 | 401 | 403 | 412 => Err(AccountError::Forbidden),
        429 => Err(AccountError::RateLimited),
        408 | 504 => Err(AccountError::Timeout),
        _ => Err(AccountError::Network),
    }
}

async fn request(call: Call<'_>) -> Result<Reply> {
    let client = client()?;
    let req = call.build(&client)?;
    let mut res = client.execute(req).await.map_err(transport_error)?;
    status(res.status().as_u16())?;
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
    let document = serde_json::from_slice(&bytes).map_err(|_| AccountError::Malformed)?;
    Ok(Reply {
        document,
        headers: std::mem::take(res.headers_mut()),
    })
}

/// 移动端与桌面端共用同一存储格式。仅适配系统保护的应用私有凭据项。
pub type VaultSecret = Zeroizing<Vec<u8>>;

pub trait Vault {
    fn read(&self) -> Result<Option<VaultSecret>>;
    fn write(&self, ticket: &[u8]) -> Result<()>;
    fn delete(&self) -> Result<()>;
}

#[cfg(any(not(target_os = "linux"), target_env = "ohos", test))]
struct SystemVault;
#[cfg(all(target_os = "linux", not(target_env = "ohos"), not(test)))]
use linux_vault::LinuxVault as SystemVault;

#[cfg(windows)]
mod windows_vault {
    use super::*;
    use keyring::{credential::CredentialApi, windows::WinCredential};

    // 固定本应用的 Generic 凭据目标，不查找旧 UWP 数据，不枚举其他条目。
    // keyring 3.6 使用 CRED_PERSIST_ENTERPRISE，是否漫游由 Windows 配置决定。
    fn item() -> Result<WinCredential> {
        WinCredential::new_with_target(
            Some("simple_live_desktop/Bilibili/v1"),
            "simple_live_desktop",
            "Bilibili",
        )
        .map_err(|_| AccountError::Storage)
    }

    impl Vault for SystemVault {
        fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>> {
            match item()?.get_secret() {
                Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(_) => Err(AccountError::Storage),
            }
        }

        fn write(&self, ticket: &[u8]) -> Result<()> {
            item()?
                .set_secret(ticket)
                .map_err(|_| AccountError::Storage)
        }

        fn delete(&self) -> Result<()> {
            match item()?.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(_) => Err(AccountError::Storage),
            }
        }
    }
}

// 扫码和未启用恢复的启动路径不访问钥匙串。测试使用 Memory，不触及用户的登录项。
#[cfg(all(target_os = "macos", not(test)))]
mod macos_vault {
    use super::*;
    use security_framework::passwords::{
        PasswordOptions, delete_generic_password, generic_password, set_generic_password,
    };

    const SERVICE: &str = "simple_live_desktop/Bilibili/v1";
    const ACCOUNT: &str = "Bilibili";
    const ITEM_NOT_FOUND: i32 = -25300; // errSecItemNotFound

    impl Vault for SystemVault {
        fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>> {
            let options = PasswordOptions::new_generic_password(SERVICE, ACCOUNT);
            match generic_password(options) {
                Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
                Err(err) if err.code() == ITEM_NOT_FOUND => Ok(None),
                Err(_) => Err(AccountError::Storage),
            }
        }

        fn write(&self, ticket: &[u8]) -> Result<()> {
            set_generic_password(SERVICE, ACCOUNT, ticket).map_err(|_| AccountError::Storage)
        }

        fn delete(&self) -> Result<()> {
            match delete_generic_password(SERVICE, ACCOUNT) {
                Ok(()) => Ok(()),
                Err(err) if err.code() == ITEM_NOT_FOUND => Ok(()),
                Err(_) => Err(AccountError::Storage),
            }
        }
    }
}

// 仅访问已解锁的默认密钥环。缺少会话总线时仍可扫码和使用临时会话。
#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
mod linux_vault {
    use super::*;
    use oo7::dbus::{Collection, Item, Service};

    pub(super) struct LinuxVault;

    const ATTRS: [(&str, &str); 2] = [
        ("service", "simple_live_desktop/Bilibili/v1"),
        ("username", "Bilibili"),
    ];

    fn storage(_: oo7::dbus::Error) -> AccountError {
        AccountError::Storage
    }

    fn access<T>(task: impl Future<Output = Result<T>>) -> Result<T> {
        smol::block_on(smol::future::or(task, async {
            smol::Timer::after(DEADLINE).await;
            Err(AccountError::Storage)
        }))
    }

    async fn find() -> Result<(Collection, Option<Item>)> {
        let service = Service::encrypted().await.map_err(storage)?;
        let collection = service
            .with_alias(Service::DEFAULT_COLLECTION)
            .await
            .map_err(storage)?
            .ok_or(AccountError::Storage)?;
        if collection.is_locked().await.map_err(storage)? {
            return Err(AccountError::Storage);
        }
        let mut items = collection.search_items(&ATTRS).await.map_err(storage)?;
        if items.len() > 1 {
            return Err(AccountError::Storage);
        }
        Ok((collection, items.pop()))
    }

    impl Vault for LinuxVault {
        fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>> {
            access(async {
                let (_, Some(item)) = find().await? else {
                    return Ok(None);
                };
                let secret = item.secret().await.map_err(storage)?;
                Ok(Some(Zeroizing::new(secret.to_vec())))
            })
        }

        fn write(&self, ticket: &[u8]) -> Result<()> {
            access(async {
                let (collection, item) = find().await?;
                if let Some(item) = item {
                    item.set_secret(ticket).await.map_err(storage)?;
                } else {
                    collection
                        .create_item("Simple Live 哔哩哔哩", &ATTRS, ticket, true, None)
                        .await
                        .map_err(storage)?;
                }
                Ok(())
            })
        }

        fn delete(&self) -> Result<()> {
            access(async {
                if let (_, Some(item)) = find().await? {
                    item.delete(None).await.map_err(storage)?;
                }
                Ok(())
            })
        }
    }
}

#[cfg(all(
    not(windows),
    any(
        test,
        target_env = "ohos",
        not(any(target_os = "macos", target_os = "linux"))
    )
))]
impl Vault for SystemVault {
    fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>> {
        Err(AccountError::Storage)
    }
    fn write(&self, _: &[u8]) -> Result<()> {
        Err(AccountError::Storage)
    }
    fn delete(&self) -> Result<()> {
        Err(AccountError::Storage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{cell::RefCell, collections::VecDeque};

    fn response(document: Value) -> Reply {
        Reply {
            document,
            headers: HeaderMap::new(),
        }
    }
    fn scan(url: &str) -> Result<QrLogin> {
        QrLogin::from_response(response(
            json!({"code":0,"data":{"url":url,"qrcode_key":"fixture"}}),
        ))
    }
    fn qr() -> QrLogin {
        scan("https://passport.bilibili.com/h5-app/passport/login/scan?qrcode_key=fixture").unwrap()
    }
    fn account(id: u64) -> Reply {
        response(json!({"code":0,"data":{"mid":id,"uname":"本地测试"}}))
    }
    fn poll(code: i64) -> Reply {
        response(json!({"code":0,"data":{"code":code}}))
    }
    fn success() -> Reply {
        let mut res = poll(0);
        for value in [
            "SESSDATA=fixture%2Fok==; Secure; HttpOnly",
            "DedeUserID=7; Secure",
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
        fn get(&self, call: Call<'_>, cancel: &AtomicBool) -> Result<Reply> {
            check(cancel)?;
            match call {
                Call::Poll(key) => assert!(key == "fixture"),
                Call::Profile(ticket) => assert!(ticket == "fixture%2Fok=="),
                _ => panic!("意外的请求类型"),
            }
            Ok(self.0.borrow_mut().pop_front().expect("出现多余请求"))
        }
    }

    #[derive(Default)]
    struct Memory(RefCell<Option<Zeroizing<Vec<u8>>>>);

    impl Vault for Memory {
        fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>> {
            Ok(self.0.borrow().clone())
        }
        fn write(&self, secret: &[u8]) -> Result<()> {
            self.0.replace(Some(Zeroizing::new(secret.to_vec())));
            Ok(())
        }
        fn delete(&self) -> Result<()> {
            self.0.replace(None);
            Ok(())
        }
    }

    #[test]
    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    #[ignore = "仅用 sh tools/check-linux-keyring.sh 在隔离的 Secret Service 中运行"]
    fn isolated_linux_keyring_account() {
        use linux_vault::LinuxVault;
        let dir =
            std::env::var("SIMPLE_LIVE_TEST_KEYRING").expect("请运行 tools/check-linux-keyring.sh");
        assert!(dir.contains("/live-keyring."));
        assert_eq!(std::env::var("HOME").unwrap(), dir);
        assert_eq!(
            std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap(),
            format!("unix:path={dir}/bus")
        );

        let stop = AtomicBool::new(false);
        let api = Mock::new([success(), account(7), account(7)]);
        let vault = LinuxVault;
        assert!(
            Session::restore_from(&vault, &api, &stop)
                .unwrap()
                .is_none()
        );
        let LoginPoll::Confirmed(session) = qr().poll_using(&api, &stop).unwrap() else {
            panic!("模拟登录失败");
        };
        // 先存放损坏项，验证重复保存会原位更新，二进制账号前缀和票据可完整读回。
        vault.write(&[1]).unwrap();
        session.save_to(&vault, &stop).unwrap();
        let saved = Session::restore_from(&vault, &api, &stop).unwrap().unwrap();
        assert_eq!(saved.user_id(), 7);
        assert!(api.0.borrow().is_empty());
        Session::forget_in(&vault, &stop).unwrap();
        Session::forget_in(&vault, &stop).unwrap();
        assert!(vault.read().unwrap().is_none());

        session.save_to(&vault, &stop).unwrap();
        // 同一服务和账号有多个匹配项时，不能猜测要读、写或删除哪一个。
        smol::block_on(async {
            let service = oo7::dbus::Service::encrypted().await.unwrap();
            let ring = service.default_collection().await.unwrap();
            ring.create_item(
                "重复测试项",
                &[
                    ("service", "simple_live_desktop/Bilibili/v1"),
                    ("username", "Bilibili"),
                    ("fixture", "duplicate"),
                ],
                &[2u8][..],
                false,
                None,
            )
            .await
            .unwrap();
        });
        assert!(matches!(vault.read(), Err(AccountError::Storage)));
        assert_eq!(session.save_to(&vault, &stop), Err(AccountError::Storage));
        assert_eq!(
            Session::forget_in(&vault, &stop),
            Err(AccountError::Storage)
        );
    }

    #[test]
    fn only_matching_official_scan_links_are_accepted() {
        assert!(
            scan("https://account.bilibili.com/h5/account-h5/auth/scan-web?qrcode_key=fixture")
                .is_ok()
        );
        for url in [
            "https://passport.bilibili.com.example/h5-app/passport/login/scan?qrcode_key=fixture",
            "http://passport.bilibili.com/h5-app/passport/login/scan?qrcode_key=fixture",
            "https://passport.bilibili.com/h5-app/passport/login/scan?qrcode_key=wrong",
            "https://passport.bilibili.com/h5-app/passport/login/scan?qrcode_key=fixture&qrcode_key=wrong",
            "https://account.bilibili.com/other?qrcode_key=fixture",
            "https://example@account.bilibili.com/h5/account-h5/auth/scan-web?qrcode_key=fixture",
        ] {
            assert!(scan(url).is_err());
        }
    }

    #[test]
    fn verify_before_returning_and_never_persist_implicitly() {
        let api = Mock::new([poll(86101), poll(86090), success(), account(7), account(7)]);
        let cancel = AtomicBool::new(false);
        let qr = qr();
        let vault = Memory::default();
        assert!(!format!("{qr:?}").contains("fixture"));
        assert!(qr.qr_url().ends_with("fixture"));
        assert!(matches!(
            qr.poll_using(&api, &cancel),
            Ok(LoginPoll::Waiting)
        ));
        assert!(matches!(
            qr.poll_using(&api, &cancel),
            Ok(LoginPoll::Scanned)
        ));
        let LoginPoll::Confirmed(session) = qr.poll_using(&api, &cancel).unwrap() else {
            panic!("账号未确认")
        };
        assert_eq!(session.name(), "本地测试");
        assert_eq!(session.user_id(), 7);
        assert_eq!(format!("{session:?}"), "Session(..)");
        assert!(matches!(
            qr.poll_using(&api, &cancel),
            Ok(LoginPoll::Expired)
        ));
        assert!(vault.read().unwrap().is_none());
        session.save_to(&vault, &cancel).unwrap();
        let copy = session.clone();
        session.revoke();
        assert_eq!(copy.check_active(), Err(SiteError::Expired));
        assert_eq!(copy.save_to(&vault, &cancel), Err(AccountError::Expired));
        let restored = Session::restore_from(&vault, &api, &cancel)
            .unwrap()
            .unwrap();
        assert_eq!(restored.user_id(), 7);
        assert!(api.0.borrow().is_empty());
        Session::forget_in(&vault, &cancel).unwrap();
        Session::forget_in(&vault, &cancel).unwrap();
        assert!(
            Session::restore_from(&vault, &api, &cancel)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn expiry_denial_and_wrong_profile_do_not_create_a_session() {
        let cancel = AtomicBool::new(false);
        let code = qr();
        let api = Mock::new([poll(86038)]);
        for _ in 0..2 {
            assert!(matches!(
                code.poll_using(&api, &cancel),
                Ok(LoginPoll::Expired)
            ));
        }
        let mismatch = Mock::new([success(), account(9)]);
        assert_eq!(
            qr().poll_using(&mismatch, &cancel).unwrap_err(),
            AccountError::Malformed
        );
        let expired = Mock::new([success(), response(json!({"code":-101}))]);
        assert_eq!(
            qr().poll_using(&expired, &cancel).unwrap_err(),
            AccountError::Expired
        );
        let denied = Mock::new([response(json!({"code":-412}))]);
        assert_eq!(
            qr().poll_using(&denied, &cancel).unwrap_err(),
            AccountError::Forbidden
        );
        assert!(confirmed_cookie(&HeaderMap::new()).is_err());
        let mut duplicate = success();
        duplicate.headers.append(
            header::SET_COOKIE,
            HeaderValue::from_static("SESSDATA=second"),
        );
        assert!(confirmed_cookie(&duplicate.headers).is_err());
        for invalid in ["", "x\r\nInjected: z", "x; unrelated=y", "a b"] {
            assert!(validated_ticket(invalid).is_err());
        }
    }

    #[test]
    fn build_only_no_redirects_or_cross_origin_cookies() {
        let client = client().unwrap();
        // 仅构造请求，绝不执行。
        for call in [Call::Generate, Call::Poll("fixture")] {
            let request = call.build(&client).unwrap();
            assert!(!request.headers().contains_key(header::COOKIE));
            assert!(request.url().host_str() == Some("passport.bilibili.com"));
        }
        for (call, path) in [
            (Call::Profile("fixture"), PROFILE),
            (Call::Play("fixture", &[("room_id", "7")]), bilibili::PLAY),
        ] {
            let request = call.build(&client).unwrap();
            assert!(request.url().as_str().split('?').next() == Some(path));
            assert!(!request.url().as_str().contains("fixture"));
            assert!(request.headers()[header::COOKIE].is_sensitive());
            assert!(request.headers()[header::COOKIE] == "SESSDATA=fixture");
            assert!(!format!("{request:?}").contains("fixture"));
        }
        for code in [301, 302, 303, 307, 308, 403, 412] {
            assert_eq!(status(code), Err(AccountError::Forbidden));
        }
    }

    #[test]
    fn cancellation_interrupts_pending_io_and_prevents_storage_changes() {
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
        let vault = Memory::default();
        vault.write(&[5]).unwrap();
        assert_eq!(
            Session::forget_in(&vault, &cancel),
            Err(AccountError::Cancelled)
        );
        assert!(vault.read().unwrap().is_some());
        let api = Mock::new([]);
        assert_eq!(
            qr().poll_using(&api, &cancel).unwrap_err(),
            AccountError::Cancelled
        );
        assert_eq!(
            Session::restore_from(&vault, &api, &cancel).unwrap_err(),
            AccountError::Cancelled
        );
        cancel.store(false, Ordering::Release);
        assert_eq!(
            Session::restore_from(&vault, &api, &cancel).unwrap_err(),
            AccountError::Storage
        );
    }

    #[test]
    fn sync_cookie_roundtrips_and_respects_revocation() {
        let session = Session {
            id: 42,
            name: "测试账号".into(),
            ticket: Arc::new(Mutex::new(Some(Zeroizing::new("sample%2Fok==".into())))),
        };
        let cookie = session.sync_cookie().unwrap();
        let (ticket, expected) = submitted_cookie(&cookie).unwrap();
        assert_eq!(ticket.as_str(), "sample%2Fok==");
        assert_eq!(expected, Some(42));
        session.revoke();
        assert_eq!(session.sync_cookie().unwrap_err(), AccountError::Expired);
    }
}
