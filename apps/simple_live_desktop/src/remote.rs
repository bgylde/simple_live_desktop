//! 显式连接、预览、确认。远端地址和接收到的内容只保存到当前同步页关闭为止。
use super::*;
use actions::Action;
use gpui::{ClipboardItem, KeyDownEvent};
use qrcode::QrCode;
use simple_live_store::List;
use simple_live_sync::{
    hub::{Event, Hub, ROOM_LIMIT},
    webdav,
};
use std::time::Instant;

mod view;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Mode {
    Room,
    File,
    Dav,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Url,
    Number,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    Mode(Mode),
    Edit(Field),
    Submit,
    Cancel,
    Credential,
    Connect(bool),
    Disconnect,
    Copy,
    Qr,
    Decline,
    Inspect(List),
    Receive,
    Send(List),
    Upload,
    Merge(bool),
}
struct RemoteFile {
    remote: webdav::Preview,
    local: Vec<u8>,
    local_count: usize,
    remote_count: Option<usize>,
    removals: Option<usize>,
}
struct Plan {
    incoming: Option<simple_live_store::Preview>,
    file: Option<RemoteFile>,
    list: List,
    requested_replace: bool,
}

impl RemoteFile {
    fn upload_allowed(&self) -> bool {
        self.remote.can_upload()
            && self.local_count > 0
            && self.remote_count.is_some()
            && self.removals.is_some()
    }
}

impl Plan {
    fn can_merge(&self, replace: bool) -> bool {
        self.incoming.as_ref().is_some_and(|preview| {
            if replace {
                self.file.as_ref().is_none_or(|f| f.remote_count.is_some())
                    && exchange::can_replace(preview)
            } else {
                preview.added > 0 && preview.can_merge()
            }
        })
    }
}
enum Completed {
    Plan(Box<Plan>),
    Payload(List, Vec<u8>),
    Done(String),
}

impl Command {
    fn offline_allowed(self) -> bool {
        matches!(self, Self::Mode(Mode::File | Mode::Room))
    }
}

#[derive(Default)]
pub(super) struct Remote {
    mode: Option<Mode>,
    pub field: Option<Field>,
    saved_input: Option<search::Search>,
    // 编辑地址时保留用户刚才选择的创建 / 加入意图，单独设置地址不发请求。
    launch: Option<bool>,
    url: String,
    authenticated: bool,
    hub: Option<Hub>,
    listener: Option<gpui::Task<()>>,
    room: Option<String>,
    qr: Option<Arc<QrCode>>,
    started: Option<Instant>,
    seconds: Option<u64>,
    users: usize,
    inbox: Option<(List, Vec<u8>, bool)>,
    pending: Pending,
    note: String,
    plan: Option<Box<Plan>>,
    participants_revision: u64,
    confirm: Option<Command>,
}

impl Remote {
    fn mode(&self, offline: bool) -> Mode {
        self.mode
            .unwrap_or(if offline { Mode::File } else { Mode::Room })
    }

    fn reset_room(&mut self) {
        self.room = None;
        self.qr = None;
        self.started = None;
        self.seconds = None;
        self.users = 0;
        self.confirm = None;
        self.participants_revision = self.participants_revision.wrapping_add(1);
    }

    fn leave(&mut self) {
        self.listener = None;
        self.hub = None;
        self.reset_room();
        self.inbox = None;
    }

    fn tick(&mut self, now: Instant) -> bool {
        let left = self.started.map(|start| {
            ROOM_LIMIT
                .as_secs()
                .saturating_sub(now.saturating_duration_since(start).as_secs())
        });
        let changed = left != self.seconds;
        self.seconds = left;
        changed
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Connected { room_id, creator } => {
                self.room = Some(room_id);
                self.started = creator.then(Instant::now);
                self.tick(Instant::now());
                self.note.clear();
            }
            Event::Users(n) => {
                self.participants_revision = self.participants_revision.wrapping_add(1);
                if matches!(self.confirm, Some(Command::Send(_))) {
                    self.confirm = None;
                    self.note = "房间成员已变更，请重新确认".into();
                }
                self.users = n;
            }
            Event::Incoming {
                list,
                overlay,
                data,
            } => {
                if self.inbox.is_none() {
                    self.inbox = Some((list, data, overlay));
                    self.note = "收到同步请求，请预览后选择如何合并".into();
                } else {
                    self.note = "已有一份待预览数据，本次接收已跳过".into();
                }
            }
            Event::Sent { list } => {
                self.note = match list {
                    List::History => "历史已发出",
                    List::Favorites => "关注已发出",
                    List::Keywords => "屏蔽词已发出",
                }
                .into()
            }
            Event::Failed(e) => self.note = e.into(),
            Event::Closed(e) => {
                self.note = e.into();
                self.hub = None;
                // 连接断开后允许用户继续预览已经完整收到的那一份数据。
                self.reset_room();
            }
        }
    }
}

fn checked_address(value: &str) -> Option<String> {
    let value = value.trim();
    let (scheme, rest) = value.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https")
        || rest.split('/').next()?.contains('@')
        || value.contains('\\')
        || value.chars().any(char::is_control)
    {
        return None;
    }
    let url = url::Url::parse(value).ok()?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || value.len() > 2048
    {
        return None;
    }
    Some(url.into())
}

impl Home {
    pub(super) fn sync_mode(&self) -> Mode {
        self.remote.mode(self.offline)
    }

    pub(super) fn close_remote_editor(&mut self) {
        self.remote.field = None;
        self.remote.launch = None;
        if let Some(saved) = self.remote.saved_input.take() {
            self.input = saved;
        }
    }

    fn edit_remote(
        &mut self,
        field: Field,
        launch: Option<bool>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.expanded = false;
        self.close_remote_editor();
        self.remote.field = Some(field);
        self.remote.launch = launch;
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
                let cmd = if r.plan.is_some() || r.confirm.is_some() {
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
        if self.page != Page::Sync || self.exchange.busy || (self.offline && !cmd.offline_allowed())
        {
            return;
        }
        if let Command::Mode(mode) = cmd {
            if self.sync_mode() == mode || self.remote.pending.busy() {
                if self.remote.field.is_some() {
                    self.input.focus.focus(w, cx);
                }
                return;
            }
            self.close_remote_editor();
            self.exchange.clear();
            self.navigation.sync_scroll.set_offset(Default::default());
            self.remote = Remote {
                mode: Some(mode),
                ..Default::default()
            };
            if self.offline {
                // 仅用于离线窗口验收，不记录房间、设备、地址或文件内容。
                println!(
                    "sync_view={}",
                    if mode == Mode::Room { "room" } else { "file" }
                );
            }
            return;
        }
        let keywords = match cmd {
            Command::Send(list) | Command::Inspect(list) => list == List::Keywords,
            Command::Receive => matches!(&self.remote.inbox, Some((List::Keywords, ..))),
            Command::Merge(_) | Command::Upload => self
                .remote
                .plan
                .as_ref()
                .is_some_and(|p| p.list == List::Keywords),
            _ => false,
        };
        if keywords && !self.host.ready() {
            self.remote.note = "请先关闭播放窗口，让本次修改的屏蔽词保存到本地".into();
            self.remote.confirm = None;
            return;
        }
        if cmd == Command::Cancel {
            self.close_remote_editor();
            self.remote.pending.cancel();
            if self.remote.confirm != Some(Command::Upload) {
                self.remote.plan = None;
            }
            self.remote.confirm = None;
            self.remote.note.clear();
            return;
        }
        if self.remote.pending.busy() {
            return;
        }
        if let Command::Edit(field) = cmd {
            self.edit_remote(field, None, w, cx);
            return;
        }
        let mut number = None;
        let mut cmd = cmd;
        if let Command::Connect(join) = cmd {
            if self.sync_mode() != Mode::Room || self.remote.hub.is_some() {
                return;
            }
            if self.remote.inbox.is_some() {
                // 断线后未消费的内容不能被误认为来自下一个房间。
                self.remote.note = "请先预览或忽略上个房间收到的数据".into();
                return;
            }
            if self.remote.url.is_empty() {
                self.edit_remote(Field::Url, Some(join), w, cx);
                return;
            }
            if join {
                self.edit_remote(Field::Number, Some(true), w, cx);
                return;
            }
        } else if cmd == Command::Submit {
            let value = self.input.value();
            let launch = self.remote.launch;
            match self.remote.field {
                Some(Field::Url) => {
                    if let Some(url) = checked_address(&value).filter(|_| {
                        self.sync_mode() != Mode::Dav || webdav::credential_target(&value).is_ok()
                    }) {
                        self.remote.url = url;
                        self.remote.authenticated = false;
                        self.remote.note.clear();
                    } else {
                        self.remote.note =
                            "请提供不含账号、密码、查询参数和片段的 HTTPS 地址".into();
                        self.input.focus.focus(w, cx);
                        return;
                    }
                }
                Some(Field::Number) => {
                    let code = value.trim();
                    if code.is_empty()
                        || code.len() > 32
                        || !code
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                    {
                        self.remote.note = "请检查同步房间号".into();
                        self.input.focus.focus(w, cx);
                        return;
                    }
                    number = Some(code.to_string());
                    self.remote.note.clear();
                }
                None => return,
            }
            self.close_remote_editor();
            let Some(join) = launch else {
                return;
            };
            if join && number.is_none() {
                self.edit_remote(Field::Number, Some(true), w, cx);
                return;
            }
            cmd = Command::Connect(join);
        }
        let r = &mut self.remote;
        if cmd == Command::Upload
            && !r
                .plan
                .as_ref()
                .and_then(|p| p.file.as_ref())
                .is_some_and(RemoteFile::upload_allowed)
        {
            r.confirm = None;
            return;
        }
        if matches!(cmd, Command::Send(_)) && (r.users < 2 || r.room.is_none()) {
            r.confirm = None;
            r.note = "请等待接收设备加入".into();
            return;
        }
        if matches!(cmd, Command::Upload | Command::Send(_)) && r.confirm != Some(cmd) {
            r.confirm = Some(cmd);
            return;
        }
        r.confirm = None;
        match cmd {
            Command::Copy => {
                if let Some(room) = &r.room {
                    cx.write_to_clipboard(ClipboardItem::new_string(room.clone()));
                    r.note = "已复制连接码".into();
                }
            }
            Command::Qr => {
                if r.qr.take().is_none()
                    && let Some(room) = &r.room
                {
                    // 只对界面上的连接码本地编码，不包含服务地址、令牌或任何列表。
                    r.qr = QrCode::new(room.as_bytes()).ok().map(Arc::new);
                    if r.qr.is_none() {
                        r.note = "生成二维码失败".into();
                    }
                }
            }
            Command::Decline => {
                r.inbox = None;
                r.note.clear();
            }
            Command::Credential => {
                r.authenticated = !r.authenticated;
            }
            Command::Disconnect => {
                r.leave();
                r.note = "已断开连接".into();
            }
            Command::Connect(join) => {
                if r.hub.is_some() || r.mode(self.offline) != Mode::Room || join != number.is_some()
                {
                    return;
                }
                match Hub::connect(&r.url, number.as_deref()) {
                    Ok(hub) => {
                        r.hub = Some(hub);
                        r.note = "连接中…".into();
                        r.listener = Some(cx.spawn(async move |this, cx| {
                            loop {
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(150))
                                    .await;
                                let keep = this.update(cx, |h, cx| {
                                    let r = &mut h.remote;
                                    let mut changed = r.tick(Instant::now());
                                    for _ in 0..8 {
                                        let Some(e) = r.hub.as_mut().and_then(Hub::poll) else {
                                            break;
                                        };
                                        r.event(e);
                                        changed = true;
                                    }
                                    if changed {
                                        cx.notify();
                                    }
                                    r.hub.is_some()
                                });
                                if !matches!(keep, Ok(true)) {
                                    break;
                                }
                            }
                        }));
                    }
                    Err(_) => r.note = "无法连接，请检查同步服务地址和房间号".into(),
                }
            }
            Command::Inspect(list) => {
                let url = r.url.clone();
                let auth = r.authenticated;
                self.job(cx, move |db, cancel| {
                    let remote = webdav::preview(&url, auth, cancel).map_err(|e| e.to_string())?;
                    // 404 可条件创建。已有文件的类型检查独立于 ETag 和宽容的导入预览。
                    let remote_count = remote
                        .bytes()
                        .map_or(Some(0), |data| webdav::list_len(data, list));
                    let s = db.lock().map_err(|_| "数据库不可用")?;
                    let incoming = remote
                        .bytes()
                        .map(|data| s.preview_list(data, list))
                        .transpose()
                        .map_err(|_| "远端数据格式与所选列表不符，未进行写入")?;
                    let (local, removals) = match &incoming {
                        Some(plan) => s
                            .export_for_preview(plan)
                            .map_err(|_| "本地列表已变化或读取失败，请重新预览")?,
                        None => (
                            s.export_list(list).map_err(|_| "读取本地列表失败")?,
                            Some(0),
                        ),
                    };
                    drop(s);
                    let local_count =
                        webdav::list_len(&local, list).ok_or("本地列表格式无法核对")?;
                    Ok(Completed::Plan(Box::new(Plan {
                        incoming,
                        list,
                        requested_replace: false,
                        file: Some(RemoteFile {
                            remote,
                            local,
                            local_count,
                            remote_count,
                            removals,
                        }),
                    })))
                })
            }
            Command::Receive => {
                let Some((list, bytes, requested_replace)) = r.inbox.take() else {
                    return;
                };
                self.job(cx, move |db, _| {
                    let incoming = db
                        .lock()
                        .map_err(|_| "数据库不可用")?
                        .preview_list(&bytes, list)
                        .map_err(|_| "不支持的同步数据")?;
                    Ok(Completed::Plan(Box::new(Plan {
                        list,
                        incoming: Some(incoming),
                        file: None,
                        requested_replace,
                    })))
                })
            }
            Command::Upload => {
                let Some(file) = r.plan.take().and_then(|p| p.file) else {
                    return;
                };
                self.job(cx, move |_, cancel| {
                    file.remote
                        .upload(file.local, cancel)
                        .map_err(|e| e.to_string())?;
                    Ok(Completed::Done("远端文件已更新".into()))
                })
            }
            Command::Merge(replace) => {
                if !r.plan.as_ref().is_some_and(|p| p.can_merge(replace)) {
                    return;
                }
                let Some(plan) = r.plan.take().and_then(|p| p.incoming) else {
                    return;
                };
                self.job(cx, move |db, cancel| {
                    let mut db = db.lock().map_err(|_| "数据库不可用")?;
                    if cancel.load(Ordering::Acquire) {
                        return Err("已取消".into());
                    }
                    let n = db
                        .apply_exchange(plan, replace)
                        .map_err(|_| "预览已失效或合并失败，请重新预览")?;
                    Ok(Completed::Done(format!(
                        "已合并 {n} 条记录，可在文件同步中撤销"
                    )))
                })
            }
            Command::Send(list) => {
                self.job(cx, move |db, _| {
                    let data = db
                        .lock()
                        .map_err(|_| "数据库不可用")?
                        .export_list(list)
                        .map_err(|_| "读取列表失败")?;
                    if data == b"[]" {
                        return Err("本地列表为空，没有可发送的内容".into());
                    }
                    Ok(Completed::Payload(list, data))
                });
            }
            _ => {}
        }
    }

    fn job(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(Database, &AtomicBool) -> Result<Completed, String> + Send + 'static,
    ) {
        let db = self.db.clone();
        let participants = self.remote.participants_revision;
        let stop = self.remote.pending.begin();
        let token = stop.clone();
        self.remote.note = "正在处理…".into();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { f(db, &stop) })
                .await;
            if token.load(Ordering::Acquire) {
                return;
            }
            let _ = this.update(cx, |h, cx| {
                let r = &mut h.remote;
                if !r.pending.finish(&token) {
                    return;
                }
                match res {
                    Ok(Completed::Plan(p)) => {
                        r.plan = Some(p);
                        r.note.clear();
                    }
                    Ok(Completed::Done(s)) | Err(s) => r.note = s,
                    Ok(Completed::Payload(list, data)) => {
                        // 不请求 UWP 接收方清空列表。
                        r.note = if r.participants_revision == participants
                            && r.users >= 2
                            && r.hub
                                .as_ref()
                                .is_some_and(|hub| hub.send(list, false, data).is_ok())
                        {
                            "已提交发送请求"
                        } else {
                            "房间已变化或数据超出限制，未发送"
                        }
                        .into();
                    }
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

    #[test]
    fn offline_allows_inspecting_the_layout_but_never_remote_operations() {
        let r = Remote::default();
        assert!(r.mode(true) == Mode::File && r.mode(false) == Mode::Room);
        assert!(Command::Mode(Mode::Room).offline_allowed());
        assert!(Command::Mode(Mode::File).offline_allowed());
        for cmd in [
            Command::Mode(Mode::Dav),
            Command::Connect(true),
            Command::Connect(false),
            Command::Submit,
            Command::Credential,
            Command::Send(List::History),
            Command::Upload,
            Command::Receive,
            Command::Inspect(List::Keywords),
        ] {
            assert!(!cmd.offline_allowed());
        }
    }

    #[test]
    fn room_expiration_is_creator_only_and_closing_invalidates_the_active_code() {
        let mut r = Remote::default();
        r.event(Event::Connected {
            room_id: "TEST".into(),
            creator: true,
        });
        let start = r.started.unwrap();
        assert_eq!(r.seconds, Some(600));
        assert!(!r.tick(start + std::time::Duration::from_millis(999)));
        assert!(r.tick(start + std::time::Duration::from_secs(1)));
        assert_eq!(r.seconds, Some(599));
        assert!(r.tick(start + std::time::Duration::from_secs(601)));
        assert_eq!(r.seconds, Some(0));
        r.confirm = Some(Command::Send(List::History));
        r.qr = Some(Arc::new(QrCode::new(b"TEST").unwrap()));
        r.event(Event::Closed("已断开"));
        assert!(r.room.is_none() && r.qr.is_none() && r.confirm.is_none() && r.seconds.is_none());
        r.event(Event::Connected {
            room_id: "TEST".into(),
            creator: false,
        });
        assert!(r.seconds.is_none());
    }

    #[test]
    fn unchanged_count_does_not_keep_send_confirmation() {
        let mut r = Remote::default();
        r.event(Event::Users(2));
        let initial = r.participants_revision;
        r.confirm = Some(Command::Send(List::Favorites));
        r.event(Event::Users(2));
        assert!(r.confirm.is_none());
        assert_ne!(initial, r.participants_revision);
    }
    #[test]
    fn service_input_never_takes_secrets_or_insecure_transport() {
        for u in [
            "https://@dav.invalid/list.json",
            "https://dav.invalid\\example",
            "http://dav.invalid",
            "https://someone:pw@dav.invalid",
            "https://dav.invalid/a?key=test",
            "https://dav.invalid/path#test",
        ] {
            assert!(checked_address(u).is_none());
        }
        assert_eq!(
            checked_address("https://sync.invalid/list.json").as_deref(),
            Some("https://sync.invalid/list.json")
        );
    }
    #[test]
    fn remote_replacement_flag_never_causes_automatic_import() {
        let mut r = Remote::default();
        r.event(Event::Incoming {
            list: List::Favorites,
            overlay: true,
            data: b"[]".to_vec(),
        });
        assert!(r.plan.is_none() && r.inbox.is_some() && !r.pending.busy());
        assert!(matches!(&r.inbox, Some((List::Favorites, _, true))));
        r.leave();
        assert!(r.inbox.is_none());
    }
}
