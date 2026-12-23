//! 访客为默认身份。只有账号页仍有效并接收确认结果时才切换当前账号。
//! 默认仅内存登录。用户显式选择保存或恢复时才调用平台安全存储适配器。
use crate::{LiveError, SiteRequest, check};
use qrcode::{Color, QrCode};
use simple_live_sites::account::{AccountError, LoginPoll, QrLogin, Session, Vault, VaultSecret};
use std::sync::{Arc, Mutex};

static ACTIVE: Mutex<Option<Session>> = Mutex::new(None);
static DOUYIN_VISITOR: Mutex<Option<simple_live_sites::Douyin>> = Mutex::new(None);

pub(super) fn current_visitor(site: &str) -> Result<Option<simple_live_sites::Douyin>, LiveError> {
    if site != "douyin" {
        return Ok(None);
    }
    Ok(DOUYIN_VISITOR
        .lock()
        .map_err(|_| LiveError::Storage)?
        .clone())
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
            AccountError::Storage => Self::Storage,
            AccountError::Network => Self::Network,
            AccountError::Timeout => Self::Timeout,
        }
    }
}

pub(super) fn current(site: &str) -> Result<Option<Session>, LiveError> {
    if site != "bilibili" {
        return Ok(None);
    }
    Ok(ACTIVE.lock().map_err(|_| LiveError::Storage)?.clone())
}

#[uniffi::export]
pub fn bili_signed_in() -> bool {
    ACTIVE.lock().is_ok_and(|active| active.is_some())
}

#[uniffi::export]
pub fn bili_display_name() -> Option<String> {
    ACTIVE
        .lock()
        .ok()?
        .as_ref()
        .map(|session| session.name().to_owned())
}

#[uniffi::export]
pub fn bili_sign_out() -> Result<(), LiveError> {
    if let Some(previous) = ACTIVE.lock().map_err(|_| LiveError::Storage)?.take() {
        previous.revoke();
    }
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
        let session = Session::from_cookie(cookie, &self.cancel)?;
        check(&self.cancel)?;
        Ok(BiliLogin::pending(session))
    }

    pub fn bili_save(&self, vault: Box<dyn BiliVault>) -> Result<(), LiveError> {
        check(&self.cancel)?;
        let session = current("bilibili")?.ok_or(LiveError::Expired)?;
        session.save_to(&PlatformVault(vault), &self.cancel)?;
        Ok(())
    }

    /// 验证成功后也只创建待接收会话，页面销毁时由宿主直接关闭。
    pub fn bili_restore(
        &self,
        vault: Box<dyn BiliVault>,
    ) -> Result<Option<Arc<BiliLogin>>, LiveError> {
        let session = Session::restore_with(&PlatformVault(vault), &self.cancel)?;
        check(&self.cancel)?;
        Ok(session.map(BiliLogin::pending))
    }

    pub fn bili_forget(&self, vault: Box<dyn BiliVault>) -> Result<(), LiveError> {
        Session::forget_in(&PlatformVault(vault), &self.cancel)?;
        bili_sign_out()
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
            .map(|session| session.name().to_owned())
    }

    /// 无网络操作，仅在宿主确认页面仍处于前台后调用一次。
    pub fn accept(&self) -> Result<(), LiveError> {
        let session = self
            .confirmed
            .lock()
            .map_err(|_| LiveError::Storage)?
            .take()
            .ok_or(LiveError::Expired)?;
        let mut active = ACTIVE.lock().map_err(|_| LiveError::Storage)?;
        if let Some(previous) = active.replace(session) {
            previous.revoke();
        }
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
}
