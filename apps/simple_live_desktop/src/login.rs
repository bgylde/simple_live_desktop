//! 统一四平台账号管理：登录即加密保存、启动自动恢复并验证、退出一步清空。
//! 扫码帧和 Cookie 原文均不写入文件、数据库、导出或日志。
use super::*;
use actions::Action;
use gpui::{Div, FontWeight, RenderImage, div, img};
use qrcode::{Color, QrCode};
use simple_live_sites::account::{
    AccountError, AccountHub, AccountSession, AccountState, LoginPoll, QrLogin, SealedAccountStore,
    SiteId, delete_legacy_bili_v1, delete_legacy_douyu_v1, read_legacy_bili_v1,
    read_legacy_douyu_v1,
};
use std::time::Duration;
use zeroize::Zeroizing;

pub(super) const LEGACY_BILI_RESUME: &str = "bilibili_resume_login";
pub(super) const LEGACY_DOUYU_RESUME: &str = "douyu_resume_login";

pub(super) fn saved_key(site: SiteId) -> &'static str {
    match site {
        SiteId::Bilibili => "account_saved:bilibili",
        SiteId::Douyu => "account_saved:douyu",
        SiteId::Huya => "account_saved:huya",
        SiteId::Douyin => "account_saved:douyin",
    }
}

pub(super) fn name_key(site: SiteId) -> &'static str {
    match site {
        SiteId::Bilibili => "account_name:bilibili",
        SiteId::Douyu => "account_name:douyu",
        SiteId::Huya => "account_name:huya",
        SiteId::Douyin => "account_name:douyin",
    }
}

pub(super) fn startup_allowed(args: &Args) -> bool {
    !args.offline && args.data.is_none() && args.room.is_none()
}

pub(super) fn default_accounts_dir(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("accounts")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    WebLogin(SiteId),
    QrLogin(SiteId),
    CookieLogin(SiteId),
    CookieSubmit(SiteId),
    Verify(SiteId),
    SignOut(SiteId),
    ConfirmSignOut(SiteId),
    Cancel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpKind {
    Qr,
    Web,
    Cookie,
    Verify,
}

struct CookieDialog {
    site: SiteId,
    saved_input: search::Search,
    error: Option<String>,
}

pub(super) struct Account {
    pub(super) hub: Arc<AccountHub>,
    pub(super) vault: Option<Arc<SealedAccountStore>>,
    can_resume: bool,
    pub(super) demo: bool,
    pending: Pending,
    active_site: Option<SiteId>,
    active_kind: Option<OpKind>,
    qr: Option<(SiteId, Arc<RenderImage>)>,
    cookie_dialog: Option<CookieDialog>,
    confirm_sign_out: Option<SiteId>,
    status: [String; 4],
    cursor_site: usize,
    cursor_btn: usize,
}

impl Default for Account {
    fn default() -> Self {
        Self {
            hub: Arc::new(AccountHub::new()),
            vault: None,
            can_resume: false,
            demo: false,
            pending: Pending::default(),
            active_site: None,
            active_kind: None,
            qr: None,
            cookie_dialog: None,
            confirm_sign_out: None,
            status: Default::default(),
            cursor_site: 0,
            cursor_btn: 0,
        }
    }
}

fn site_index(site: SiteId) -> usize {
    SiteId::ALL.iter().position(|&s| s == site).unwrap_or(0)
}

fn matrix(url: &str) -> Result<Arc<RenderImage>, AccountError> {
    let code = QrCode::new(url).map_err(|_| AccountError::Malformed)?;
    let size = code.width() + 8;
    let step = (420 / size).max(1);
    let side = (size * step) as u32;
    let pixels = image::RgbaImage::from_fn(side, side, |x, y| {
        let i = x as usize / step;
        let j = y as usize / step;
        let ink = (4..size - 4).contains(&i)
            && (4..size - 4).contains(&j)
            && code[(i - 4, j - 4)] == Color::Dark;
        let v = if ink { 0 } else { 255 };
        image::Rgba([v, v, v, 255])
    });
    Ok(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
}

fn state_summary(state: &AccountState) -> String {
    match state {
        AccountState::LoggedOut => "未登录".into(),
        AccountState::Verifying { cached_name } => match cached_name {
            Some(name) => format!("{name} · 正在验证…"),
            None => "正在验证…".into(),
        },
        AccountState::Authenticated(profile) => {
            if profile.visitor_only {
                profile.display_name.clone()
            } else {
                format!("{} · 已登录", profile.display_name)
            }
        }
        AccountState::PendingRetry { cached_name, .. } => match cached_name {
            Some(name) => format!("{name} · 网络异常，待重新验证"),
            None => "网络异常，待重新验证".into(),
        },
        AccountState::Expired { cached_name } => match cached_name {
            Some(name) => format!("{name} · 登录已失效，请重新登录"),
            None => "登录已失效，请重新登录".into(),
        },
        AccountState::StorageUnavailable { cached_name } => match cached_name {
            Some(name) => format!("{name} · 无法访问系统凭据"),
            None => "无法访问系统凭据".into(),
        },
    }
}

fn persist_session(
    vault: Option<&SealedAccountStore>,
    db: &Database,
    session: &AccountSession,
    cancel: &AtomicBool,
) -> Result<(), AccountError> {
    if let Some(store) = vault {
        let secret = session.serialize_secret()?;
        store.save(session.site(), &secret, cancel)?;
        if let Ok(guard) = db.lock() {
            let _ = guard.set_setting(saved_key(session.site()), "1");
            let _ = guard.set_setting(name_key(session.site()), &session.name());
        }
    }
    Ok(())
}

fn delete_persisted(vault: Option<&SealedAccountStore>, db: &Database, site: SiteId) {
    let cancel = AtomicBool::new(false);
    if let Some(store) = vault {
        let _ = store.delete(site, &cancel);
    }
    if let Ok(guard) = db.lock() {
        let _ = guard.set_setting(saved_key(site), "0");
        let _ = guard.set_setting(name_key(site), "");
        if site == SiteId::Bilibili {
            let _ = guard.set_setting(LEGACY_BILI_RESUME, "0");
        } else if site == SiteId::Douyu {
            let _ = guard.set_setting(LEGACY_DOUYU_RESUME, "0");
        }
    }
}

impl Account {
    pub(super) fn new(default_profile: bool, accounts_dir: Option<PathBuf>) -> Self {
        let vault = (default_profile)
            .then(|| Arc::new(SealedAccountStore::open_system(accounts_dir.unwrap())));
        Self {
            can_resume: default_profile,
            vault,
            ..Self::default()
        }
    }

    pub(super) fn for_room(hub: Arc<AccountHub>) -> Self {
        Self {
            hub,
            ..Self::default()
        }
    }

    pub(super) fn session(&self, site: SiteId) -> Option<AccountSession> {
        self.hub.session(site)
    }

    pub(super) fn cookie_editing(&self) -> bool {
        self.cookie_dialog.is_some()
    }

    pub(super) fn cookie_site(&self) -> Option<SiteId> {
        self.cookie_dialog.as_ref().map(|d| d.site)
    }

    pub(super) fn clear_cookie_error(&mut self) {
        if let Some(d) = self.cookie_dialog.as_mut() {
            d.error = None;
        }
    }

    fn site_commands(&self, site: SiteId) -> Vec<Command> {
        if self.active_site == Some(site) && self.pending.busy() {
            return vec![Command::Cancel];
        }
        if self.confirm_sign_out == Some(site) {
            return vec![Command::Cancel, Command::ConfirmSignOut(site)];
        }
        let state = self.hub.state(site);
        match state {
            AccountState::Authenticated(_) => vec![Command::Verify(site), Command::SignOut(site)],
            AccountState::PendingRetry { .. } | AccountState::StorageUnavailable { .. } => vec![
                Command::Verify(site),
                Command::WebLogin(site),
                Command::QrLogin(site),
                Command::CookieLogin(site),
                Command::SignOut(site),
            ],
            AccountState::LoggedOut
            | AccountState::Verifying { .. }
            | AccountState::Expired { .. } => vec![
                Command::WebLogin(site),
                Command::QrLogin(site),
                Command::CookieLogin(site),
            ],
        }
    }

    pub(super) fn selected(&self) -> Option<Command> {
        let site = SiteId::ALL.get(self.cursor_site).copied()?;
        let cmds = self.site_commands(site);
        cmds.get(self.cursor_btn.min(cmds.len().saturating_sub(1)))
            .copied()
    }

    pub(super) fn can_cancel(&self) -> bool {
        self.pending.busy() || self.confirm_sign_out.is_some() || self.cookie_dialog.is_some()
    }

    fn allows(&self, offline: bool, op: Command) -> bool {
        if offline {
            return self.demo && matches!(op, Command::SignOut(_) | Command::Cancel);
        }
        !self.demo
    }

    pub(super) fn move_button(&mut self, forward: bool) {
        let flat: Vec<(usize, usize)> = SiteId::ALL
            .iter()
            .enumerate()
            .flat_map(|(si, &site)| (0..self.site_commands(site).len()).map(move |bi| (si, bi)))
            .collect();
        if flat.is_empty() {
            return;
        }
        let cur = flat
            .iter()
            .position(|&(si, bi)| si == self.cursor_site && bi == self.cursor_btn)
            .unwrap_or(0);
        let next = if forward {
            (cur + 1).min(flat.len() - 1)
        } else {
            cur.saturating_sub(1)
        };
        (self.cursor_site, self.cursor_btn) = flat[next];
    }

    pub(super) fn leave_row(&mut self) {
        self.cursor_site = 0;
        self.cursor_btn = 0;
        self.confirm_sign_out = None;
    }

    pub(super) fn clear(&mut self, cx: &mut App) {
        self.pending.cancel();
        self.active_site = None;
        self.active_kind = None;
        self.leave_row();
        if let Some((_, qr)) = self.qr.take() {
            cx.drop_image(qr, None);
        }
        for s in &mut self.status {
            s.clear();
        }
    }

    pub(super) fn replace_session_and_save(
        &mut self,
        session: AccountSession,
        db: &Database,
        cx: &mut App,
    ) {
        let site = session.site();
        let cancel = AtomicBool::new(false);
        let saved = persist_session(self.vault.as_deref(), db, &session, &cancel);
        self.hub.set_authenticated(session);
        self.clear(cx);
        self.status[site_index(site)] = match saved {
            Ok(()) if self.vault.is_some() => "已通过局域网同步并加密保存".into(),
            Ok(()) => "已通过局域网同步登录（临时资料目录仅本次有效）".into(),
            Err(err) => format!("已切换账号，但保存失败：{err}"),
        };
    }

    fn label_for(op: Command) -> &'static str {
        match op {
            Command::WebLogin(_) => "Web 登录",
            Command::QrLogin(_) => "扫码登录",
            Command::CookieLogin(_) => "Cookie 登录",
            Command::CookieSubmit(_) => "验证并登录",
            Command::Verify(_) => "刷新验证",
            Command::SignOut(_) => "退出登录",
            Command::ConfirmSignOut(_) => "确认退出",
            Command::Cancel => "取消",
        }
    }
}

const BUTTON_IDS: [[&str; 5]; 4] = [
    [
        "acct-bili-0",
        "acct-bili-1",
        "acct-bili-2",
        "acct-bili-3",
        "acct-bili-4",
    ],
    [
        "acct-douyu-0",
        "acct-douyu-1",
        "acct-douyu-2",
        "acct-douyu-3",
        "acct-douyu-4",
    ],
    [
        "acct-huya-0",
        "acct-huya-1",
        "acct-huya-2",
        "acct-huya-3",
        "acct-huya-4",
    ],
    [
        "acct-douyin-0",
        "acct-douyin-1",
        "acct-douyin-2",
        "acct-douyin-3",
        "acct-douyin-4",
    ],
];

fn legacy_resume_key(site: SiteId) -> Option<&'static str> {
    match site {
        SiteId::Bilibili => Some(LEGACY_BILI_RESUME),
        SiteId::Douyu => Some(LEGACY_DOUYU_RESUME),
        SiteId::Huya | SiteId::Douyin => None,
    }
}

fn has_legacy_flag(db: &Database, site: SiteId) -> bool {
    let Some(key) = legacy_resume_key(site) else {
        return false;
    };
    db.lock()
        .ok()
        .and_then(|store| store.setting(key).ok().flatten())
        .as_deref()
        == Some("1")
}

fn load_and_verify_site(
    site: SiteId,
    vault: &SealedAccountStore,
    db: &Database,
    cancel: &AtomicBool,
) -> Result<Option<AccountSession>, AccountError> {
    let (secret, migrated) = if let Some(v2) = vault.load(site, cancel)? {
        (v2, false)
    } else if has_legacy_flag(db, site) {
        let legacy = match site {
            SiteId::Bilibili => read_legacy_bili_v1(),
            SiteId::Douyu => read_legacy_douyu_v1(),
            SiteId::Huya | SiteId::Douyin => Ok(None),
        }?;
        let Some(raw) = legacy else {
            if let Some(key) = legacy_resume_key(site)
                && let Ok(store) = db.lock()
            {
                let _ = store.set_setting(key, "0");
            }
            return Ok(None);
        };
        (raw, true)
    } else {
        return Ok(None);
    };

    let session = AccountSession::from_stored_secret(site, &secret, cancel)?;
    if migrated {
        // 仅在 v2 加密保存成功后才清除旧版 v1 凭据与标记，避免保存失败丢号。
        if persist_session(Some(vault), db, &session, cancel).is_ok() {
            if let Some(key) = legacy_resume_key(site)
                && let Ok(store) = db.lock()
            {
                let _ = store.set_setting(key, "0");
            }
            match site {
                SiteId::Bilibili => {
                    let _ = delete_legacy_bili_v1();
                }
                SiteId::Douyu => {
                    let _ = delete_legacy_douyu_v1();
                }
                SiteId::Huya | SiteId::Douyin => {}
            }
        }
    } else if let Ok(store) = db.lock() {
        let _ = store.set_setting(name_key(site), &session.name());
    }
    Ok(Some(session))
}

impl Home {
    pub(super) fn hide_account(&self) -> bool {
        self.offline && !self.account.demo
    }

    /// 启动后后台并发迁移旧 v1 凭据并恢复/校验全部已保存平台。
    pub(super) fn restore_accounts(&mut self, cx: &mut Context<Self>) {
        if self.offline || !self.account.can_resume || self.account.demo {
            return;
        }
        let Some(vault) = self.account.vault.clone() else {
            return;
        };
        let hub = self.account.hub.clone();
        let db = self.db.clone();
        let (legacy_bili, legacy_douyu, saved_flags, cached_names) = {
            let Ok(store) = db.lock() else { return };
            let lb = store.setting(LEGACY_BILI_RESUME).ok().flatten().as_deref() == Some("1");
            let ld = store.setting(LEGACY_DOUYU_RESUME).ok().flatten().as_deref() == Some("1");
            let mut flags = [false; 4];
            let mut names: [Option<String>; 4] = Default::default();
            for (i, site) in SiteId::ALL.iter().enumerate() {
                flags[i] = store.setting(saved_key(*site)).ok().flatten().as_deref() == Some("1")
                    || vault.has_saved(*site);
                names[i] = store
                    .setting(name_key(*site))
                    .ok()
                    .flatten()
                    .filter(|s| !s.is_empty());
            }
            (lb, ld, flags, names)
        };

        for (i, site) in SiteId::ALL.iter().enumerate() {
            let needs_migration =
                (site == &SiteId::Bilibili && legacy_bili && !vault.has_saved(*site))
                    || (site == &SiteId::Douyu && legacy_douyu && !vault.has_saved(*site));
            if !saved_flags[i] && !needs_migration {
                continue;
            }
            let site = *site;
            let cached = cached_names[i].clone();
            hub.set_verifying(site, cached.clone());
            let hub = hub.clone();
            let vault = vault.clone();
            let db = db.clone();
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        let cancel = AtomicBool::new(false);
                        load_and_verify_site(site, &vault, &db, &cancel)
                    })
                    .await;
                let _ = this.update(cx, |_, cx| {
                    match result {
                        Ok(Some(session)) => hub.set_authenticated(session),
                        Ok(None) => hub.sign_out(site),
                        Err(err) => hub.set_failed(site, err, cached),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// 进入设置页时自动对处于待重试或凭据暂不可用的平台发起一次静默校验。
    pub(super) fn retry_pending_accounts(&mut self, cx: &mut Context<Self>) {
        if self.offline || !self.account.can_resume || self.account.demo {
            return;
        }
        let Some(vault) = self.account.vault.clone() else {
            return;
        };
        for site in SiteId::ALL {
            let state = self.account.hub.state(site);
            if !state.needs_retry() || (!vault.has_saved(site) && !has_legacy_flag(&self.db, site))
            {
                continue;
            }
            let cached = state.cached_name().map(str::to_owned);
            let hub = self.account.hub.clone();
            let vault = vault.clone();
            let db = self.db.clone();
            hub.set_verifying(site, cached.clone());
            cx.spawn(async move |this, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move {
                        let cancel = AtomicBool::new(false);
                        load_and_verify_site(site, &vault, &db, &cancel)
                    })
                    .await;
                let _ = this.update(cx, |_, cx| {
                    match res {
                        Ok(Some(session)) => hub.set_authenticated(session),
                        Ok(None) => hub.sign_out(site),
                        Err(err) => hub.set_failed(site, err, cached),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(crate) fn close_cookie_dialog(&mut self) {
        if let Some(dialog) = self.account.cookie_dialog.take() {
            self.input = dialog.saved_input;
        }
    }

    fn open_cookie_dialog(&mut self, site: SiteId, w: &mut Window, cx: &mut Context<Self>) {
        self.expanded = false;
        self.close_settings_editor();
        self.close_remote_editor();
        self.close_cookie_dialog();
        self.account.clear(cx);
        let input = search::Search::secret(cx.focus_handle(), 16384);
        input.focus.focus(w, cx);
        w.request_virtual_keyboard();
        let saved_input = std::mem::replace(&mut self.input, input);
        self.account.cookie_dialog = Some(CookieDialog {
            site,
            saved_input,
            error: None,
        });
        self.account.cursor_site = site_index(site);
        self.account.cursor_btn = 0;
    }

    pub(super) fn cookie_dialog_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.account.cookie_editing() || self.input.composing() {
            return false;
        }
        match event.keystroke.key.as_str() {
            "escape" if !event.is_held => {
                self.handle(Action::Account(Command::Cancel), w, cx);
                true
            }
            "enter" if !event.is_held => {
                if let Some(site) = self.account.cookie_site() {
                    self.handle(Action::Account(Command::CookieSubmit(site)), w, cx);
                }
                true
            }
            "tab" => true,
            _ => self.edit_key(event, w, cx),
        }
    }

    pub(crate) fn cookie_dialog_view(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let Some(dialog) = self.account.cookie_dialog.as_ref() else {
            return div().id("cookie-dialog-empty");
        };
        let p = self.palette;
        let site = dialog.site;
        let hint = match site {
            SiteId::Bilibili => {
                "请输入本人哔哩哔哩账号的 Cookie（需包含 SESSDATA）。支持键盘输入或粘贴，内容以掩码显示，验证后自动加密保存。"
            }
            SiteId::Douyu => {
                "请输入本人斗鱼账号的完整 Cookie。支持电脑网页（acf_uid 和 acf_auth）及移动网页（m_uid 和 acf_jwt_token）。验证后自动加密保存。"
            }
            SiteId::Huya => {
                "请输入本人虎牙账号的 Cookie（需包含 yyuid 与 udb_passdata 或 udb_biztoken）。支持键盘输入或粘贴，内容以掩码显示，验证后自动加密保存。"
            }
            SiteId::Douyin => {
                "请输入本人抖音账号的完整 Cookie（需包含 sessionid），或单个访客 ttwid。支持键盘输入或粘贴，内容以掩码显示，验证后自动加密保存。"
            }
        };
        let has_text = self.input.has_text();
        let show_clear = has_text && !self.input.composing();
        let input_row =
            self.search_field(window, cx)
                .w_full()
                .h(px(36.))
                .when(show_clear, |field| {
                    field.child(
                        simple_live_fluent::button(
                            "cookie-dialog-clear",
                            "清空",
                            p.hover,
                            p.selected,
                        )
                        .size(px(28.))
                        .px_0()
                        .text_color(p.dim)
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|h, _: &gpui::ClickEvent, w, cx| {
                            cx.stop_propagation();
                            let _ = h.input.take_secret();
                            h.account.clear_cookie_error();
                            w.notify_text_selection_changed(&h.input.focus);
                            cx.notify();
                        }))
                        .child(simple_live_fluent::glyph("\u{e711}", 12.)),
                    )
                });
        let status_line = if let Some(err) = &dialog.error {
            Some(
                div()
                    .text_size(px(12.))
                    .text_color(p.accent)
                    .child(err.clone()),
            )
        } else if has_text {
            Some(
                div()
                    .text_size(px(12.))
                    .text_color(p.dim)
                    .child("已输入内容（已掩码隐藏），按回车或点击「验证并登录」继续"),
            )
        } else {
            None
        };
        let card = div()
            .id("cookie-dialog-card")
            .w(px(460.))
            .max_w_full()
            .p(px(18.))
            .rounded(px(8.))
            .bg(p.surface)
            .border_1()
            .border_color(p.line)
            .shadow_md()
            .flex()
            .flex_col()
            .gap(px(12.))
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{} Cookie 登录", site.display_name())),
            )
            .child(div().text_size(px(12.)).text_color(p.dim).child(hint))
            .child(input_row)
            .when_some(status_line, |el, line| el.child(line))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(p.dim)
                    .child("请勿向他人发送 Cookie。账号凭据不会随备份、日志或列表导出。"),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        self.button(
                            "cookie-dialog-cancel",
                            "取消",
                            Action::Account(Command::Cancel),
                            cx,
                        )
                        .bg(p.hover)
                        .child("取消"),
                    )
                    .child(
                        self.button(
                            "cookie-dialog-submit",
                            "验证并登录",
                            Action::Account(Command::CookieSubmit(site)),
                            cx,
                        )
                        .bg(p.selected)
                        .text_color(p.accent)
                        .when(!has_text, |el| el.opacity(0.55))
                        .child("验证并登录"),
                    ),
            );
        div()
            .id("cookie-dialog-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(if p.dark { 0x00000088 } else { 0x00000055 }))
            .flex()
            .items_center()
            .justify_center()
            .p(px(16.))
            .occlude()
            .on_click(cx.listener(|h, _: &gpui::ClickEvent, w, cx| {
                cx.stop_propagation();
                h.handle(Action::Account(Command::Cancel), w, cx);
            }))
            .child(card)
    }

    pub(super) fn login(&mut self, op: Command, w: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Settings || !self.account.allows(self.offline, op) {
            return;
        }
        self.select_setting(Some(settings::Row::Account));
        self.reveal_account();
        match op {
            Command::Cancel => {
                self.close_cookie_dialog();
                self.account.clear(cx);
                self.focus.focus(w, cx);
            }
            Command::SignOut(site) => {
                self.close_cookie_dialog();
                self.account.pending.cancel();
                self.account.confirm_sign_out = Some(site);
                self.account.cursor_site = site_index(site);
                self.account.cursor_btn = 0;
            }
            Command::ConfirmSignOut(site) => {
                self.close_cookie_dialog();
                self.account.clear(cx);
                if self.account.demo {
                    self.account.status[site_index(site)] = "离线演示：未修改真实凭据".into();
                    return;
                }
                self.account.hub.sign_out(site);
                let vault = self.account.vault.clone();
                let db = self.db.clone();
                self.resolving.cancel();
                self.notice = None;
                cx.background_executor()
                    .spawn(async move { delete_persisted(vault.as_deref(), &db, site) })
                    .detach();
                self.account.status[site_index(site)] = "已退出登录并清除保存的凭据".into();
            }
            Command::CookieLogin(site) => {
                self.open_cookie_dialog(site, w, cx);
            }
            Command::CookieSubmit(site) => {
                if !self
                    .account
                    .cookie_dialog
                    .as_ref()
                    .is_some_and(|d| d.site == site)
                {
                    return;
                }
                if self.input.value().is_empty() {
                    if let Some(dialog) = self.account.cookie_dialog.as_mut() {
                        dialog.error = Some("请输入 Cookie".into());
                    }
                    self.input.focus.focus(w, cx);
                    return;
                }
                let raw = self.input.take_secret();
                self.close_cookie_dialog();
                self.focus.focus(w, cx);
                self.run_site_auth(
                    site,
                    OpKind::Cookie,
                    Some(Zeroizing::new(raw.as_bytes().to_vec())),
                    cx,
                );
            }
            Command::WebLogin(site) => {
                self.close_cookie_dialog();
                self.run_site_auth(site, OpKind::Web, None, cx);
            }
            Command::QrLogin(site) => {
                self.close_cookie_dialog();
                self.run_site_auth(site, OpKind::Qr, None, cx);
            }
            Command::Verify(site) => {
                self.close_cookie_dialog();
                self.run_site_auth(site, OpKind::Verify, None, cx);
            }
        }
    }

    fn run_site_auth(
        &mut self,
        site: SiteId,
        kind: OpKind,
        cookie_input: Option<Zeroizing<Vec<u8>>>,
        cx: &mut Context<Self>,
    ) {
        self.account.clear(cx);
        let idx = site_index(site);
        self.account.active_site = Some(site);
        self.account.active_kind = Some(kind);
        self.account.cursor_site = idx;
        self.account.cursor_btn = 0;
        self.account.status[idx] = match kind {
            OpKind::Qr if site.supports_native_qr() => "正在获取二维码…".into(),
            OpKind::Qr => "正在打开官方扫码登录窗口…".into(),
            OpKind::Web => "正在打开官方网页登录窗口…".into(),
            OpKind::Cookie => "正在核验 Cookie…".into(),
            OpKind::Verify => "正在重新验证账号…".into(),
        };
        let token = self.account.pending.begin();
        let hub = self.account.hub.clone();
        let vault = self.account.vault.clone();
        let db = self.db.clone();
        let existing = hub.session(site);

        cx.spawn(async move |this, cx| {
            let stop = token.clone();
            let result = match kind {
                OpKind::Qr if site.supports_native_qr() => {
                    let start = cx
                        .background_executor()
                        .spawn(async move {
                            let qr = QrLogin::for_site(site, &stop)?;
                            Ok::<_, AccountError>((matrix(qr.qr_url())?, qr))
                        })
                        .await;
                    match start {
                        Ok((frame, qr)) => {
                            if token.load(Ordering::Acquire) {
                                return;
                            }
                            if this
                                .update(cx, |h, cx| {
                                    h.account.qr = Some((site, frame));
                                    h.account.status[idx] =
                                        format!("请使用{}客户端扫码并确认", site.display_name());
                                    h.reveal_account();
                                    cx.notify();
                                })
                                .is_err()
                            {
                                return;
                            }
                            loop {
                                cx.background_executor().timer(Duration::from_secs(3)).await;
                                if token.load(Ordering::Acquire) {
                                    return;
                                }
                                let query = qr.clone();
                                let cancel = token.clone();
                                let poll = cx
                                    .background_executor()
                                    .spawn(async move { query.poll(&cancel) })
                                    .await;
                                if token.load(Ordering::Acquire) {
                                    return;
                                }
                                match poll {
                                    Ok(LoginPoll::Waiting) => {}
                                    Ok(LoginPoll::Scanned) => {
                                        let _ = this.update(cx, |h, cx| {
                                            h.account.status[idx] = "已扫码，请在手机上确认".into();
                                            cx.notify();
                                        });
                                    }
                                    Ok(LoginPoll::Expired) => break Err(AccountError::Expired),
                                    Ok(LoginPoll::Confirmed(session)) => {
                                        let save_stop = token.clone();
                                        let saved = cx
                                            .background_executor()
                                            .spawn(async move {
                                                let outcome = vault.as_deref().map(|store| {
                                                    persist_session(
                                                        Some(store),
                                                        &db,
                                                        &session,
                                                        &save_stop,
                                                    )
                                                });
                                                (session, outcome)
                                            })
                                            .await;
                                        break Ok(Some(saved));
                                    }
                                    Err(err) => break Err(err),
                                }
                            }
                        }
                        Err(err) => Err(err),
                    }
                }
                OpKind::Web | OpKind::Qr => {
                    let qr_mode = kind == OpKind::Qr;
                    cx.background_executor()
                        .spawn(async move {
                            let bytes = simple_live_weblogin::launch(site, qr_mode, &stop)?;
                            let session = AccountSession::from_cookie(site, bytes.to_vec(), &stop)?;
                            let outcome = vault
                                .as_deref()
                                .map(|store| persist_session(Some(store), &db, &session, &stop));
                            Ok::<_, AccountError>(Some((session, outcome)))
                        })
                        .await
                }
                OpKind::Cookie => {
                    let bytes = cookie_input.unwrap_or_else(|| Zeroizing::new(Vec::new()));
                    cx.background_executor()
                        .spawn(async move {
                            let session = AccountSession::from_cookie(site, bytes.to_vec(), &stop)?;
                            let outcome = vault
                                .as_deref()
                                .map(|store| persist_session(Some(store), &db, &session, &stop));
                            Ok::<_, AccountError>(Some((session, outcome)))
                        })
                        .await
                }
                OpKind::Verify => {
                    cx.background_executor()
                        .spawn(async move {
                            if let Some(session) = existing {
                                session.verify_again(&stop)?;
                                if let Ok(store) = db.lock() {
                                    let _ = store.set_setting(name_key(site), &session.name());
                                }
                                Ok::<_, AccountError>(Some((session, None)))
                            } else if let Some(store) = vault.as_deref() {
                                Ok(load_and_verify_site(site, store, &db, &stop)?
                                    .map(|session| (session, None)))
                            } else {
                                Ok(None)
                            }
                        })
                        .await
                }
            };
            if token.load(Ordering::Acquire) {
                return;
            }
            let _ = this.update(cx, |h, cx| {
                if !h.account.pending.finish(&token) {
                    return;
                }
                h.account.clear(cx);
                match result {
                    Ok(Some((session, save_outcome))) => {
                        let name = session.name();
                        h.account.hub.set_authenticated(session);
                        h.account.status[idx] = if kind == OpKind::Verify {
                            format!("验证通过：{name}")
                        } else {
                            match save_outcome {
                                Some(Ok(())) => format!("已登录并自动保存：{name}"),
                                Some(Err(err)) => format!("已登录：{name}（自动保存失败：{err}）"),
                                None => format!("已登录：{name}（临时资料目录仅本次有效）"),
                            }
                        };
                    }
                    Ok(None) => {
                        h.account.hub.sign_out(site);
                        h.account.status[idx] = "本机未保存该平台凭据".into();
                    }
                    Err(AccountError::Cancelled) => {
                        h.account.status[idx] = "已取消".into();
                    }
                    Err(AccountError::Expired)
                        if kind == OpKind::Qr && site.supports_native_qr() =>
                    {
                        h.account.status[idx] = "二维码已失效，请点击「扫码登录」重新获取".into();
                    }
                    Err(
                        AccountError::Forbidden
                        | AccountError::Malformed
                        | AccountError::Incomplete,
                    ) if kind == OpKind::Qr && site.supports_native_qr() => {
                        h.account.status[idx] = "暂时无法完成扫码，请改用「网页登录」".into();
                    }
                    Err(err) => {
                        if kind == OpKind::Verify {
                            let cached = h.account.hub.state(site).cached_name().map(str::to_owned);
                            h.account.hub.set_failed(site, err, cached);
                        }
                        h.account.status[idx] = err.to_string();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn account_view(&self, focused: bool, cx: &Context<Self>) -> Div {
        let a = &self.account;
        let p = self.palette;
        let mut container = div().flex().flex_col().gap(px(8.)).mb(px(8.));
        for (si, &site) in SiteId::ALL.iter().enumerate() {
            let state = a.hub.state(site);
            let cmds = a.site_commands(site);
            let mut buttons = div().flex().flex_wrap().gap(px(6.));
            for (bi, &op) in cmds.iter().enumerate() {
                let label = if a.active_site == Some(site)
                    && a.active_kind == Some(OpKind::Qr)
                    && op == Command::Cancel
                {
                    "取消登录"
                } else {
                    Account::label_for(op)
                };
                let selected = focused && a.cursor_site == si && a.cursor_btn == bi;
                let id = BUTTON_IDS[si][bi];
                buttons = buttons.child(
                    self.button(id, label, Action::Account(op), cx)
                        .bg(p.selected)
                        .text_color(p.accent)
                        .border_2()
                        .border_color(gpui::rgba(0))
                        .when(selected, |el| {
                            el.border_color(p.accent).aria_active_descendant()
                        })
                        .child(label),
                );
            }
            let title = if a.demo && site == SiteId::Bilibili {
                format!("{} · 离线演示", site.display_name())
            } else {
                site.display_name().to_owned()
            };
            let subtitle = state_summary(&state);
            let status_text = &a.status[si];
            let card = div()
                .p(px(10.))
                .rounded(px(if cfg!(not(windows)) { 10. } else { 4. }))
                .bg(p.surface)
                .border_1()
                .border_color(if focused && a.cursor_site == si {
                    p.accent
                } else {
                    p.line
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_between()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .child(img(self.icons[si].clone()).size(px(32.)))
                                .child(
                                    div()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .truncate()
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(p.dim)
                                                .truncate()
                                                .child(subtitle),
                                        ),
                                ),
                        )
                        .child(buttons),
                )
                .when(!status_text.is_empty(), |el| {
                    el.child(
                        div()
                            .mt(px(4.))
                            .text_size(px(12.))
                            .text_color(p.dim)
                            .child(status_text.clone()),
                    )
                })
                .when_some(
                    a.qr.as_ref()
                        .filter(|(s, _)| *s == site)
                        .map(|(_, img)| img.clone()),
                    |el, qr| el.child(img(qr).size(px(210.)).mt(px(8.))),
                );
            container = container.child(card);
        }
        container
    }
}

#[cfg(test)]
mod tests {
    use super::{Account, Command::*, SiteId};

    #[test]
    fn startup_login_is_scoped_to_the_normal_profile() {
        use super::{Args, startup_allowed};
        assert!(startup_allowed(&Args::default()));
        for args in [
            Args {
                offline: true,
                ..Default::default()
            },
            Args {
                data: Some("isolated".into()),
                ..Default::default()
            },
            Args {
                room: Some("123".into()),
                ..Default::default()
            },
        ] {
            assert!(!startup_allowed(&args));
        }
    }

    #[test]
    fn offline_demo_only_allows_sign_out_and_cancel() {
        let mut account = Account::default();
        assert!(!account.allows(true, SignOut(SiteId::Bilibili)));
        account.demo = true;
        assert!(account.allows(true, SignOut(SiteId::Bilibili)));
        assert!(account.allows(true, Cancel));
        assert!(!account.allows(true, WebLogin(SiteId::Bilibili)));
        assert!(!account.allows(true, QrLogin(SiteId::Bilibili)));
    }

    #[test]
    fn keyboard_navigation_moves_across_sites_and_confirm_defaults_to_cancel() {
        let mut account = Account::default();
        assert_eq!(account.selected(), Some(WebLogin(SiteId::Bilibili)));
        account.move_button(true);
        assert_eq!(account.selected(), Some(QrLogin(SiteId::Bilibili)));
        account.move_button(true);
        assert_eq!(account.selected(), Some(CookieLogin(SiteId::Bilibili)));
        account.move_button(true);
        assert_eq!(account.selected(), Some(WebLogin(SiteId::Douyu)));
        account.confirm_sign_out = Some(SiteId::Bilibili);
        account.cursor_site = 0;
        account.cursor_btn = 0;
        assert_eq!(account.selected(), Some(Cancel));
        assert!(account.can_cancel());
        account.move_button(true);
        assert_eq!(account.selected(), Some(ConfirmSignOut(SiteId::Bilibili)));
        account.leave_row();
        assert!(!account.can_cancel());
    }

    #[test]
    fn local_qr_can_be_encoded() {
        assert!(super::matrix("https://example.invalid/no-login").is_ok());
    }
}
