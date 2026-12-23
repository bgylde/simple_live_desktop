//! 只在用户主动开启时发现并接收局域网数据。离开页面即停止监听并清空未确认内容。
use super::*;
use actions::Action;
use gpui::{ClipboardItem, KeyDownEvent};
use qrcode::QrCode;
use simple_live_sites::SiteId;
use simple_live_store::{List, Preview, Store};
use simple_live_sync::{
    backup::Backup,
    lan::{self, Device, Incoming, Kind, Session},
    webdav,
};
use std::{collections::VecDeque, net::Ipv4Addr};

mod transfer;
mod view;

const DAV_SETTING: &str = "sync.webdav.v1";

fn saved_dav(store: &Store) -> Option<(String, bool)> {
    let text = store.setting(DAV_SETTING).ok()??;
    let (url, auth): (String, bool) = serde_json::from_str(&text).ok()?;
    webdav::credential_target(&url).ok()?;
    Some((url, auth))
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
    Address,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    Mode(Mode),
    Edit(Field),
    Submit,
    Cancel,
    Credential,
    CopyTarget,
    SaveDav,
    ForgetDav,
    Start,
    Stop,
    Refresh,
    Connect(Ipv4Addr),
    Disconnect,
    Copy,
    Qr,
    Decline,
    Receive,
    Send(List),
    Deliver(List, bool),
    SendAccount(SiteId),
    DeliverAccount(SiteId),
    AcceptAccount,
    Inspect(List),
    Backup,
    Restore(List),
    Upload,
    Merge(bool),
    Overlay,
}

struct Upload {
    remote: webdav::Preview,
    bytes: Vec<u8>,
    summary: String,
}

struct Plan {
    incoming: Preview,
    kind: Kind,
    requested_replace: bool,
    source: String,
}

struct Archive {
    backup: Arc<Backup>,
    counts: [Option<usize>; 3],
}

enum Completed {
    Dav(Option<(String, bool)>, &'static str),
    Listening(Session),
    Connected(Device),
    Account(String, simple_live_sites::account::Session),
    Preview(Option<Box<Plan>>, Option<Upload>, String),
    Archive(Option<Archive>, Option<Upload>, String),
    Done(String),
}

#[derive(Default)]
pub(super) struct Remote {
    mode: Mode,
    pub field: Option<Field>,
    saved_input: Option<search::Search>,
    url: String,
    authenticated: bool,
    saved: Option<(String, bool)>,
    session: Option<Session>,
    listener: Option<gpui::Task<()>>,
    devices: Vec<Device>,
    peer: Option<Device>,
    qr: Option<Arc<QrCode>>,
    inbox: VecDeque<Incoming>,
    pending: Pending,
    note: String,
    plan: Option<Box<Plan>>,
    pending_account: Option<(String, simple_live_sites::account::Session)>,
    upload: Option<Upload>,
    archive: Option<Archive>,
    confirm: Option<Command>,
}

fn kind(list: List) -> Kind {
    match list {
        List::History => Kind::History,
        List::Favorites => Kind::Favorites,
        List::Keywords => Kind::Keywords,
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
    }
}

impl Remote {
    fn poll(&mut self) -> bool {
        let Some(session) = &self.session else {
            return false;
        };
        let devices = session.devices();
        let mut changed = self.devices != devices;
        if changed {
            self.devices = devices;
        }
        while self.inbox.len() < 4 {
            let Some(item) = session.try_recv() else {
                break;
            };
            self.inbox.push_back(item);
            changed = true;
        }
        changed
    }

    // Flutter 先发关注再发标签。只合并相邻、同一来源且覆盖意图一致的两份数据。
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
        if self.confirm.take().is_some() {
            return;
        }
        if let Some((_, session)) = self.pending_account.take() {
            session.revoke();
            return;
        }
        if self.plan.take().is_none() {
            self.archive = None;
        }
        if self.archive.is_none() {
            self.upload = None;
        }
        self.qr = None;
    }

    fn reset(&mut self, mode: Mode) {
        if let Some((_, session)) = self.pending_account.take() {
            session.revoke();
        }
        *self = Self {
            mode,
            url: std::mem::take(&mut self.url),
            authenticated: self.authenticated,
            saved: self.saved.take(),
            ..Default::default()
        };
    }

    fn words(&self, cmd: Command) -> bool {
        match cmd {
            Command::Send(l)
            | Command::Deliver(l, _)
            | Command::Inspect(l)
            | Command::Restore(l) => l == List::Keywords,
            Command::Receive => self.inbox.front().is_some_and(|e| e.kind == Kind::Keywords),
            Command::Merge(_) | Command::Overlay => {
                self.plan.as_ref().is_some_and(|p| p.kind == Kind::Keywords)
            }
            Command::Backup | Command::Upload => {
                self.archive.is_some()
                    || self.is_zip()
                    || self.plan.as_ref().is_some_and(|p| p.kind == Kind::Keywords)
            }
            _ => false,
        }
    }

    fn is_zip(&self) -> bool {
        self.url.to_ascii_lowercase().ends_with(".zip")
    }
}

impl Home {
    pub(super) fn sync_mode(&self) -> Mode {
        self.remote.mode
    }

    pub(super) fn close_remote_editor(&mut self) {
        self.remote.field = None;
        if let Some(saved) = self.remote.saved_input.take() {
            self.input = saved;
        }
    }

    fn edit_remote(&mut self, field: Field, w: &mut Window, cx: &mut Context<Self>) {
        self.expanded = false;
        self.close_remote_editor();
        self.remote.field = Some(field);
        self.remote.note.clear();
        let mut input = search::Search::new(cx.focus_handle());
        if field == Field::Url {
            input.insert(&self.remote.url);
        }
        input.focus.focus(w, cx);
        self.remote.saved_input = Some(std::mem::replace(&mut self.input, input));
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
                    || r.confirm.is_some()
                    || r.archive.is_some()
                    || r.upload.is_some()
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
            if self.remote.pending.busy() || mode == self.sync_mode() {
                if self.remote.field.is_some() {
                    self.input.focus.focus(w, cx);
                }
                return;
            }
            self.close_remote_editor();
            self.exchange.clear();
            self.navigation.sync_scroll.set_offset(Default::default());
            self.remote.reset(mode);
            if !self.offline && mode == Mode::Dav && self.remote.url.is_empty() {
                self.job(cx, |db, _| {
                    let db = db.lock().map_err(|_| "数据库不可用")?;
                    Ok(Completed::Dav(saved_dav(&db), ""))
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
        if self.remote.pending.busy() {
            return;
        }
        if self.remote.words(cmd) && !self.sync_ready() {
            self.remote.note = "请先关闭播放窗口，让屏蔽词保存到本地".into();
            self.remote.confirm = None;
            return;
        }
        if cmd == Command::Submit {
            let value = self.input.value();
            match self.remote.field {
                Some(Field::Url) => match webdav::address(&value) {
                    Ok(url) => {
                        if self.remote.url != url {
                            self.remote.authenticated = false;
                        }
                        self.remote.url = url;
                        self.remote.note.clear();
                        self.close_remote_editor();
                    }
                    Err(e) => {
                        self.remote.note = e.to_string();
                        self.input.focus.focus(w, cx);
                    }
                },
                Some(Field::Address) => {
                    self.close_remote_editor();
                    self.connect_peer(value, cx);
                }
                None => (),
            }
            return;
        }
        if self.remote.field.is_some() {
            return;
        }
        let r = &mut self.remote;
        let dav = r.mode == Mode::Dav;
        match cmd {
            Command::Edit(field) if dav == (field == Field::Url) => self.edit_remote(field, w, cx),
            Command::Credential if dav => {
                r.authenticated = !r.authenticated;
                r.note.clear();
            }
            Command::CopyTarget if dav => {
                if let Ok(target) = webdav::credential_target(&r.url) {
                    cx.write_to_clipboard(ClipboardItem::new_string(target));
                    r.note = "已复制系统凭据名称".into();
                }
            }
            Command::SaveDav | Command::ForgetDav if dav => {
                let settings = (cmd == Command::SaveDav).then(|| (r.url.clone(), r.authenticated));
                self.job(cx, move |db, stop| {
                    let (value, note) = if let Some((url, auth)) = &settings {
                        webdav::credential_target(url).map_err(|e| e.to_string())?;
                        (
                            serde_json::to_string(&(url, auth)).map_err(|_| "无法保存地址")?,
                            "已记住地址和访问方式",
                        )
                    } else {
                        (String::new(), "已清除本机保存的地址，系统凭据不受影响")
                    };
                    let db = db.lock().map_err(|_| "数据库不可用")?;
                    if stop.load(Ordering::Acquire) {
                        return Err("已取消".into());
                    }
                    db.set_setting(DAV_SETTING, &value)
                        .map_err(|_| "无法更新 WebDAV 设置")?;
                    Ok(Completed::Dav(settings, note))
                });
            }
            Command::Start if !dav && r.session.is_none() => {
                self.job(cx, |_, _| {
                    Session::start_with(lan::Profile {
                        name: "Simple Live".into(),
                        platform: std::env::consts::OS.into(),
                        version: env!("CARGO_PKG_VERSION").into(),
                    })
                    .map(Completed::Listening)
                    .map_err(|e| e.to_string())
                });
            }
            Command::Stop if !dav => r.reset(Mode::Lan),
            Command::Refresh if !dav => {
                if let Some(s) = &r.session {
                    s.refresh();
                    r.devices.clear();
                    r.note.clear();
                }
            }
            Command::Connect(ip) if !dav && r.devices.iter().any(|d| d.address == ip) => {
                self.connect_peer(ip.to_string(), cx);
            }
            Command::Disconnect if !dav => {
                r.confirm = None;
                r.peer = None;
                r.note.clear();
            }
            Command::Copy if !dav => {
                if let Some(addr) = r.addresses().first() {
                    cx.write_to_clipboard(ClipboardItem::new_string(addr.clone()));
                    r.note = "已复制本机地址".into();
                }
            }
            Command::Qr if !dav => {
                let addresses = r.addresses().join(";");
                if r.qr.take().is_none() && !addresses.is_empty() {
                    r.qr = QrCode::new(addresses.as_bytes()).ok().map(Arc::new);
                    if r.qr.is_none() {
                        r.note = "生成二维码失败，请手动输入地址".into();
                    }
                }
            }
            Command::Decline if !dav => {
                r.take_incoming();
                r.note = "已忽略收到的数据".into();
            }
            Command::Receive if !dav => {
                let Some((item, tags)) = r.take_incoming() else {
                    return;
                };
                if item.kind.is_account() {
                    let source = item.source.to_string();
                    let Some(site) = item.kind.account_site().and_then(SiteId::parse) else {
                        r.note = "不支持的账号平台".into();
                        return;
                    };
                    let Some(mut cookie) = lan::extract_account_cookie(item.kind, &item.data)
                    else {
                        r.note = format!("收到的{}账号数据无效", site.display_name());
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
                    Ok(Completed::Preview(Some(plan), None, String::new()))
                });
            }
            Command::Send(_) if !dav && r.peer.is_some() => r.confirm = Some(cmd),
            Command::Deliver(list, overlay) if !dav && r.confirm == Some(Command::Send(list)) => {
                r.confirm = None;
                let Some(device) = r.peer.clone() else { return };
                self.job(cx, move |db, stop| {
                    transfer::send(db, stop, device, list, overlay)
                });
            }
            Command::SendAccount(site) if !dav && r.peer.is_some() => {
                if self.account.session(site).is_none() {
                    r.note = format!("请先在设置中登录{}账号", site.display_name());
                } else {
                    r.confirm = Some(Command::SendAccount(site));
                }
            }
            Command::DeliverAccount(site)
                if !dav && r.confirm == Some(Command::SendAccount(site)) =>
            {
                r.confirm = None;
                let Some(device) = r.peer.clone() else { return };
                let Some(session) = self.account.session(site) else {
                    r.note = format!("当前未登录{}账号", site.display_name());
                    return;
                };
                self.job(cx, move |_, stop| {
                    transfer::send_account(session, device, stop)
                });
            }
            Command::AcceptAccount if !dav && r.pending_account.is_some() => {
                let Some((_, session)) = r.pending_account.take() else {
                    return;
                };
                let site = session.site();
                self.account.replace_session_and_save(session, &self.db, cx);
                self.resolving.cancel();
                self.notice = None;
                self.remote.note = format!("已切换{}账号", site.display_name());
            }
            Command::Inspect(list) if dav && !r.is_zip() => {
                let (url, auth) = (r.url.clone(), r.authenticated);
                self.job(cx, move |db, stop| {
                    transfer::list(db, stop, url, auth, list)
                });
            }
            Command::Backup if dav && r.is_zip() => {
                let (url, auth) = (r.url.clone(), r.authenticated);
                self.job(cx, move |db, stop| transfer::backup(db, stop, url, auth));
            }
            Command::Restore(list) if dav => {
                let Some(archive) = &r.archive else { return };
                let backup = archive.backup.clone();
                self.job(cx, move |db, _| {
                    let s = db.lock().map_err(|_| "数据库不可用")?;
                    let plan = transfer::from_backup(&s, &backup, list)?;
                    Ok(Completed::Preview(Some(plan), None, String::new()))
                });
            }
            Command::Upload if dav && r.upload.is_some() => {
                if r.confirm != Some(cmd) {
                    r.confirm = Some(cmd);
                    return;
                }
                r.confirm = None;
                let Some(upload) = r.upload.take() else {
                    return;
                };
                r.archive = None;
                r.plan = None;
                self.job(cx, move |_, stop| {
                    upload
                        .remote
                        .upload(upload.bytes, stop)
                        .map_err(|e| e.to_string())?;
                    Ok(Completed::Done("已上传到 WebDAV".into()))
                });
            }
            Command::Merge(_) | Command::Overlay => {
                let Some(plan) = r.plan.as_ref() else { return };
                if cmd == Command::Overlay {
                    if plan.incoming.overlay_removals().is_none() {
                        return;
                    }
                    if r.confirm != Some(cmd) {
                        r.confirm = Some(cmd);
                        return;
                    }
                }
                r.confirm = None;
                let Some(plan) = r.plan.take() else { return };
                // 本地内容改变后，旧的上传快照不再可用。
                r.upload = None;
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
                    Ok(Completed::Done(format!(
                        "已更新 {changes} 条记录，可在「本地」撤销上次操作"
                    )))
                });
            }
            _ => {}
        }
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
                        if h.remote.poll() {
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
                    Ok(Completed::Dav(settings, note)) => {
                        (r.url, r.authenticated) = settings.clone().unwrap_or_default();
                        r.saved = settings;
                        r.note = note.into();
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
                    Ok(Completed::Preview(p, upload, note)) => {
                        r.plan = p;
                        if r.archive.is_none() {
                            r.upload = upload;
                        }
                        r.note = note;
                    }
                    Ok(Completed::Archive(archive, upload, note)) => {
                        r.archive = archive;
                        r.upload = upload;
                        r.note = note;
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
        assert_eq!(label(Kind::BiliAccount), "哔哩哔哩账号");
        assert_eq!(label(Kind::DouyuAccount), "斗鱼账号");
        assert_eq!(label(Kind::HuyaAccount), "虎牙账号");
        assert_eq!(label(Kind::DouyinAccount), "抖音账号");
        assert!(!r.words(Command::SendAccount(SiteId::Bilibili)));
        assert_eq!(r.inbox.len(), 1);
        r.reset(Mode::File);
        assert!(r.inbox.is_empty() && r.session.is_none() && r.pending_account.is_none());
    }

    #[test]
    fn remembered_webdav_location_is_revalidated_before_use() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("prefs.db")).unwrap();
        for url in [
            "http://unsafe.invalid/backup.zip",
            "https://user:pw@invalid/backup.zip",
            "https://invalid/a.json?x=1",
        ] {
            store
                .set_setting(DAV_SETTING, &serde_json::to_string(&(url, true)).unwrap())
                .unwrap();
            assert!(saved_dav(&store).is_none());
        }
        let url = "https://example.invalid/simple_live_app/backup.zip";
        store
            .set_setting(DAV_SETTING, &serde_json::to_string(&(url, true)).unwrap())
            .unwrap();
        assert_eq!(saved_dav(&store), Some((url.into(), true)));
        store.set_setting(DAV_SETTING, "").unwrap();
        assert!(saved_dav(&store).is_none());
    }
}
