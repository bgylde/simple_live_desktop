//! 线程安全的进程级四平台账号中心，供桌面端多窗口和 UniFFI 共享。
use super::{AccountError, AccountSession, AccountState, SiteId};
use crate::{LiveSite, authenticated_site};
use std::{
    collections::BTreeMap,
    sync::{Arc, RwLock},
};

#[derive(Default)]
struct Inner {
    sessions: BTreeMap<SiteId, AccountSession>,
    states: BTreeMap<SiteId, AccountState>,
}

#[derive(Clone, Default)]
pub struct AccountHub(Arc<RwLock<Inner>>);

impl AccountHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn session(&self, site: SiteId) -> Option<AccountSession> {
        self.0
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .sessions
            .get(&site)
            .cloned()
    }

    pub fn state(&self, site: SiteId) -> AccountState {
        self.0
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .states
            .get(&site)
            .cloned()
            .unwrap_or(AccountState::LoggedOut)
    }

    pub fn all_states(&self) -> [(SiteId, AccountState); 4] {
        let guard = self.0.read().unwrap_or_else(|e| e.into_inner());
        SiteId::ALL.map(|site| {
            let state = guard
                .states
                .get(&site)
                .cloned()
                .unwrap_or(AccountState::LoggedOut);
            (site, state)
        })
    }

    pub fn set_verifying(&self, site: SiteId, cached_name: Option<String>) {
        let mut guard = self.0.write().unwrap_or_else(|e| e.into_inner());
        if !guard.sessions.contains_key(&site) {
            guard
                .states
                .insert(site, AccountState::Verifying { cached_name });
        }
    }

    pub fn set_authenticated(&self, session: AccountSession) {
        let site = session.site();
        let mut guard = self.0.write().unwrap_or_else(|e| e.into_inner());
        // 核验期间可能已经退出或切换账号，不能用迟到的结果恢复已撤销的会话。
        if !session.is_active() {
            return;
        }
        // 刷新验证返回的是共享同一份凭据的副本。只有换成新会话才撤销旧凭据。
        if let Some(old) = guard.sessions.get(&site)
            && !Arc::ptr_eq(&old.credential, &session.credential)
        {
            old.revoke();
        }
        let profile = session.profile();
        guard.sessions.insert(site, session);
        guard
            .states
            .insert(site, AccountState::Authenticated(profile));
    }

    pub fn set_failed(&self, site: SiteId, err: AccountError, cached_name: Option<String>) {
        let mut guard = self.0.write().unwrap_or_else(|e| e.into_inner());
        let next = if err == AccountError::Expired {
            if let Some(old) = guard.sessions.remove(&site) {
                old.revoke();
            }
            AccountState::Expired { cached_name }
        } else if err == AccountError::Storage {
            if let Some(old) = guard.sessions.remove(&site) {
                old.revoke();
            }
            AccountState::StorageUnavailable { cached_name }
        } else if err.is_transient()
            || (site == SiteId::Douyu
                && matches!(err, AccountError::Forbidden | AccountError::Malformed))
        {
            let kept_name = cached_name.or_else(|| {
                guard
                    .states
                    .get(&site)
                    .and_then(|s| s.cached_name().map(str::to_owned))
            });
            AccountState::PendingRetry {
                cached_name: kept_name,
                reason: err,
            }
        } else {
            if let Some(old) = guard.sessions.remove(&site) {
                old.revoke();
            }
            AccountState::Expired { cached_name }
        };
        guard.states.insert(site, next);
    }

    pub fn sign_out(&self, site: SiteId) {
        let mut guard = self.0.write().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = guard.sessions.remove(&site) {
            old.revoke();
        }
        guard.states.insert(site, AccountState::LoggedOut);
    }

    pub fn live_site(&self, site: SiteId) -> Arc<dyn LiveSite> {
        authenticated_site(site, self.session(site))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AccountProfile, SiteError, account::normalize_cookie};
    use std::sync::atomic::AtomicBool;

    fn douyu_session() -> AccountSession {
        let site = SiteId::Douyu;
        AccountSession::new(
            site,
            AccountProfile {
                site,
                user_id: "42".into(),
                display_name: "测试账号".into(),
                visitor_only: false,
                verified_at: 1,
            },
            normalize_cookie(site, "acf_uid=42; acf_auth=fixture").unwrap(),
        )
    }

    #[test]
    fn douyu_reverification_keeps_playback_active_until_replaced_or_signed_out() {
        let hub = AccountHub::new();
        let site = SiteId::Douyu;
        hub.set_authenticated(douyu_session());
        let playback = hub.live_site(site);
        let verified = hub.session(site).unwrap();
        hub.set_authenticated(verified.clone());
        assert!(hub.session(site).unwrap().header_value().is_ok());
        // 用已取消的请求检查播放入口是否通过会话检查，不访问外网。
        let stop = AtomicBool::new(true);
        assert_eq!(
            playback.open_room("321", &stop).err(),
            Some(SiteError::Cancelled)
        );

        let replacement = douyu_session();
        hub.set_authenticated(replacement.clone());
        assert!(!verified.is_active());
        assert_eq!(
            playback.open_room("321", &stop).err(),
            Some(SiteError::Expired)
        );
        hub.set_authenticated(verified);
        assert!(replacement.is_active());
        hub.sign_out(site);
        assert!(!replacement.is_active());
        hub.set_authenticated(replacement);
        assert_eq!(hub.state(site), AccountState::LoggedOut);
    }

    #[test]
    fn douyu_temporary_verification_failure_is_not_logout() {
        let hub = AccountHub::new();
        let site = SiteId::Douyu;
        let session = douyu_session();
        hub.set_authenticated(session.clone());
        for reason in [
            AccountError::Forbidden,
            AccountError::Malformed,
            AccountError::RateLimited,
        ] {
            hub.set_failed(site, reason, None);
            assert!(hub.state(site).needs_retry());
            assert!(hub.session(site).unwrap().is_active());
        }
        hub.set_failed(site, AccountError::Expired, None);
        assert!(!session.is_active());
        assert!(hub.session(site).is_none());
    }
}
