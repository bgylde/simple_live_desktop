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
        let profile = session.profile();
        let mut guard = self.0.write().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = guard.sessions.insert(site, session) {
            old.revoke();
        }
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
        } else if err.is_transient() {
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
