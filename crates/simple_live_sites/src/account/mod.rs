//! 统一四平台账号体系：哔哩哔哩、斗鱼、虎牙、抖音。
//! 支持 Web 登录、扫码登录、Cookie 登录，以及启动自动恢复与官方只读校验。
//! 所有网络与存储操作均应在后台线程调用；Cookie 和原始响应永不写入日志、数据库或导出。
mod hub;
mod platforms;
mod vault;

pub use hub::AccountHub;
pub use platforms::{
    LoginPoll, NormalizedCredential, QrLogin, WebLoginSpec, normalize_cookie,
    validate_cookie_fields,
};
pub use vault::{
    MasterKeyStore, SealedAccountStore, SystemMasterKey, Vault, VaultSecret, delete_legacy_bili_v1,
    delete_legacy_douyu_v1, read_legacy_bili_v1, read_legacy_douyu_v1,
};

use crate::{SiteError, SiteResult, fields};
use reqwest::header::HeaderValue;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

pub(crate) type Result<T> = std::result::Result<T, AccountError>;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum SiteId {
    Bilibili,
    Douyu,
    Huya,
    Douyin,
}

impl SiteId {
    pub const ALL: [Self; 4] = [Self::Bilibili, Self::Douyu, Self::Huya, Self::Douyin];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bilibili => "bilibili",
            Self::Douyu => "douyu",
            Self::Huya => "huya",
            Self::Douyin => "douyin",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "bilibili" => Some(Self::Bilibili),
            "douyu" => Some(Self::Douyu),
            "huya" => Some(Self::Huya),
            "douyin" => Some(Self::Douyin),
            _ => None,
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Bilibili => "哔哩哔哩",
            Self::Douyu => "斗鱼",
            Self::Huya => "虎牙",
            Self::Douyin => "抖音",
        }
    }

    pub fn web_login_spec(self) -> WebLoginSpec {
        platforms::web_login_spec(self)
    }

    pub const fn supports_native_qr(self) -> bool {
        matches!(self, Self::Bilibili | Self::Douyu | Self::Huya)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountError {
    Cancelled,
    Expired,
    Forbidden,
    RateLimited,
    Malformed,
    Incomplete,
    TooLong,
    Unsupported,
    Storage,
    Network,
    Timeout,
}

impl fmt::Display for AccountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Cancelled => "登录操作已取消",
            Self::Expired => "登录已失效，请重新登录",
            Self::Forbidden => "平台限制访问或需要额外验证",
            Self::RateLimited => "请求过于频繁，请稍后再试",
            Self::Malformed => "无法识别登录信息或平台响应",
            Self::Incomplete => "Cookie 缺少必需字段，请完整复制已登录的 Cookie",
            Self::TooLong => "Cookie 内容过长，请只复制登录相关字段",
            Self::Unsupported => "当前平台暂不支持此登录方式",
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

impl AccountError {
    pub const fn is_transient(self) -> bool {
        matches!(self, Self::Network | Self::Timeout | Self::RateLimited)
    }
}

impl From<AccountError> for SiteError {
    fn from(err: AccountError) -> Self {
        match err {
            AccountError::Cancelled => Self::Cancelled,
            AccountError::Expired => Self::Expired,
            AccountError::RateLimited => Self::RateLimited,
            AccountError::Network => Self::Network,
            AccountError::Timeout => Self::Timeout,
            AccountError::Forbidden => Self::Forbidden,
            AccountError::Unsupported => Self::Unsupported,
            AccountError::Incomplete | AccountError::TooLong => Self::InvalidInput,
            AccountError::Malformed | AccountError::Storage => Self::Malformed,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccountProfile {
    pub site: SiteId,
    pub user_id: String,
    pub display_name: String,
    pub visitor_only: bool,
    pub verified_at: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AccountState {
    LoggedOut,
    Verifying {
        cached_name: Option<String>,
    },
    Authenticated(AccountProfile),
    /// 网络、超时或限流：加密凭据仍保留，稍后可静默或手动重试核验。
    PendingRetry {
        cached_name: Option<String>,
        reason: AccountError,
    },
    /// 平台明确返回凭据失效：活跃会话已撤销并回退访客模式。
    Expired {
        cached_name: Option<String>,
    },
    /// 系统密钥环锁定或无权限：不清空本地记录，提示检查系统凭据访问权限。
    StorageUnavailable {
        cached_name: Option<String>,
    },
}

impl AccountState {
    pub fn cached_name(&self) -> Option<&str> {
        match self {
            Self::LoggedOut => None,
            Self::Authenticated(p) => Some(p.display_name.as_str()),
            Self::Verifying { cached_name }
            | Self::PendingRetry { cached_name, .. }
            | Self::Expired { cached_name }
            | Self::StorageUnavailable { cached_name } => cached_name.as_deref(),
        }
    }

    pub fn is_authenticated(&self) -> bool {
        matches!(self, Self::Authenticated(_))
    }

    pub fn needs_retry(&self) -> bool {
        matches!(
            self,
            Self::PendingRetry { .. } | Self::StorageUnavailable { .. }
        )
    }
}

/// 供 B 站弹幕连接使用的只读认证信息，Debug 输出脱敏。
#[derive(Clone)]
pub struct BiliChatAuth {
    pub uid: u64,
    pub buvid: Option<String>,
    cookie: Zeroizing<String>,
}

impl fmt::Debug for BiliChatAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BiliChatAuth(..)")
    }
}

impl BiliChatAuth {
    pub fn header_value(&self) -> Option<HeaderValue> {
        let mut value = HeaderValue::from_str(&self.cookie).ok()?;
        value.set_sensitive(true);
        Some(value)
    }
}

pub(crate) fn check(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(AccountError::Cancelled)
    } else {
        Ok(())
    }
}

pub(crate) fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Clone)]
pub struct AccountSession {
    site: SiteId,
    profile: Arc<Mutex<AccountProfile>>,
    credential: Arc<Mutex<Option<NormalizedCredential>>>,
}

/// 兼容旧路径 `simple_live_sites::account::Session`。
pub type Session = AccountSession;

impl fmt::Debug for AccountSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccountSession(..)")
    }
}

impl AccountSession {
    pub(crate) fn new(
        site: SiteId,
        profile: AccountProfile,
        credential: NormalizedCredential,
    ) -> Self {
        Self {
            site,
            profile: Arc::new(Mutex::new(profile)),
            credential: Arc::new(Mutex::new(Some(credential))),
        }
    }

    /// 仅处理用户本次明确提交的 Cookie，按平台白名单过滤并通过官方只读接口核验。
    pub fn from_cookie(site: SiteId, input: Vec<u8>, cancel: &AtomicBool) -> Result<Self> {
        let input = Zeroizing::new(input);
        check(cancel)?;
        let raw = std::str::from_utf8(&input).map_err(|_| AccountError::Malformed)?;
        let cred = normalize_cookie(site, raw)?;
        drop(input);
        Self::verify_credential(site, cred, cancel)
    }

    /// 兼容旧版 B 站单参数签名（供尚未切换的调用点使用）。
    pub fn from_bili_cookie(input: Vec<u8>, cancel: &AtomicBool) -> Result<Self> {
        Self::from_cookie(SiteId::Bilibili, input, cancel)
    }

    /// 解码并核验持久化密封明文。兼容 v2 JSON 以及旧版 v1 B 站二进制/旧版抖音裸 ttwid。
    pub fn from_stored_secret(site: SiteId, secret: &[u8], cancel: &AtomicBool) -> Result<Self> {
        check(cancel)?;
        let cred = decode_stored_secret(site, secret)?;
        Self::verify_credential(site, cred, cancel)
    }

    /// 仅解析本地密封明文为规范化凭据（不发网络请求）。
    pub(crate) fn verify_credential(
        site: SiteId,
        cred: NormalizedCredential,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        let profile = platforms::verify_credential(site, &cred, cancel)?;
        Ok(Self::new(site, profile, cred))
    }

    pub fn site(&self) -> SiteId {
        self.site
    }

    pub fn profile(&self) -> AccountProfile {
        self.profile
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn name(&self) -> String {
        self.profile
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .display_name
            .clone()
    }

    pub fn user_id_str(&self) -> String {
        self.profile
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .user_id
            .clone()
    }

    pub fn user_id(&self) -> u64 {
        self.user_id_str().parse::<u64>().unwrap_or(0)
    }

    pub fn is_visitor_only(&self) -> bool {
        self.profile
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .visitor_only
    }

    /// 重新向平台官方接口核验当前内存会话，成功则更新档案与校验时间。
    pub fn verify_again(&self, cancel: &AtomicBool) -> Result<AccountProfile> {
        let cred = self.credential_snapshot()?;
        let profile = platforms::verify_credential(self.site, &cred, cancel)?;
        check(cancel)?;
        *self.profile.lock().unwrap_or_else(|e| e.into_inner()) = profile.clone();
        Ok(profile)
    }

    /// 序列化为 v2 JSON 密封明文，不包含无关字段。
    pub fn serialize_secret(&self) -> Result<VaultSecret> {
        let cred = self.credential_snapshot()?;
        let payload = Zeroizing::new(
            json!({
                "v": 2,
                "site": self.site.as_str(),
                "cookie": cred.header.as_str(),
                "visitor_only": cred.visitor_only,
            })
            .to_string(),
        );
        let mut out = Zeroizing::new(Vec::with_capacity(payload.len()));
        out.extend_from_slice(payload.as_bytes());
        Ok(out)
    }

    /// 仅供用户显式确认的局域网账号同步使用。
    /// B 站格式保持与 dart_simple_live 互通的 `SESSDATA=...; DedeUserID=...`。
    pub fn sync_cookie(&self) -> Result<Zeroizing<String>> {
        let cred = self.credential_snapshot()?;
        match self.site {
            SiteId::Bilibili => {
                let ticket = cred.get("SESSDATA").ok_or(AccountError::Expired)?;
                let uid = self.user_id_str();
                Ok(Zeroizing::new(format!(
                    "SESSDATA={}; DedeUserID={uid}",
                    ticket.as_str()
                )))
            }
            _ => Ok(cred.header.clone()),
        }
    }

    /// 退出当前账号，所有副本共享的内存凭据立即清零失效。
    pub fn revoke(&self) {
        self.credential
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }

    pub fn is_active(&self) -> bool {
        self.credential.lock().is_ok_and(|c| c.is_some())
    }

    pub(crate) fn check_active(&self) -> SiteResult<()> {
        if self.is_active() {
            Ok(())
        } else {
            Err(SiteError::Expired)
        }
    }

    pub(crate) fn credential_snapshot(&self) -> Result<NormalizedCredential> {
        self.credential
            .lock()
            .map_err(|_| AccountError::Expired)?
            .clone()
            .ok_or(AccountError::Expired)
    }

    pub fn header_value(&self) -> SiteResult<HeaderValue> {
        let cred = self.credential_snapshot().map_err(|_| SiteError::Expired)?;
        let mut value =
            HeaderValue::from_str(cred.header.as_str()).map_err(|_| SiteError::Malformed)?;
        value.set_sensitive(true);
        Ok(value)
    }

    pub fn field(&self, name: &str) -> Option<Zeroizing<String>> {
        self.credential_snapshot().ok()?.get(name)
    }

    /// 提取供 B 站播放接口使用的最小 Cookie（SESSDATA + 可选 buvid3/buvid4）。
    pub(crate) fn bili_play_cookie(&self) -> Result<Zeroizing<String>> {
        if self.site != SiteId::Bilibili {
            return Err(AccountError::Unsupported);
        }
        let cred = self.credential_snapshot()?;
        let mut parts = Zeroizing::new(String::new());
        for key in ["SESSDATA", "buvid3", "buvid4"] {
            if let Some(value) = cred.get(key) {
                if !parts.is_empty() {
                    parts.push_str("; ");
                }
                parts.push_str(key);
                parts.push('=');
                parts.push_str(value.as_str());
            }
        }
        if parts.is_empty() {
            return Err(AccountError::Expired);
        }
        Ok(parts)
    }

    /// 提取供 B 站弹幕连接使用的认证参数。
    pub(crate) fn bili_chat_auth(&self) -> Option<BiliChatAuth> {
        if self.site != SiteId::Bilibili {
            return None;
        }
        let uid = self.user_id();
        if uid == 0 {
            return None;
        }
        let cred = self.credential_snapshot().ok()?;
        let buvid = cred.get("buvid3").map(|v| v.as_str().to_owned());
        let cookie = self.bili_play_cookie().ok()?;
        Some(BiliChatAuth { uid, buvid, cookie })
    }

    /// 供 B 站播放接口发送带登录态请求。
    pub(crate) fn play(&self, params: &[(&str, &str)], cancel: &AtomicBool) -> SiteResult<Value> {
        let cookie = self.bili_play_cookie().map_err(|_| SiteError::Expired)?;
        let result = platforms::bili_play(&cookie, params, cancel)
            .map(|reply| reply.document)
            .map_err(SiteError::from);
        self.check_active()?;
        result
    }

    /// 供用户显式保存至自定义 `Vault`（兼容移动端旧 API）。
    pub fn save_to(&self, vault: &impl Vault, cancel: &AtomicBool) -> Result<()> {
        check(cancel)?;
        let secret = self.serialize_secret()?;
        check(cancel)?;
        vault.write(&secret)
    }

    /// 从自定义 `Vault` 恢复并核验（兼容移动端旧 B 站 API）。
    pub fn restore_with(
        site: SiteId,
        vault: &impl Vault,
        cancel: &AtomicBool,
    ) -> Result<Option<Self>> {
        check(cancel)?;
        let Some(secret) = vault.read()? else {
            return Ok(None);
        };
        Self::from_stored_secret(site, &secret, cancel).map(Some)
    }

    /// 删除 `Vault` 中记录。
    pub fn forget_in(vault: &impl Vault, cancel: &AtomicBool) -> Result<()> {
        check(cancel)?;
        vault.delete()
    }
}

/// 解码存储密文：支持 v2 JSON，也向下兼容旧版 B 站 `[8B BE mid][SESSDATA]` 与抖音裸 `ttwid`。
fn decode_stored_secret(site: SiteId, secret: &[u8]) -> Result<NormalizedCredential> {
    if secret.is_empty() {
        return Err(AccountError::Storage);
    }
    if secret.first() == Some(&b'{')
        && let Ok(doc) = serde_json::from_slice::<Value>(secret)
        && doc.get("v").and_then(Value::as_u64) == Some(2)
    {
        if doc.get("site").and_then(Value::as_str) != Some(site.as_str()) {
            return Err(AccountError::Storage);
        }
        let raw = doc
            .get("cookie")
            .and_then(Value::as_str)
            .ok_or(AccountError::Storage)?;
        let cred = normalize_cookie(site, raw).map_err(|_| AccountError::Storage)?;
        return Ok(cred);
    }
    match site {
        SiteId::Bilibili => {
            if let Ok(raw) = std::str::from_utf8(secret)
                && raw.contains("SESSDATA=")
            {
                return normalize_cookie(site, raw).map_err(|_| AccountError::Storage);
            }
            let (mid, bytes) = secret.split_at_checked(8).ok_or(AccountError::Storage)?;
            let id = u64::from_be_bytes(mid.try_into().map_err(|_| AccountError::Storage)?);
            if id == 0 {
                return Err(AccountError::Storage);
            }
            let ticket = std::str::from_utf8(bytes).map_err(|_| AccountError::Storage)?;
            let raw = Zeroizing::new(format!("SESSDATA={ticket}; DedeUserID={id}"));
            let cred = normalize_cookie(site, &raw).map_err(|_| AccountError::Storage)?;
            if cred.get("DedeUserID").and_then(|v| v.parse().ok()) != Some(id) {
                return Err(AccountError::Storage);
            }
            Ok(cred)
        }
        SiteId::Douyin => {
            let raw = std::str::from_utf8(secret).map_err(|_| AccountError::Storage)?;
            normalize_cookie(site, raw).map_err(|_| AccountError::Storage)
        }
        SiteId::Douyu | SiteId::Huya => {
            let raw = std::str::from_utf8(secret).map_err(|_| AccountError::Storage)?;
            normalize_cookie(site, raw).map_err(|_| AccountError::Storage)
        }
    }
}

pub(crate) fn parse_positive_u64(value: &str) -> Result<u64> {
    fields::positive(value).map_err(|_| AccountError::Malformed)
}

pub(crate) fn decode_fields_map(
    pairs: impl IntoIterator<Item = (String, Zeroizing<String>)>,
) -> BTreeMap<String, Zeroizing<String>> {
    pairs.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_id_roundtrips_and_native_qr_flag() {
        for site in SiteId::ALL {
            assert_eq!(SiteId::parse(site.as_str()), Some(site));
            assert!(!site.display_name().is_empty());
        }
        assert!(SiteId::Bilibili.supports_native_qr());
        assert!(SiteId::Douyu.supports_native_qr());
        assert!(SiteId::Huya.supports_native_qr());
        assert!(!SiteId::Douyin.supports_native_qr());
        assert_eq!(SiteId::parse("unknown"), None);
    }

    #[test]
    fn decode_stored_secret_supports_v2_and_legacy_v1_formats() {
        // Legacy Bilibili v1 binary format
        let mut legacy_bili = Vec::new();
        legacy_bili.extend_from_slice(&42u64.to_be_bytes());
        legacy_bili.extend_from_slice(b"sample%2Fok==");
        let cred = decode_stored_secret(SiteId::Bilibili, &legacy_bili).unwrap();
        assert_eq!(
            cred.get("SESSDATA").as_deref().map(String::as_str),
            Some("sample%2Fok==")
        );
        assert_eq!(
            cred.get("DedeUserID").as_deref().map(String::as_str),
            Some("42")
        );

        // Legacy Douyin bare ttwid
        let cred = decode_stored_secret(SiteId::Douyin, b"1%7Csample-ttwid").unwrap();
        assert!(cred.visitor_only);
        assert_eq!(
            cred.get("ttwid").as_deref().map(String::as_str),
            Some("1%7Csample-ttwid")
        );

        // Legacy Douyu header
        let cred = decode_stored_secret(SiteId::Douyu, b"acf_uid=99; acf_auth=abc").unwrap();
        assert_eq!(
            cred.get("acf_uid").as_deref().map(String::as_str),
            Some("99")
        );

        // v2 envelope rejects mismatched site
        let v2 = br#"{"v":2,"site":"douyu","cookie":"acf_uid=1; acf_auth=x","visitor_only":false}"#;
        assert!(decode_stored_secret(SiteId::Douyu, v2).is_ok());
        assert_eq!(
            decode_stored_secret(SiteId::Bilibili, v2).unwrap_err(),
            AccountError::Storage
        );
    }
}
