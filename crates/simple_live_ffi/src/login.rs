//! 统一四平台账号中心（UniFFI）。
//! 保持 `core_api_version() == 2` 并保留全部旧版 B 站 / 抖音访客导出以兼容 iOS 宿主。
use crate::{LiveError, SiteRequest, check};
use qrcode::{Color, QrCode};
use simple_live_sites::{
    LiveSite,
    account::{
        AccountError, AccountHub, AccountSession, AccountState, LoginPoll, QrLogin, Session,
        SiteId, Vault, VaultSecret, validate_cookie_fields,
    },
    authenticated_site,
};
use std::sync::{Arc, LazyLock, Mutex};

static HUB: LazyLock<AccountHub> = LazyLock::new(AccountHub::new);
static DOUYIN_VISITOR: Mutex<Option<simple_live_sites::Douyin>> = Mutex::new(None);

fn parse_site(site: &str) -> Result<SiteId, LiveError> {
    SiteId::parse(site).ok_or(LiveError::InvalidInput)
}

pub(super) fn hub_session(site: SiteId) -> Option<AccountSession> {
    HUB.session(site)
}

pub(super) fn current_visitor(site: &str) -> Result<Option<simple_live_sites::Douyin>, LiveError> {
    if site != "douyin" {
        return Ok(None);
    }
    Ok(DOUYIN_VISITOR
        .lock()
        .map_err(|_| LiveError::Storage)?
        .clone())
}

pub(super) fn live_site(site: &str) -> Result<Arc<dyn LiveSite>, LiveError> {
    let site_id = parse_site(site)?;
    if let Some(session) = HUB.session(site_id) {
        return Ok(authenticated_site(site_id, Some(session)));
    }
    if site_id == SiteId::Douyin
        && let Some(visitor) = current_visitor(site)?
    {
        return Ok(Arc::new(visitor));
    }
    Ok(authenticated_site(site_id, None))
}

/// 输入仅解析一次。平台完成加密保存后再切换，写入失败时仍沿用旧配置。
#[derive(uniffi::Object)]
pub struct DouyinVisitor(simple_live_sites::Douyin);

#[uniffi::export]
impl DouyinVisitor {
    #[uniffi::constructor]
    pub fn new(value: Vec<u8>) -> Result<Arc<Self>, LiveError> {
        Ok(Arc::new(Self(simple_live_sites::Douyin::with_ttwid(
            value,
        )?)))
    }

    pub fn apply(&self) -> Result<(), LiveError> {
        *DOUYIN_VISITOR.lock().map_err(|_| LiveError::Storage)? = Some(self.0.clone());
        Ok(())
    }
}

#[uniffi::export]
pub fn douyin_clear_visitor() -> Result<(), LiveError> {
    DOUYIN_VISITOR
        .lock()
        .map_err(|_| LiveError::Storage)?
        .take();
    Ok(())
}

#[uniffi::export]
pub fn douyin_custom_visitor() -> bool {
    DOUYIN_VISITOR.lock().is_ok_and(|visitor| visitor.is_some())
}

impl From<AccountError> for LiveError {
    fn from(error: AccountError) -> Self {
        match error {
            AccountError::Cancelled => Self::Cancelled,
            AccountError::Expired => Self::Expired,
            AccountError::Forbidden => Self::Forbidden,
            AccountError::RateLimited => Self::RateLimited,
            AccountError::Malformed => Self::Malformed,
            AccountError::Incomplete | AccountError::TooLong => Self::InvalidInput,
            AccountError::Unsupported => Self::Unsupported,
            AccountError::Storage => Self::Storage,
            AccountError::Network => Self::Network,
            AccountError::Timeout => Self::Timeout,
        }
    }
}

#[cfg(test)]
pub(super) fn current(site: &str) -> Result<Option<Session>, LiveError> {
    let Some(site_id) = SiteId::parse(site) else {
        return Ok(None);
    };
    Ok(HUB.session(site_id))
}

#[uniffi::export]
pub fn bili_signed_in() -> bool {
    HUB.session(SiteId::Bilibili).is_some()
}

#[uniffi::export]
pub fn bili_display_name() -> Option<String> {
    HUB.session(SiteId::Bilibili).map(|session| session.name())
}

#[uniffi::export]
pub fn bili_sign_out() -> Result<(), LiveError> {
    HUB.sign_out(SiteId::Bilibili);
    Ok(())
}

#[derive(uniffi::Object)]
pub struct BiliLogin {
    qr: Option<QrLogin>,
    confirmed: Mutex<Option<Session>>,
}

/// 仅供平台私有适配器实现。同步工作线程调用，不得向应用页面返回凭据或记录调试信息。
#[uniffi::export(callback_interface)]
pub trait BiliVault: Send + Sync {
    /// 存储不可用时为 None。没有保存项时返回空数组。
    fn load(&self) -> Option<Vec<u8>>;
    fn store(&self, secret: Vec<u8>) -> bool;
    fn remove(&self) -> bool;
}

/// 多平台统一加密凭据存储回调接口。
#[uniffi::export(callback_interface)]
pub trait AccountVault: Send + Sync {
    /// 存储不可用时为 None。没有保存项时返回空数组。
    fn load(&self, site: String) -> Option<Vec<u8>>;
    fn store(&self, site: String, secret: Vec<u8>) -> bool;
    fn remove(&self, site: String) -> bool;
}

struct PlatformVault(Box<dyn BiliVault>);

impl Vault for PlatformVault {
    fn read(&self) -> Result<Option<VaultSecret>, AccountError> {
        let bytes = self.0.load().ok_or(AccountError::Storage)?;
        Ok((!bytes.is_empty()).then(|| VaultSecret::new(bytes)))
    }

    fn write(&self, secret: &[u8]) -> Result<(), AccountError> {
        self.0
            .store(secret.to_vec())
            .then_some(())
            .ok_or(AccountError::Storage)
    }

    fn delete(&self) -> Result<(), AccountError> {
        self.0.remove().then_some(()).ok_or(AccountError::Storage)
    }
}

struct SiteVaultAdapter {
    site: SiteId,
    inner: Box<dyn AccountVault>,
}

impl Vault for SiteVaultAdapter {
    fn read(&self) -> Result<Option<VaultSecret>, AccountError> {
        let bytes = self
            .inner
            .load(self.site.as_str().to_owned())
            .ok_or(AccountError::Storage)?;
        Ok((!bytes.is_empty()).then(|| VaultSecret::new(bytes)))
    }

    fn write(&self, secret: &[u8]) -> Result<(), AccountError> {
        self.inner
            .store(self.site.as_str().to_owned(), secret.to_vec())
            .then_some(())
            .ok_or(AccountError::Storage)
    }

    fn delete(&self) -> Result<(), AccountError> {
        self.inner
            .remove(self.site.as_str().to_owned())
            .then_some(())
            .ok_or(AccountError::Storage)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum AccountStateKind {
    LoggedOut,
    Verifying,
    Authenticated,
    PendingRetry,
    Expired,
    StorageUnavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AccountSnapshot {
    pub site: String,
    pub display_name: Option<String>,
    pub user_id: Option<String>,
    pub visitor_only: bool,
    pub state: AccountStateKind,
    pub verified_at: i64,
}

fn snapshot_from_state(site: SiteId, state: AccountState) -> AccountSnapshot {
    match state {
        AccountState::LoggedOut => AccountSnapshot {
            site: site.as_str().to_owned(),
            display_name: None,
            user_id: None,
            visitor_only: false,
            state: AccountStateKind::LoggedOut,
            verified_at: 0,
        },
        AccountState::Verifying { cached_name } => AccountSnapshot {
            site: site.as_str().to_owned(),
            display_name: cached_name,
            user_id: None,
            visitor_only: false,
            state: AccountStateKind::Verifying,
            verified_at: 0,
        },
        AccountState::Authenticated(profile) => AccountSnapshot {
            site: site.as_str().to_owned(),
            display_name: Some(profile.display_name),
            user_id: Some(profile.user_id),
            visitor_only: profile.visitor_only,
            state: AccountStateKind::Authenticated,
            verified_at: i64::try_from(profile.verified_at).unwrap_or(i64::MAX),
        },
        AccountState::PendingRetry { cached_name, .. } => AccountSnapshot {
            site: site.as_str().to_owned(),
            display_name: cached_name,
            user_id: None,
            visitor_only: false,
            state: AccountStateKind::PendingRetry,
            verified_at: 0,
        },
        AccountState::Expired { cached_name } => AccountSnapshot {
            site: site.as_str().to_owned(),
            display_name: cached_name,
            user_id: None,
            visitor_only: false,
            state: AccountStateKind::Expired,
            verified_at: 0,
        },
        AccountState::StorageUnavailable { cached_name } => AccountSnapshot {
            site: site.as_str().to_owned(),
            display_name: cached_name,
            user_id: None,
            visitor_only: false,
            state: AccountStateKind::StorageUnavailable,
            verified_at: 0,
        },
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct WebLoginConfig {
    pub site: String,
    pub user_agent: Option<String>,
    pub login_url: String,
    pub qr_login_url: String,
    pub allowed_hosts: Vec<String>,
    pub cookie_urls: Vec<String>,
    pub required_cookies: Vec<String>,
    pub native_qr: bool,
}

#[derive(uniffi::Enum)]
pub enum BiliState {
    Waiting,
    Scanned,
    Confirmed,
    Expired,
}

#[derive(uniffi::Record)]
pub struct BiliCode {
    pub login: Arc<BiliLogin>,
    pub side: i32,
    pub modules: Vec<u8>,
}

#[derive(uniffi::Object)]
pub struct QrSession {
    site: SiteId,
    qr: QrLogin,
}

#[derive(uniffi::Record)]
pub struct QrCodeData {
    pub session: Arc<QrSession>,
    pub side: i32,
    pub modules: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum QrPollStatus {
    Waiting,
    Scanned,
    Confirmed,
    Expired,
}

/// 已核验但尚未激活的局域网账号。未调用 `accept_and_save` 时在释放时自动撤销。
#[derive(uniffi::Object)]
pub struct PendingLanAccount {
    site: SiteId,
    source_ip: String,
    display_name: String,
    session: Mutex<Option<AccountSession>>,
}

impl Drop for PendingLanAccount {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.session.lock()
            && let Some(session) = guard.take()
        {
            session.revoke();
        }
    }
}

impl PendingLanAccount {
    pub(super) fn new(source_ip: String, session: AccountSession) -> Arc<Self> {
        Arc::new(Self {
            site: session.site(),
            source_ip,
            display_name: session.name(),
            session: Mutex::new(Some(session)),
        })
    }
}

#[uniffi::export]
impl PendingLanAccount {
    pub fn site(&self) -> String {
        self.site.as_str().to_owned()
    }

    pub fn source_ip(&self) -> String {
        self.source_ip.clone()
    }

    pub fn display_name(&self) -> String {
        self.display_name.clone()
    }

    /// 先加密写入 `vault`，写入成功后再激活内存会话；失败不改变当前登录状态。
    pub fn accept_and_save(
        &self,
        vault: Box<dyn AccountVault>,
    ) -> Result<AccountSnapshot, LiveError> {
        let mut guard = self.session.lock().map_err(|_| LiveError::Storage)?;
        let session = guard.as_ref().ok_or(LiveError::Expired)?;
        let adapter = SiteVaultAdapter {
            site: self.site,
            inner: vault,
        };
        let cancel = std::sync::atomic::AtomicBool::new(false);
        session.save_to(&adapter, &cancel)?;
        let active = guard.take().ok_or(LiveError::Expired)?;
        HUB.set_authenticated(active);
        Ok(snapshot_from_state(self.site, HUB.state(self.site)))
    }
}

pub(crate) fn qr_matrix(payload: &[u8]) -> Result<(i32, Vec<u8>), LiveError> {
    let code = QrCode::new(payload).map_err(|_| LiveError::Malformed)?;
    let side = code.width() + 8;
    let mut modules = vec![0; side * side];
    for y in 0..code.width() {
        for x in 0..code.width() {
            modules[(y + 4) * side + x + 4] = u8::from(code[(x, y)] == Color::Dark);
        }
    }
    Ok((side as i32, modules))
}

#[uniffi::export]
pub fn account_snapshot(site: String) -> Result<AccountSnapshot, LiveError> {
    let site_id = parse_site(&site)?;
    Ok(snapshot_from_state(site_id, HUB.state(site_id)))
}

#[uniffi::export]
pub fn all_account_snapshots() -> Vec<AccountSnapshot> {
    HUB.all_states()
        .into_iter()
        .map(|(site, state)| snapshot_from_state(site, state))
        .collect()
}

#[uniffi::export]
pub fn account_web_config(site: String) -> Result<WebLoginConfig, LiveError> {
    let site_id = parse_site(&site)?;
    let spec = site_id.web_login_spec();
    Ok(WebLoginConfig {
        site: site_id.as_str().to_owned(),
        user_agent: (site_id == SiteId::Douyu)
            .then(|| simple_live_sites::Douyu::WEB_USER_AGENT.to_owned()),
        login_url: spec.login_url.to_owned(),
        qr_login_url: spec.qr_login_url.to_owned(),
        allowed_hosts: spec.allowed_hosts.iter().map(|&s| s.to_owned()).collect(),
        cookie_urls: spec.cookie_urls.iter().map(|&s| s.to_owned()).collect(),
        required_cookies: spec
            .required_cookies
            .iter()
            .map(|&s| s.to_owned())
            .collect(),
        native_qr: spec.native_qr,
    })
}

#[uniffi::export]
pub fn account_validate_cookies(site: String, raw_cookie: String) -> bool {
    SiteId::parse(&site).is_some_and(|site_id| validate_cookie_fields(site_id, &raw_cookie))
}

#[uniffi::export]
pub fn account_sign_out(site: String, vault: Box<dyn AccountVault>) -> Result<(), LiveError> {
    let site_id = parse_site(&site)?;
    let adapter = SiteVaultAdapter {
        site: site_id,
        inner: vault,
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    AccountSession::forget_in(&adapter, &cancel)?;
    HUB.sign_out(site_id);
    if site_id == SiteId::Douyin {
        let _ = douyin_clear_visitor();
    }
    Ok(())
}

#[uniffi::export]
impl SiteRequest {
    /// 只返回临时黑白点阵，二维码地址和查询密钥均由站点层管理。
    pub fn bili_begin(&self) -> Result<BiliCode, LiveError> {
        check(&self.cancel)?;
        let qr = QrLogin::create(&self.cancel)?;
        let (side, modules) = qr_matrix(qr.qr_url().as_bytes())?;
        check(&self.cancel)?;
        Ok(BiliCode {
            login: Arc::new(BiliLogin {
                qr: Some(qr),
                confirmed: Mutex::default(),
            }),
            side,
            modules,
        })
    }

    /// 由扫码页每 3 秒串行调用。取消页面不能自动登录已经返回的旧账号。
    pub fn bili_poll(&self, login: &BiliLogin) -> Result<BiliState, LiveError> {
        check(&self.cancel)?;
        let status = login
            .qr
            .as_ref()
            .ok_or(LiveError::Expired)?
            .poll(&self.cancel)?;
        check(&self.cancel)?;
        Ok(match status {
            LoginPoll::Waiting => BiliState::Waiting,
            LoginPoll::Scanned => BiliState::Scanned,
            LoginPoll::Expired => BiliState::Expired,
            LoginPoll::Confirmed(session) => {
                *login.confirmed.lock().map_err(|_| LiveError::Storage)? = Some(session);
                BiliState::Confirmed
            }
        })
    }

    /// 网页登录和手动提交走同一验证路径，不直接覆盖当前账号。
    pub fn bili_verify_cookie(&self, cookie: Vec<u8>) -> Result<Arc<BiliLogin>, LiveError> {
        let session = Session::from_cookie(SiteId::Bilibili, cookie, &self.cancel)?;
        check(&self.cancel)?;
        Ok(BiliLogin::pending(session))
    }

    pub fn bili_save(&self, vault: Box<dyn BiliVault>) -> Result<(), LiveError> {
        check(&self.cancel)?;
        let session = HUB.session(SiteId::Bilibili).ok_or(LiveError::Expired)?;
        session.save_to(&PlatformVault(vault), &self.cancel)?;
        Ok(())
    }

    /// 验证成功后也只创建待接收会话，页面销毁时由宿主直接关闭。
    pub fn bili_restore(
        &self,
        vault: Box<dyn BiliVault>,
    ) -> Result<Option<Arc<BiliLogin>>, LiveError> {
        let session = Session::restore_with(SiteId::Bilibili, &PlatformVault(vault), &self.cancel)?;
        check(&self.cancel)?;
        Ok(session.map(BiliLogin::pending))
    }

    pub fn bili_forget(&self, vault: Box<dyn BiliVault>) -> Result<(), LiveError> {
        Session::forget_in(&PlatformVault(vault), &self.cancel)?;
        bili_sign_out()
    }

    /// 统一四平台启动恢复：读取加密存储并调用官方只读接口核验，返回最新状态快照。
    pub fn account_restore(
        &self,
        site: String,
        vault: Box<dyn AccountVault>,
        cached_name: Option<String>,
    ) -> Result<AccountSnapshot, LiveError> {
        check(&self.cancel)?;
        let site_id = parse_site(&site)?;
        HUB.set_verifying(site_id, cached_name.clone());
        let adapter = SiteVaultAdapter {
            site: site_id,
            inner: vault,
        };
        match AccountSession::restore_with(site_id, &adapter, &self.cancel) {
            Ok(Some(session)) => {
                check(&self.cancel)?;
                HUB.set_authenticated(session);
                Ok(snapshot_from_state(site_id, HUB.state(site_id)))
            }
            Ok(None) => {
                HUB.sign_out(site_id);
                Ok(snapshot_from_state(site_id, HUB.state(site_id)))
            }
            Err(AccountError::Cancelled) => Err(LiveError::Cancelled),
            Err(err) => {
                HUB.set_failed(site_id, err, cached_name);
                Ok(snapshot_from_state(site_id, HUB.state(site_id)))
            }
        }
    }

    /// 统一 Cookie / WebView 登录：核验通过后先写入加密存储，再激活内存会话。
    pub fn account_login_cookie(
        &self,
        site: String,
        cookie: Vec<u8>,
        vault: Box<dyn AccountVault>,
    ) -> Result<AccountSnapshot, LiveError> {
        check(&self.cancel)?;
        let site_id = parse_site(&site)?;
        let session = AccountSession::from_cookie(site_id, cookie, &self.cancel)?;
        check(&self.cancel)?;
        let adapter = SiteVaultAdapter {
            site: site_id,
            inner: vault,
        };
        session.save_to(&adapter, &self.cancel)?;
        check(&self.cancel)?;
        HUB.set_authenticated(session);
        Ok(snapshot_from_state(site_id, HUB.state(site_id)))
    }

    /// 发起原生扫码登录（当前仅哔哩哔哩支持；其他平台返回 `Unsupported`）。
    pub fn account_qr_begin(&self, site: String) -> Result<QrCodeData, LiveError> {
        check(&self.cancel)?;
        let site_id = parse_site(&site)?;
        if !site_id.supports_native_qr() {
            return Err(LiveError::Unsupported);
        }
        let qr = QrLogin::create(&self.cancel)?;
        let (side, modules) = qr_matrix(qr.qr_url().as_bytes())?;
        check(&self.cancel)?;
        Ok(QrCodeData {
            session: Arc::new(QrSession { site: site_id, qr }),
            side,
            modules,
        })
    }

    /// 轮询原生扫码登录；确认后先写入加密存储再激活内存会话。
    pub fn account_qr_poll(
        &self,
        qr: &QrSession,
        vault: Box<dyn AccountVault>,
    ) -> Result<QrPollStatus, LiveError> {
        check(&self.cancel)?;
        match qr.qr.poll(&self.cancel)? {
            LoginPoll::Waiting => Ok(QrPollStatus::Waiting),
            LoginPoll::Scanned => Ok(QrPollStatus::Scanned),
            LoginPoll::Expired => Ok(QrPollStatus::Expired),
            LoginPoll::Confirmed(session) => {
                check(&self.cancel)?;
                let adapter = SiteVaultAdapter {
                    site: qr.site,
                    inner: vault,
                };
                session.save_to(&adapter, &self.cancel)?;
                check(&self.cancel)?;
                HUB.set_authenticated(session);
                Ok(QrPollStatus::Confirmed)
            }
        }
    }

    /// 刷新并复核当前会话；若内存中无会话则尝试从加密存储读取并核验。
    pub fn account_verify(
        &self,
        site: String,
        vault: Box<dyn AccountVault>,
        cached_name: Option<String>,
    ) -> Result<AccountSnapshot, LiveError> {
        check(&self.cancel)?;
        let site_id = parse_site(&site)?;
        if let Some(session) = HUB.session(site_id) {
            let kept = cached_name.or_else(|| Some(session.name()));
            match session.verify_again(&self.cancel) {
                Ok(_) => {
                    HUB.set_authenticated(session);
                    Ok(snapshot_from_state(site_id, HUB.state(site_id)))
                }
                Err(AccountError::Cancelled) => Err(LiveError::Cancelled),
                Err(err) => {
                    HUB.set_failed(site_id, err, kept);
                    Ok(snapshot_from_state(site_id, HUB.state(site_id)))
                }
            }
        } else {
            self.account_restore(site, vault, cached_name)
        }
    }
}

impl BiliLogin {
    pub(crate) fn pending(session: Session) -> Arc<Self> {
        Arc::new(Self {
            qr: None,
            confirmed: Mutex::new(Some(session)),
        })
    }
}

#[uniffi::export]
impl BiliLogin {
    pub fn display_name(&self) -> Option<String> {
        self.confirmed
            .lock()
            .ok()?
            .as_ref()
            .map(|session| session.name())
    }

    /// 无网络操作，仅在宿主确认页面仍处于前台后调用一次。
    pub fn accept(&self) -> Result<(), LiveError> {
        let session = self
            .confirmed
            .lock()
            .map_err(|_| LiveError::Storage)?
            .take()
            .ok_or(LiveError::Expired)?;
        HUB.set_authenticated(session);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockVault(Option<Vec<u8>>);

    impl BiliVault for MockVault {
        fn load(&self) -> Option<Vec<u8>> {
            self.0.clone()
        }
        fn store(&self, _: Vec<u8>) -> bool {
            false
        }
        fn remove(&self) -> bool {
            false
        }
    }

    struct MockAccountVault(Mutex<Option<Vec<u8>>>, bool);

    impl AccountVault for MockAccountVault {
        fn load(&self, _: String) -> Option<Vec<u8>> {
            self.0.lock().ok()?.clone()
        }
        fn store(&self, _: String, secret: Vec<u8>) -> bool {
            if !self.1 {
                return false;
            }
            if let Ok(mut guard) = self.0.lock() {
                *guard = Some(secret);
                return true;
            }
            false
        }
        fn remove(&self, _: String) -> bool {
            if !self.1 {
                return false;
            }
            if let Ok(mut guard) = self.0.lock() {
                *guard = None;
                return true;
            }
            false
        }
    }

    #[test]
    fn storage_failure_missing_or_malformed_never_activates_an_account() {
        let request = SiteRequest::new();
        let vault = || Box::new(MockVault(None));
        assert!(matches!(
            request.bili_restore(vault()),
            Err(LiveError::Storage)
        ));
        let empty = Box::new(MockVault(Some(Vec::new())));
        assert!(request.bili_restore(empty).unwrap().is_none());
        let invalid = Box::new(MockVault(Some(vec![0; 24])));
        assert!(matches!(
            request.bili_restore(invalid),
            Err(LiveError::Storage)
        ));
        assert_eq!(request.bili_forget(vault()), Err(LiveError::Storage));
        assert_eq!(request.bili_save(vault()), Err(LiveError::Expired));
        request.cancel();
        assert_eq!(request.bili_forget(vault()), Err(LiveError::Cancelled));
        assert!(matches!(
            request.bili_restore(vault()),
            Err(LiveError::Cancelled)
        ));
        assert!(!bili_signed_in());
    }

    #[test]
    fn qr_uses_a_four_module_quiet_zone() {
        let (side, modules) = qr_matrix(b"synthetic").unwrap();
        let side = side as usize;
        assert_eq!(side * side, modules.len());
        assert_eq!(modules[side * 4 + 4], 1);
        for (i, value) in modules.into_iter().enumerate() {
            if !(4..side - 4).contains(&(i % side)) || !(4..side - 4).contains(&(i / side)) {
                assert_eq!(value, 0);
            }
        }
    }

    #[test]
    fn cancelled_login_keeps_guest_without_requesting_a_code() {
        let request = SiteRequest::new();
        request.cancel();
        assert!(matches!(request.bili_begin(), Err(LiveError::Cancelled)));
        assert!(!bili_signed_in());
        assert!(current("huya").unwrap().is_none());
        bili_sign_out().unwrap();
        bili_sign_out().unwrap();
    }

    #[test]
    fn multi_platform_snapshots_web_config_and_restore_states() {
        assert_eq!(all_account_snapshots().len(), 4);
        assert!(account_snapshot("unknown".into()).is_err());

        for site in ["bilibili", "douyu", "huya", "douyin"] {
            let cfg = account_web_config(site.into()).unwrap();
            assert_eq!(cfg.site, site);
            assert_eq!(cfg.user_agent.is_some(), site == "douyu");
            assert!(cfg.login_url.starts_with("https://"));
            assert!(!cfg.allowed_hosts.is_empty());
            assert!(!cfg.cookie_urls.is_empty());
            assert!(!cfg.required_cookies.is_empty());
            assert_eq!(cfg.native_qr, site == "bilibili");
            assert!(!account_validate_cookies(site.into(), "foo=bar".into()));
        }
        assert!(account_validate_cookies(
            "bilibili".into(),
            "SESSDATA=sample".into()
        ));
        assert!(account_validate_cookies(
            "douyu".into(),
            "acf_uid=1; acf_auth=ok".into()
        ));
        assert!(account_validate_cookies(
            "douyu".into(),
            "m_uid=42; dy_did=fixture; dy_did=fixture; acf_jwt_token=a.b.c".into()
        ));

        let req = SiteRequest::new();
        assert!(matches!(
            req.account_qr_begin("douyu".into()),
            Err(LiveError::Unsupported)
        ));

        // 恢复遇到存储不可用时进入 StorageUnavailable 并保留缓存昵称
        let unavailable = req
            .account_restore(
                "douyu".into(),
                Box::new(MockAccountVault(Mutex::new(None), false)),
                Some("斗鱼用户".into()),
            )
            .unwrap();
        assert_eq!(unavailable.state, AccountStateKind::StorageUnavailable);
        assert_eq!(unavailable.display_name.as_deref(), Some("斗鱼用户"));

        // 空保存项回退 LoggedOut
        let empty = req
            .account_restore(
                "douyu".into(),
                Box::new(MockAccountVault(Mutex::new(Some(Vec::new())), true)),
                None,
            )
            .unwrap();
        assert_eq!(empty.state, AccountStateKind::LoggedOut);

        // 抖音访客 ttwid 可离线验证并保存
        let visitor = req
            .account_login_cookie(
                "douyin".into(),
                b"ttwid=synthetic%7Cok".to_vec(),
                Box::new(MockAccountVault(Mutex::new(None), true)),
            )
            .unwrap();
        assert_eq!(visitor.state, AccountStateKind::Authenticated);
        assert!(visitor.visitor_only);
        assert!(live_site("douyin").is_ok());
        for _ in 0..2 {
            let refreshed = req
                .account_verify(
                    "douyin".into(),
                    Box::new(MockAccountVault(Mutex::new(None), false)),
                    None,
                )
                .unwrap();
            assert_eq!(refreshed.state, AccountStateKind::Authenticated);
            assert!(current("douyin").unwrap().unwrap().is_active());
        }

        // 退出同时清除存储与状态
        account_sign_out(
            "douyin".into(),
            Box::new(MockAccountVault(Mutex::new(Some(vec![1])), true)),
        )
        .unwrap();
        assert_eq!(
            account_snapshot("douyin".into()).unwrap().state,
            AccountStateKind::LoggedOut
        );
    }
}
