//! 统一局域网双向同步与 WebDAV 云端同步协调器。
//! 离开局域网同步页立即停止监听，同时保留 WebDAV 加密存储与自动同步调度状态。
use super::*;
use actions::Action;
use gpui::{ClipboardItem, KeyDownEvent};
use qrcode::QrCode;
use simple_live_sites::SiteId;
use simple_live_store::{List, Preview, Store, SyncScope};
use simple_live_sync::{
    engine::webdav::{WebDavConfig, WebDavSyncMode},
    lan::{
        self, Device, Incoming, Kind, LanAccountPullInfo, LanApprovalInfo, LanSyncMode, Session,
    },
    webdav,
};
use std::{collections::VecDeque, net::Ipv4Addr};
use zeroize::Zeroizing;

mod transfer;
mod view;

const DAV_LEGACY_SETTING: &str = "sync.webdav.v1";
const DAV_SETTING_V2: &str = "sync.webdav.v2";
const LAN_ASK_SETTING: &str = "sync.lan.ask_before_write";

fn load_dav_config(store: &Store) -> (WebDavConfig, bool) {
    if let Ok(Some(text)) = store.setting(DAV_SETTING_V2)
        && let Ok(cfg) = serde_json::from_str::<WebDavConfig>(&text)
        && webdav::credential_target(&cfg.url).is_ok()
    {
        return (cfg, false);
    }
    if let Ok(Some(text)) = store.setting(DAV_LEGACY_SETTING)
        && let Ok((url, auth)) = serde_json::from_str::<(String, bool)>(&text)
        && webdav::credential_target(&url).is_ok()
    {
        return (
            WebDavConfig {
                url,
                ..Default::default()
            },
            auth,
        );
    }
    (WebDavConfig::default(), false)
}

fn save_dav_config_db(store: &Store, cfg: &WebDavConfig) -> Result<(), String> {
    let text = serde_json::to_string(cfg).map_err(|_| "无法编码 WebDAV 配置")?;
    store
        .set_setting(DAV_SETTING_V2, &text)
        .map_err(|_| "无法保存 WebDAV 配置".into())
}

#[derive(Default, Clone, Copy, Eq, PartialEq)]
pub(super) enum Mode {
    #[default]
    File,
    Lan,
    Dav,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Url,
    DavUser,
    DavPass,
    Address,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    Mode(Mode),
    Edit(Field),
    Submit,
    Cancel,
    SaveDavForm,
    EditDav,
    CancelDavEdit,
    DavSyncNow,
    DavToggleStart,
    DavToggleChange,
    DavToggleMore,
    DavPushOverwrite,
    DavPullOverwrite,
    DavConfirmLegacyExtra,
    DavSaveOriginal,
    DavDownloadZip,
    DavClear,
    ToggleAskBeforeWrite,
    ToggleScope(List),
    ToggleLanMore,
    Refresh,
    Connect(Ipv4Addr),
    Disconnect,
    Copy,
    Qr,
    Decline,
    Receive,
    ApproveSync(bool),
    ApproveAccountPull(bool),
    LanSyncV2(LanSyncMode),
    SendAccount(SiteId),
    PullAccount(SiteId),
    DeliverAccount(SiteId),
    AcceptAccount,
    SendWebDavConfig,
    DeliverWebDavConfig,
    AcceptWebDavConfig,
    Merge(bool),
    Overlay,
    Undo,
}

struct Plan {
    incoming: Preview,
    kind: Kind,
    requested_replace: bool,
    source: String,
}

enum Completed {
    DavLoaded(WebDavConfig, bool, bool),
    DavSaved(WebDavConfig, &'static str),
    DavCleared,
    DavSynced {
        summary: String,
        at_ms: i64,
        local_changed: bool,
        seq: u64,
    },
    DavLegacyConfirm(String, Vec<u8>),
    Listening(Session),
    Connected(Device),
    Account(String, simple_live_sites::account::Session),
    Preview(Option<Box<Plan>>, String),
    Synced(String, bool),
    Done(String),
}

pub(super) struct Remote {
    mode: Mode,
    pub field: Option<Field>,
    saved_input: Option<search::Search>,

    // 持久化 WebDAV 配置与加密凭据句柄（leave_page 不清除）
    dav_vault: Option<Arc<webdav::SealedWebDavStore>>,
    dav_config: WebDavConfig,
    dav_legacy_auth: bool,
    dav_loaded: bool,
    dav_editing: bool,
    dav_more: bool,
    dav_draft_url: String,
    dav_draft_user: String,
    dav_draft_pw: Zeroizing<String>,
    dav_legacy_confirm: Option<(String, Vec<u8>)>,
    dav_single_list: List,

    // 自动同步协调
    auto_sync_task: Option<gpui::Task<()>>,
    auto_sync_in_flight: bool,
    last_synced_seq: u64,

    // 局域网同步（离开页立即停止）
    session: Option<Session>,
    listener: Option<gpui::Task<()>>,
    lan_ask_before_write: Arc<AtomicBool>,
    lan_scope: SyncScope,
    lan_more: bool,
    devices: Vec<Device>,
    peer: Option<Device>,
    qr: Option<Arc<QrCode>>,
    inbox: VecDeque<Incoming>,
    lan_approval: Option<LanApprovalInfo>,
    lan_account_pull: Option<LanAccountPullInfo>,

    pending: Pending,
    note: String,
    can_undo_note: bool,
    plan: Option<Box<Plan>>,
    pending_account: Option<(String, simple_live_sites::account::Session)>,
    pending_webdav_cfg: Option<(String, lan::IncomingWebDavConfig)>,
    confirm: Option<Command>,
}

impl Default for Remote {
    fn default() -> Self {
        Self {
            mode: Mode::File,
            field: None,
            saved_input: None,
            dav_vault: None,
            dav_config: WebDavConfig::default(),
            dav_legacy_auth: false,
            dav_loaded: false,
            dav_editing: false,
            dav_more: false,
            dav_draft_url: String::new(),
            dav_draft_user: String::new(),
            dav_draft_pw: Zeroizing::new(String::new()),
            dav_legacy_confirm: None,
            dav_single_list: List::Favorites,
            auto_sync_task: None,
            auto_sync_in_flight: false,
            last_synced_seq: 0,
            session: None,
            listener: None,
            lan_ask_before_write: Arc::new(AtomicBool::new(false)),
            lan_scope: SyncScope::ALL,
            lan_more: false,
            devices: Vec::new(),
            peer: None,
            qr: None,
            inbox: VecDeque::new(),
            lan_approval: None,
            lan_account_pull: None,
            pending: Pending::default(),
            note: String::new(),
            can_undo_note: false,
            plan: None,
            pending_account: None,
            pending_webdav_cfg: None,
            confirm: None,
        }
    }
}

fn label(kind: Kind) -> &'static str {
    match kind {
        Kind::History => "观看历史",
        Kind::Favorites => "关注与标签",
        Kind::Tags => "关注标签",
        Kind::Keywords => "屏蔽词",
        Kind::BiliAccount => "哔哩哔哩账号",
        Kind::DouyuAccount => "斗鱼账号",
        Kind::HuyaAccount => "虎牙账号",
        Kind::DouyinAccount => "抖音账号",
        Kind::WebDavConfig => "WebDAV 配置",
    }
}

impl Remote {
    pub(super) fn init_webdav(&mut self, data_dir: Option<PathBuf>) {
        self.dav_vault = data_dir.map(|dir| Arc::new(webdav::SealedWebDavStore::open_system(&dir)));
    }

    pub(super) fn has_dav_config(&self) -> bool {
        !self.dav_config.url.is_empty()
    }

    fn clear_draft_secrets(&mut self) {
        self.dav_draft_pw = Zeroizing::new(String::new());
    }

    fn stop_lan(&mut self) {
        self.session = None;
        self.listener = None;
        self.devices.clear();
        self.peer = None;
        self.qr = None;
        self.inbox.clear();
        self.lan_approval = None;
        if let Some((_, session)) = self.pending_account.take() {
            session.revoke();
        }
        self.pending_webdav_cfg = None;
    }

    /// 离开同步页：停止局域网监听与前台任务，清空未确认凭据/预览，但保留 WebDAV 配置和自动同步状态。
    pub(super) fn leave_page(&mut self) {
        self.pending.cancel();
        self.stop_lan();
        self.clear_draft_secrets();
        self.dav_editing = false;
        self.dav_legacy_confirm = None;
        self.plan = None;
        self.confirm = None;
        self.field = None;
        self.saved_input = None;
        self.note.clear();
        self.can_undo_note = false;
    }

    fn switch_mode(&mut self, mode: Mode) {
        self.pending.cancel();
        self.stop_lan();
        self.clear_draft_secrets();
        self.dav_editing = false;
        self.dav_legacy_confirm = None;
        self.plan = None;
        self.confirm = None;
        self.note.clear();
        self.can_undo_note = false;
        self.mode = mode;
    }

    fn poll(&mut self) -> (bool, Vec<lan::LanSyncedEvent>) {
        let Some(session) = &self.session else {
            return (false, Vec::new());
        };
        let devices = session.devices();
        let mut changed = self.devices != devices;
        if changed {
            self.devices = devices;
        }
        while self.inbox.len() < 16 {
            let Some(item) = session.try_recv() else {
                break;
            };
            self.inbox.push_back(item);
            changed = true;
        }
        let approval = session.peek_approval();
        if self.lan_approval.is_some() != approval.is_some()
            || self
                .lan_approval
                .as_ref()
                .zip(approval.as_ref())
                .is_some_and(|(a, b)| a.source != b.source || a.mode != b.mode)
        {
            self.lan_approval = approval;
            changed = true;
        }
        let pull = session.peek_account_pull();
        if self.lan_account_pull.is_some() != pull.is_some()
            || self
                .lan_account_pull
                .as_ref()
                .zip(pull.as_ref())
                .is_some_and(|(a, b)| a.source != b.source || a.site != b.site)
        {
            self.lan_account_pull = pull;
            changed = true;
        }
        let events = session.poll_synced_events();
        if !events.is_empty() {
            changed = true;
        }
        (changed, events)
    }

    fn take_incoming(&mut self) -> Option<(Incoming, Option<Vec<u8>>)> {
        let item = self.inbox.pop_front()?;
        let tags = if item.kind == Kind::Favorites
            && self.inbox.front().is_some_and(|t| {
                t.kind == Kind::Tags && t.source == item.source && t.overlay == item.overlay
            }) {
            self.inbox
                .pop_front()
                .map(|mut t| std::mem::take(&mut t.data))
        } else {
            None
        };
        Some((item, tags))
    }

    fn addresses(&self) -> Vec<String> {
        self.session
            .iter()
            .filter(|s| s.receiving())
            .flat_map(|s| s.addresses())
            .map(ToString::to_string)
            .collect()
    }

    fn cancel(&mut self) {
        self.pending.cancel();
        self.note.clear();
        self.can_undo_note = false;
        if self.confirm.take().is_some() {
            return;
        }
        if let Some((_, session)) = self.pending_account.take() {
            session.revoke();
            return;
        }
        if self.pending_webdav_cfg.take().is_some() {
            return;
        }
        if self.dav_legacy_confirm.take().is_some() {
            return;
        }
        self.plan = None;
        self.qr = None;
    }

    fn is_dav_zip(&self) -> bool {
        let lower = self.dav_config.url.to_ascii_lowercase();
        lower.ends_with(".zip") || (!lower.is_empty() && !lower.ends_with(".json"))
    }
}

impl Home {
    pub(super) fn sync_mode(&self) -> Mode {
        self.remote.mode
    }

    pub(super) fn close_remote_editor(&mut self) {
        let active = self.remote.field.take();
        if let Some(field) = active {
            match field {
                Field::Url => self.remote.dav_draft_url = self.input.value(),
                Field::DavUser => self.remote.dav_draft_user = self.input.value(),
                Field::DavPass => {
                    let pw = self.input.take_secret();
                    self.remote.dav_draft_pw = pw;
                }
                Field::Address => {}
            }
        }
        if let Some(saved) = self.remote.saved_input.take() {
            self.input = saved;
        }
    }

    fn edit_remote(&mut self, field: Field, w: &mut Window, cx: &mut Context<Self>) {
        self.expanded = false;
        self.close_remote_editor();
        self.remote.field = Some(field);
        self.remote.note.clear();
        let mut input = if field == Field::DavPass {
            search::Search::secret(cx.focus_handle(), 4096)
        } else {
            search::Search::new(cx.focus_handle())
        };
        match field {
            Field::Url => input.insert(&self.remote.dav_draft_url),
            Field::DavUser => input.insert(&self.remote.dav_draft_user),
            Field::DavPass => {
                if !self.remote.dav_draft_pw.is_empty() {
                    input.insert(&self.remote.dav_draft_pw);
                }
            }
            Field::Address => {}
        }
        input.focus.focus(w, cx);
        self.remote.saved_input = Some(std::mem::replace(&mut self.input, input));
    }

    pub(super) fn startup_webdav_sync(&mut self, cx: &mut Context<Self>) {
        if self.offline || self.remote.dav_vault.is_none() {
            return;
        }
        let db = self.db.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let Ok(guard) = db.lock() else {
                        return (WebDavConfig::default(), false, false, 0);
                    };
                    let (cfg, legacy) = load_dav_config(&guard);
                    let ask = guard.setting(LAN_ASK_SETTING).ok().flatten().as_deref() == Some("1");
                    let seq = guard.local_change_seq().unwrap_or(0);
                    (cfg, legacy, ask, seq)
                })
                .await;
            let _ = this.update(cx, |h, cx| {
                let (cfg, legacy, ask, seq) = loaded;
                h.remote.dav_config = cfg.clone();
                h.remote.dav_legacy_auth = legacy;
                h.remote.dav_loaded = true;
                h.remote.lan_ask_before_write.store(ask, Ordering::Release);
                h.remote.last_synced_seq = seq;
                if cfg.auto_on_start && !cfg.url.is_empty() {
                    h.run_background_webdav_sync(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 本地关注、分组、历史或屏蔽词变更后调用；开启「变更后自动同步」时防抖 8 秒静默执行。
    pub(super) fn schedule_auto_sync(&mut self, cx: &mut Context<Self>) {
        if self.offline
            || !self.remote.dav_config.auto_on_change
            || self.remote.dav_config.url.is_empty()
            || self.remote.dav_vault.is_none()
        {
            return;
        }
        self.remote.auto_sync_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(8))
                .await;
            let _ = this.update(cx, |h, cx| {
                h.remote.auto_sync_task = None;
                h.run_background_webdav_sync(cx);
            });
        }));
    }

    fn run_background_webdav_sync(&mut self, cx: &mut Context<Self>) {
        if self.offline
            || self.remote.auto_sync_in_flight
            || self.remote.dav_config.url.is_empty()
            || self.remote.dav_vault.is_none()
        {
            return;
        }
        let db = self.db.clone();
        let vault = self.remote.dav_vault.clone();
        let url = self.remote.dav_config.url.clone();
        let username = self.remote.dav_config.username.clone();
        let legacy_auth = self.remote.dav_legacy_auth;
        let last_seq = self.remote.last_synced_seq;
        self.remote.auto_sync_in_flight = true;

        cx.spawn(async move |this, cx| {
            let stop = AtomicBool::new(false);
            let res = cx
                .background_executor()
                .spawn(async move {
                    let cur_seq = db
                        .lock()
                        .ok()
                        .and_then(|s| s.local_change_seq().ok())
                        .unwrap_or(0);
                    if cur_seq == last_seq && last_seq > 0 {
                        // 即使本地没新变更，仍允许启动时拉取远端更新
                    }
                    let outcome = transfer::dav_sync(
                        db.clone(),
                        vault,
                        url,
                        username,
                        legacy_auth,
                        WebDavSyncMode::Bidirectional,
                        false,
                        None,
                        &stop,
                    );
                    if let Ok(Completed::DavSynced {
                        ref summary, at_ms, ..
                    }) = outcome
                        && let Ok(guard) = db.lock()
                    {
                        let (mut cfg, _) = load_dav_config(&guard);
                        if !cfg.url.is_empty() {
                            cfg.last_sync_at_ms = at_ms;
                            cfg.last_sync_summary = summary.clone();
                            let _ = save_dav_config_db(&guard, &cfg);
                        }
                    }
                    outcome
                })
                .await;
            let _ = this.update(cx, |h, cx| {
                h.remote.auto_sync_in_flight = false;
                if let Ok(Completed::DavSynced {
                    summary,
                    at_ms,
                    local_changed,
                    seq,
                }) = res
                {
                    h.remote.dav_config.last_sync_at_ms = at_ms;
                    h.remote.dav_config.last_sync_summary = summary;
                    h.remote.last_synced_seq = seq;
                    if local_changed && h.page.library() {
                        h.refresh(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn remote_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.page != Page::Sync || self.offline {
            return false;
        }
        if self.remote.field.is_none() {
            if event.keystroke.key == "escape" && !event.is_held && !self.input.focus.is_focused(w)
            {
                let r = &self.remote;
                let cmd = if r.plan.is_some()
                    || r.pending_account.is_some()
                    || r.pending_webdav_cfg.is_some()
                    || r.dav_legacy_confirm.is_some()
                    || r.confirm.is_some()
                    || r.pending.busy()
                {
                    Command::Cancel
                } else if r.qr.is_some() {
                    Command::Qr
                } else {
                    return false;
                };
                self.handle(Action::Remote(cmd), w, cx);
                return true;
            }
            return false;
        }
        if !self.input.focus.is_focused(w) {
            return false;
        }
        if self.input.composing() {
            return true;
        }
        match event.keystroke.key.as_str() {
            "enter" if !event.is_held => self.handle(Action::Remote(Command::Submit), w, cx),
            "escape" => self.handle(Action::Remote(Command::Cancel), w, cx),
            _ => {
                if self.edit_key(event, w, cx) {
                    cx.stop_propagation();
                }
            }
        }
        true
    }

    pub(super) fn remote_action(&mut self, cmd: Command, w: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Sync || self.exchange.busy {
            return;
        }
        if let Command::Mode(mode) = cmd {
            if mode == self.sync_mode() {
                if self.remote.field.is_some() {
                    self.input.focus.focus(w, cx);
                }
                return;
            }
            self.close_remote_editor();
            self.exchange.clear();
            self.navigation.sync_scroll.set_offset(Default::default());
            self.remote.switch_mode(mode);
            if !self.offline && mode == Mode::Lan {
                self.start_lan_session(cx);
            } else if !self.offline && mode == Mode::Dav && !self.remote.dav_loaded {
                self.job(cx, |db, _| {
                    let db = db.lock().map_err(|_| "数据库不可用")?;
                    let (cfg, legacy) = load_dav_config(&db);
                    let ask = db.setting(LAN_ASK_SETTING).ok().flatten().as_deref() == Some("1");
                    Ok(Completed::DavLoaded(cfg, legacy, ask))
                });
            }
            return;
        }
        if self.offline || self.sync_mode() == Mode::File {
            return;
        }
        if cmd == Command::Cancel {
            self.close_remote_editor();
            self.remote.cancel();
            return;
        }
        if cmd == Command::Undo {
            self.job(cx, |db, _| {
                let mut guard = db.lock().map_err(|_| "数据库不可用")?;
                let n = guard.undo_exchange().map_err(|_| "无法撤销上次同步")?;
                Ok(Completed::Synced(
                    if n == 0 {
                        "没有可撤销的更改".into()
                    } else {
                        format!("已撤销并还原 {n} 项")
                    },
                    n > 0,
                ))
            });
            return;
        }
        if self.remote.pending.busy() {
            return;
        }
        if cmd == Command::Submit {
            let field = self.remote.field;
            if field == Some(Field::Address) {
                let value = self.input.value();
                self.close_remote_editor();
                self.connect_peer(value, cx);
            } else {
                self.close_remote_editor();
            }
            return;
        }
        if self.remote.field.is_some() {
            return;
        }
        let dav = self.remote.mode == Mode::Dav;
        match cmd {
            Command::Edit(field) => self.edit_remote(field, w, cx),
            Command::EditDav if dav => {
                self.remote.dav_editing = true;
                self.remote.dav_draft_url = self.remote.dav_config.url.clone();
                self.remote.dav_draft_user = self.remote.dav_config.username.clone();
                self.remote.dav_draft_pw = Zeroizing::new(String::new());
                self.remote.note.clear();
            }
            Command::CancelDavEdit if dav => {
                self.remote.dav_editing = false;
                self.remote.clear_draft_secrets();
                self.remote.note.clear();
            }
            Command::SaveDavForm if dav => {
                let raw_url = self.remote.dav_draft_url.trim().to_owned();
                let user = self.remote.dav_draft_user.trim().to_owned();
                let pw =
                    std::mem::replace(&mut self.remote.dav_draft_pw, Zeroizing::new(String::new()));
                let Ok(url) = webdav::address(&raw_url) else {
                    self.remote.note = webdav::Error::InvalidAddress.to_string();
                    self.remote.dav_draft_pw = pw;
                    return;
                };
                if user.is_empty() != pw.is_empty() {
                    self.remote.note = "匿名访问请将用户名和密码同时留空".into();
                    self.remote.dav_draft_pw = pw;
                    return;
                }
                let vault = self.remote.dav_vault.clone();
                let mut next_cfg = self.remote.dav_config.clone();
                next_cfg.url = url.clone();
                next_cfg.username = user.clone();
                self.job(cx, move |db, stop| {
                    let normalized = webdav::test_connection(&url, &user, pw.as_bytes(), stop)
                        .map_err(|e| e.to_string())?;
                    if let Some(store) = vault.as_deref() {
                        store.save(&normalized, &user, &pw)?;
                    }
                    let mut cfg = next_cfg;
                    cfg.url = normalized;
                    let guard = db.lock().map_err(|_| "数据库不可用")?;
                    save_dav_config_db(&guard, &cfg)?;
                    Ok(Completed::DavSaved(cfg, "已连接并加密保存 WebDAV 配置"))
                });
            }
            Command::DavSyncNow if dav => {
                self.start_dav_sync(WebDavSyncMode::Bidirectional, false, cx)
            }
            Command::DavConfirmLegacyExtra if dav => {
                self.remote.dav_legacy_confirm = None;
                self.start_dav_sync(WebDavSyncMode::Bidirectional, true, cx);
            }
            Command::DavSaveOriginal if dav => {
                let Some((_, raw)) = self.remote.dav_legacy_confirm.clone() else {
                    return;
                };
                let prompt = cx.prompt_for_new_path(
                    &std::env::home_dir().unwrap_or_default(),
                    Some("legacy_backup.zip"),
                );
                cx.spawn(async move |this, cx| {
                    let Some(path) = prompt.await.ok().and_then(Result::ok).flatten() else {
                        return;
                    };
                    let ok = cx
                        .background_executor()
                        .spawn(async move { std::fs::write(&path, &raw).is_ok() })
                        .await;
                    let _ = this.update(cx, |h, cx| {
                        h.remote.note = if ok {
                            "已另存旧版原始备份".into()
                        } else {
                            "保存旧版备份失败".into()
                        };
                        cx.notify();
                    });
                })
                .detach();
            }
            Command::DavPushOverwrite if dav => {
                if self.remote.confirm != Some(cmd) {
                    self.remote.confirm = Some(cmd);
                    return;
                }
                self.remote.confirm = None;
                self.start_dav_sync(WebDavSyncMode::PushOverwrite, true, cx);
            }
            Command::DavPullOverwrite if dav => {
                if self.remote.confirm != Some(cmd) {
                    self.remote.confirm = Some(cmd);
                    return;
                }
                self.remote.confirm = None;
                self.start_dav_sync(WebDavSyncMode::PullOverwrite, true, cx);
            }
            Command::DavDownloadZip if dav => {
                let vault = self.remote.dav_vault.clone();
                let url = self.remote.dav_config.url.clone();
                let username = self.remote.dav_config.username.clone();
                let legacy = self.remote.dav_legacy_auth;
                let prompt = cx.prompt_for_new_path(
                    &std::env::home_dir().unwrap_or_default(),
                    Some("remote_backup.zip"),
                );
                cx.spawn(async move |this, cx| {
                    let Some(path) = prompt.await.ok().and_then(Result::ok).flatten() else {
                        return;
                    };
                    let _ = this.update(cx, |h, cx| {
                        h.job(cx, move |_, stop| {
                            transfer::dav_download_save(vault, url, username, legacy, path, stop)
                        });
                    });
                })
                .detach();
            }
            Command::DavToggleStart if dav => {
                self.remote.dav_config.auto_on_start = !self.remote.dav_config.auto_on_start;
                self.persist_dav_config(cx);
            }
            Command::DavToggleChange if dav => {
                self.remote.dav_config.auto_on_change = !self.remote.dav_config.auto_on_change;
                self.persist_dav_config(cx);
            }
            Command::DavToggleMore if dav => {
                self.remote.dav_more = !self.remote.dav_more;
            }
            Command::DavClear if dav => {
                if self.remote.confirm != Some(cmd) {
                    self.remote.confirm = Some(cmd);
                    return;
                }
                self.remote.confirm = None;
                let vault = self.remote.dav_vault.clone();
                self.job(cx, move |db, _| {
                    if let Some(store) = vault.as_deref() {
                        let _ = store.delete();
                    }
                    let guard = db.lock().map_err(|_| "数据库不可用")?;
                    let _ = guard.set_setting(DAV_SETTING_V2, "");
                    let _ = guard.set_setting(DAV_LEGACY_SETTING, "");
                    Ok(Completed::DavCleared)
                });
            }
            Command::ToggleAskBeforeWrite if !dav => {
                let next = !self.remote.lan_ask_before_write.load(Ordering::Acquire);
                self.remote
                    .lan_ask_before_write
                    .store(next, Ordering::Release);
                if let Some(session) = &self.remote.session {
                    session.set_ask_before_write(next);
                }
                let db = self.db.clone();
                cx.background_executor()
                    .spawn(async move {
                        if let Ok(guard) = db.lock() {
                            let _ =
                                guard.set_setting(LAN_ASK_SETTING, if next { "1" } else { "0" });
                        }
                    })
                    .detach();
            }
            Command::ToggleScope(list) if !dav => match list {
                List::Favorites => {
                    self.remote.lan_scope.favorites = !self.remote.lan_scope.favorites
                }
                List::History => self.remote.lan_scope.history = !self.remote.lan_scope.history,
                List::Keywords => self.remote.lan_scope.keywords = !self.remote.lan_scope.keywords,
            },
            Command::ToggleLanMore if !dav => {
                self.remote.lan_more = !self.remote.lan_more;
            }
            Command::Refresh if !dav => {
                if let Some(s) = &self.remote.session {
                    s.refresh();
                    self.remote.devices.clear();
                    self.remote.note.clear();
                } else {
                    self.start_lan_session(cx);
                }
            }
            Command::Connect(ip) if !dav && self.remote.devices.iter().any(|d| d.address == ip) => {
                self.connect_peer(ip.to_string(), cx);
            }
            Command::Disconnect if !dav => {
                self.remote.confirm = None;
                self.remote.peer = None;
                self.remote.note.clear();
            }
            Command::Copy if !dav => {
                if let Some(addr) = self.remote.addresses().first() {
                    cx.write_to_clipboard(ClipboardItem::new_string(addr.clone()));
                    self.remote.note = "已复制本机地址".into();
                }
            }
            Command::Qr if !dav => {
                let addresses = self.remote.addresses().join(";");
                if self.remote.qr.take().is_none() && !addresses.is_empty() {
                    self.remote.qr = QrCode::new(addresses.as_bytes()).ok().map(Arc::new);
                    if self.remote.qr.is_none() {
                        self.remote.note = "生成二维码失败，请手动输入地址".into();
                    }
                }
            }
            Command::ApproveSync(allow) if !dav => {
                if let Some(session) = &self.remote.session {
                    session.respond_approval(allow);
                }
                self.remote.lan_approval = None;
                self.remote.note = if allow {
                    "已允许此次局域网同步".into()
                } else {
                    "已拒绝此次局域网同步".into()
                };
            }
            Command::ApproveAccountPull(allow) if !dav => {
                let mut note = "已拒绝账号同步请求";
                if let Some(session) = &self.remote.session {
                    if allow {
                        let cookie = self
                            .remote
                            .lan_account_pull
                            .as_ref()
                            .and_then(|req| SiteId::parse(&req.site))
                            .and_then(|site| self.account.session(site))
                            .and_then(|acc| acc.sync_cookie().ok());
                        let has_cookie = cookie.is_some();
                        session.respond_account_pull(cookie);
                        note = if has_cookie {
                            "已允许并将账号同步给对方"
                        } else {
                            "本机未登录该平台账号"
                        };
                    } else {
                        session.respond_account_pull(None);
                    }
                }
                self.remote.lan_account_pull = None;
                self.remote.note = note.into();
            }
            Command::Decline if !dav => {
                self.remote.take_incoming();
                self.remote.note = "已忽略收到的数据".into();
            }
            Command::Receive if !dav => {
                let Some((item, tags)) = self.remote.take_incoming() else {
                    return;
                };
                if item.kind == Kind::WebDavConfig {
                    let source = item.source.to_string();
                    let Some(cfg) = lan::extract_webdav_config(&item.data) else {
                        self.remote.note = "收到的 WebDAV 配置无效".into();
                        return;
                    };
                    self.remote.pending_webdav_cfg = Some((source, cfg));
                    return;
                }
                if item.kind.is_account() {
                    let source = item.source.to_string();
                    let Some(site) = item.kind.account_site().and_then(SiteId::parse) else {
                        self.remote.note = "不支持的账号平台".into();
                        return;
                    };
                    let Some(mut cookie) = lan::extract_account_cookie(item.kind, &item.data)
                    else {
                        self.remote.note = format!("收到的{}账号数据无效", site.display_name());
                        return;
                    };
                    self.job(cx, move |_, stop| {
                        let bytes = std::mem::take(&mut *cookie);
                        let session = simple_live_sites::account::AccountSession::from_cookie(
                            site, bytes, stop,
                        )
                        .map_err(|e| e.to_string())?;
                        Ok(Completed::Account(source, session))
                    });
                    return;
                }
                self.job(cx, move |db, _| {
                    let s = db.lock().map_err(|_| "数据库不可用")?;
                    let plan = transfer::preview(
                        &s,
                        item.kind,
                        &item.data,
                        tags.as_deref(),
                        item.source.to_string(),
                        item.overlay,
                    )?;
                    Ok(Completed::Preview(Some(plan), String::new()))
                });
            }
            Command::LanSyncV2(mode) if !dav && self.remote.peer.is_some() => {
                if self.remote.lan_scope.is_empty() {
                    self.remote.note = "请至少选择一项要同步的数据".into();
                    return;
                }
                if mode == LanSyncMode::PushOverlay && self.remote.confirm != Some(cmd) {
                    self.remote.confirm = Some(cmd);
                    return;
                }
                self.remote.confirm = None;
                let Some(device) = self.remote.peer.clone() else {
                    return;
                };
                let scope = self.remote.lan_scope;
                self.job(cx, move |db, stop| {
                    transfer::lan_sync_v2(db, stop, device, scope, mode)
                });
            }
            Command::PullAccount(site) if !dav && self.remote.peer.is_some() => {
                let Some(device) = self.remote.peer.clone() else {
                    return;
                };
                self.job(cx, move |_, stop| {
                    transfer::pull_account(site, device, stop)
                });
            }
            Command::SendAccount(site) if !dav && self.remote.peer.is_some() => {
                if self.account.session(site).is_none() {
                    self.remote.note = format!("请先在设置中登录{}账号", site.display_name());
                } else {
                    self.remote.confirm = Some(Command::SendAccount(site));
                }
            }
            Command::DeliverAccount(site)
                if !dav && self.remote.confirm == Some(Command::SendAccount(site)) =>
            {
                self.remote.confirm = None;
                let Some(device) = self.remote.peer.clone() else {
                    return;
                };
                let Some(session) = self.account.session(site) else {
                    self.remote.note = format!("当前未登录{}账号", site.display_name());
                    return;
                };
                self.job(cx, move |_, stop| {
                    transfer::send_account(session, device, stop)
                });
            }
            Command::AcceptAccount if !dav && self.remote.pending_account.is_some() => {
                let Some((_, session)) = self.remote.pending_account.take() else {
                    return;
                };
                let site = session.site();
                self.account.replace_session_and_save(session, &self.db, cx);
                self.resolving.cancel();
                self.notice = None;
                self.remote.note = format!("已切换{}账号", site.display_name());
            }
            Command::SendWebDavConfig if !dav && self.remote.peer.is_some() => {
                if !self.remote.has_dav_config() {
                    self.remote.note = "本机尚未配置 WebDAV".into();
                } else {
                    self.remote.confirm = Some(Command::SendWebDavConfig);
                }
            }
            Command::DeliverWebDavConfig
                if !dav && self.remote.confirm == Some(Command::SendWebDavConfig) =>
            {
                self.remote.confirm = None;
                let Some(device) = self.remote.peer.clone() else {
                    return;
                };
                let vault = self.remote.dav_vault.clone();
                let url = self.remote.dav_config.url.clone();
                let username = self.remote.dav_config.username.clone();
                let legacy = self.remote.dav_legacy_auth;
                self.job(cx, move |_, stop| {
                    let (target_url, user, pw_bytes) =
                        transfer::resolve_dav_creds(vault.as_deref(), &url, &username, legacy)?;
                    let pw_str = Zeroizing::new(
                        std::str::from_utf8(&pw_bytes)
                            .map_err(|_| "凭据格式异常")?
                            .to_owned(),
                    );
                    transfer::send_webdav_config(device, target_url, user, pw_str, stop)
                });
            }
            Command::AcceptWebDavConfig if !dav && self.remote.pending_webdav_cfg.is_some() => {
                let Some((_, cfg)) = self.remote.pending_webdav_cfg.take() else {
                    return;
                };
                let vault = self.remote.dav_vault.clone();
                let mut next_cfg = self.remote.dav_config.clone();
                next_cfg.url = cfg.url.clone();
                next_cfg.username = cfg.username.clone();
                self.job(cx, move |db, _| {
                    let pw = Zeroizing::new(
                        std::str::from_utf8(&cfg.password)
                            .map_err(|_| "密码编码无效")?
                            .to_owned(),
                    );
                    if let Some(store) = vault.as_deref() {
                        store.save(&cfg.url, &cfg.username, &pw)?;
                    }
                    let guard = db.lock().map_err(|_| "数据库不可用")?;
                    save_dav_config_db(&guard, &next_cfg)?;
                    Ok(Completed::DavSaved(
                        next_cfg,
                        "已接收并加密保存 WebDAV 配置",
                    ))
                });
            }
            Command::Merge(_) | Command::Overlay => {
                let Some(plan) = self.remote.plan.as_ref() else {
                    return;
                };
                if cmd == Command::Overlay {
                    if plan.incoming.overlay_removals().is_none() {
                        return;
                    }
                    if self.remote.confirm != Some(cmd) {
                        self.remote.confirm = Some(cmd);
                        return;
                    }
                }
                self.remote.confirm = None;
                let Some(plan) = self.remote.plan.take() else {
                    return;
                };
                self.job(cx, move |db, stop| {
                    let mut store = db.lock().map_err(|_| "数据库不可用")?;
                    if stop.load(Ordering::Acquire) {
                        return Err("已取消".into());
                    }
                    let changes = match cmd {
                        Command::Merge(false) => store.apply_exchange(plan.incoming, false),
                        _ => store.apply_sync(plan.incoming, cmd == Command::Overlay),
                    }
                    .map_err(|_| "本地内容已变化或合并失败，请重新预览")?;
                    Ok(Completed::Synced(
                        format!("已更新 {changes} 条记录"),
                        changes > 0,
                    ))
                });
            }
            _ => {}
        }
    }

    fn persist_dav_config(&self, cx: &mut Context<Self>) {
        let cfg = self.remote.dav_config.clone();
        let db = self.db.clone();
        cx.background_executor()
            .spawn(async move {
                if let Ok(guard) = db.lock() {
                    let _ = save_dav_config_db(&guard, &cfg);
                }
            })
            .detach();
    }

    fn start_dav_sync(
        &mut self,
        mode: WebDavSyncMode,
        allow_legacy_extras: bool,
        cx: &mut Context<Self>,
    ) {
        let vault = self.remote.dav_vault.clone();
        let url = self.remote.dav_config.url.clone();
        let username = self.remote.dav_config.username.clone();
        let legacy_auth = self.remote.dav_legacy_auth;
        let single_list = (!self.remote.is_dav_zip()).then_some(self.remote.dav_single_list);
        self.job(cx, move |db, stop| {
            let outcome = transfer::dav_sync(
                db.clone(),
                vault,
                url,
                username,
                legacy_auth,
                mode,
                allow_legacy_extras,
                single_list,
                stop,
            )?;
            if let Completed::DavSynced {
                ref summary, at_ms, ..
            } = outcome
                && let Ok(guard) = db.lock()
            {
                let (mut cfg, _) = load_dav_config(&guard);
                if !cfg.url.is_empty() {
                    cfg.last_sync_at_ms = at_ms;
                    cfg.last_sync_summary = summary.clone();
                    let _ = save_dav_config_db(&guard, &cfg);
                }
            }
            Ok(outcome)
        });
    }

    fn start_lan_session(&mut self, cx: &mut Context<Self>) {
        if self.remote.session.is_some() {
            return;
        }
        let db = self.db.clone();
        let ask = self.remote.lan_ask_before_write.clone();
        self.job(cx, move |_, _| {
            Session::start_with_store(
                lan::Profile {
                    name: "Simple Live".into(),
                    platform: std::env::consts::OS.into(),
                    version: env!("CARGO_PKG_VERSION").into(),
                },
                db,
                ask,
            )
            .map(Completed::Listening)
            .map_err(|e| e.to_string())
        });
    }

    fn connect_peer(&mut self, address: String, cx: &mut Context<Self>) {
        self.job(cx, move |_, stop| {
            lan::connect(&address, stop)
                .map(Completed::Connected)
                .map_err(|e| e.to_string())
        });
    }

    fn listen_lan(&mut self, session: Session, cx: &mut Context<Self>) {
        self.remote.session = Some(session);
        self.remote.note.clear();
        self.remote.listener = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(300))
                    .await;
                if !matches!(
                    this.update(cx, |h, cx| {
                        let (changed, events) = h.remote.poll();
                        if let Some(ev) = events.last() {
                            h.remote.note = format!(
                                "已与 {} 同步：{}",
                                ev.device_name,
                                ev.report.summary_text()
                            );
                            h.remote.can_undo_note = ev.report.local_changed;
                            if ev.report.local_changed && h.page.library() {
                                h.refresh(cx);
                            }
                        }
                        if changed {
                            cx.notify();
                        }
                        h.remote.session.is_some()
                    }),
                    Ok(true)
                ) {
                    break;
                }
            }
        }));
    }

    fn job(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(Database, &AtomicBool) -> Result<Completed, String> + Send + 'static,
    ) {
        let db = self.db.clone();
        let stop = self.remote.pending.begin();
        let token = stop.clone();
        self.remote.note = "正在处理…".into();
        self.remote.can_undo_note = false;
        self.navigation.sync_scroll.set_offset(Default::default());
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { f(db, &stop) })
                .await;
            if token.load(Ordering::Acquire) {
                if let Ok(Completed::Account(_, session)) = res {
                    session.revoke();
                }
                return;
            }
            let _ = this.update(cx, |h, cx| {
                let r = &mut h.remote;
                if !r.pending.finish(&token) {
                    if let Ok(Completed::Account(_, session)) = res {
                        session.revoke();
                    }
                    return;
                }
                match res {
                    Ok(Completed::DavLoaded(cfg, legacy, ask)) => {
                        r.dav_config = cfg;
                        r.dav_legacy_auth = legacy;
                        r.dav_loaded = true;
                        r.lan_ask_before_write.store(ask, Ordering::Release);
                        r.note.clear();
                    }
                    Ok(Completed::DavSaved(cfg, note)) => {
                        r.dav_config = cfg;
                        r.dav_legacy_auth = false;
                        r.dav_loaded = true;
                        r.dav_editing = false;
                        r.clear_draft_secrets();
                        r.note = note.into();
                    }
                    Ok(Completed::DavCleared) => {
                        r.dav_config = WebDavConfig::default();
                        r.dav_legacy_auth = false;
                        r.dav_editing = false;
                        r.dav_more = false;
                        r.clear_draft_secrets();
                        r.note = "已清除 WebDAV 配置".into();
                    }
                    Ok(Completed::DavSynced {
                        summary,
                        at_ms,
                        local_changed,
                        seq,
                    }) => {
                        r.dav_config.last_sync_at_ms = at_ms;
                        r.dav_config.last_sync_summary = summary.clone();
                        r.last_synced_seq = seq;
                        r.note = summary;
                        r.can_undo_note = local_changed;
                        if local_changed && h.page.library() {
                            h.refresh(cx);
                        }
                    }
                    Ok(Completed::DavLegacyConfirm(note, raw)) => {
                        r.dav_legacy_confirm = Some((note, raw));
                        r.note.clear();
                    }
                    Ok(Completed::Listening(session)) => h.listen_lan(session, cx),
                    Ok(Completed::Connected(dev)) => {
                        r.peer = Some(dev);
                        r.note.clear();
                    }
                    Ok(Completed::Account(source, session)) => {
                        if let Some((_, old)) = r.pending_account.replace((source, session)) {
                            old.revoke();
                        }
                        r.note.clear();
                    }
                    Ok(Completed::Preview(p, note)) => {
                        r.plan = p;
                        r.note = note;
                    }
                    Ok(Completed::Synced(summary, local_changed)) => {
                        r.note = summary;
                        r.can_undo_note = local_changed;
                        if local_changed && h.page.library() {
                            h.refresh(cx);
                        }
                    }
                    Ok(Completed::Done(s)) | Err(s) => r.note = s,
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: Kind, ip: u8) -> Incoming {
        Incoming {
            kind,
            source: Ipv4Addr::new(192, 168, 1, ip),
            data: b"[]".to_vec(),
            overlay: true,
        }
    }

    #[test]
    fn received_lists_stay_pending_and_only_adjacent_matching_tags_are_grouped() {
        let mut r = Remote::default();
        r.inbox.extend([
            item(Kind::Favorites, 2),
            item(Kind::Tags, 2),
            item(Kind::Favorites, 3),
            item(Kind::Tags, 4),
            item(Kind::BiliAccount, 5),
            item(Kind::Tags, 5),
        ]);
        assert!(r.plan.is_none() && !r.pending.busy());
        assert!(r.take_incoming().unwrap().1.is_some());
        assert!(r.take_incoming().unwrap().1.is_none());
        let (tags, extra) = r.take_incoming().unwrap();
        assert_eq!(tags.kind, Kind::Tags);
        assert!(extra.is_none());
        let (account, extra) = r.take_incoming().unwrap();
        assert_eq!(account.kind, Kind::BiliAccount);
        assert!(extra.is_none());
        assert_eq!(label(Kind::WebDavConfig), "WebDAV 配置");
        assert_eq!(r.inbox.len(), 1);
        r.leave_page();
        assert!(r.inbox.is_empty() && r.session.is_none() && r.pending_account.is_none());
    }

    #[test]
    fn remembered_webdav_location_migrates_legacy_and_allows_private_http() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("prefs.db")).unwrap();
        for url in [
            "http://unsafe.invalid/backup.zip",
            "https://user:pw@invalid/backup.zip",
            "https://invalid/a.json?x=1",
        ] {
            store
                .set_setting(
                    DAV_LEGACY_SETTING,
                    &serde_json::to_string(&(url, true)).unwrap(),
                )
                .unwrap();
            assert!(load_dav_config(&store).0.url.is_empty());
        }
        let lan_url = "http://192.168.1.10:5244/simple_live_app/backup.zip";
        store
            .set_setting(
                DAV_LEGACY_SETTING,
                &serde_json::to_string(&(lan_url, false)).unwrap(),
            )
            .unwrap();
        assert_eq!(load_dav_config(&store).0.url, lan_url);
    }
}
