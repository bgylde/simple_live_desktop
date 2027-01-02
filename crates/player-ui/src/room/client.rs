//! 桌面客户端和演示程序共用一个 Room。所有播放 URL 只留在内存。
use super::preferences::Preferences;
use super::*;
use crate::cli::LiveOptions;
pub use crate::station::Station;
use simple_live_chat::{Chat, Message, State as ChatState};
use simple_live_store::Store;
use std::cell::Cell;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

mod interaction;
pub(super) use interaction::Interaction;

pub(super) fn station_screen(
    state: State,
    enabled: bool,
    colored: bool,
) -> simple_live_danmaku::Screen {
    // 暂停时媒体时钟冻结，屏幕队列不会自然过期。互动连接仍服务右栏。
    simple_live_danmaku::Screen::new(enabled && state != State::Paused, colored)
}

type AvatarFuture = std::pin::Pin<Box<dyn Future<Output = Option<Arc<gpui::RenderImage>>> + Send>>;
pub(super) type NoticeLoader = Box<dyn Fn(String) -> AvatarFuture + Send + Sync>;

pub struct PreparedStation {
    station: Station,
    settings: Preferences,
    notice_loader: Option<NoticeLoader>,
    badge: Option<(&'static str, Arc<gpui::Image>)>,
    switcher: Option<(
        crate::station::FavoritesProvider,
        crate::station::SwitchRoomCallback,
    )>,
}

fn room_caption(title: &str, anchor: &str) -> String {
    match (title.trim(), anchor.trim()) {
        ("", "") => simple_live_fluent::APP_NAME.into(),
        ("", name) | (name, "") => name.into(),
        (name, user) if name == user => name.into(),
        (name, user) => format!("{name} - {user}"),
    }
}

impl PreparedStation {
    pub fn avatar_url(&self) -> &str {
        &self.station.room.avatar
    }

    pub fn with_site_badge(mut self, label: &'static str, logo: Arc<gpui::Image>) -> Self {
        self.badge = Some((label, logo));
        self
    }

    pub fn with_room_switcher(
        mut self,
        provider: crate::station::FavoritesProvider,
        on_switch: crate::station::SwitchRoomCallback,
    ) -> Self {
        self.switcher = Some((provider, on_switch));
        self
    }

    /// 复用桌面端头像下载器的无凭据 HTTPS、禁止重定向、超时和解码尺寸限制。
    /// 不配置下载器时只显示本地头像占位。
    pub fn with_notice_avatars<F, Fut>(mut self, loader: F) -> Self
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<Arc<gpui::RenderImage>>> + Send + 'static,
    {
        self.notice_loader = Some(Box::new(move |url| Box::pin(loader(url))));
        self
    }
}

impl Station {
    /// 在站点解析任务的后台线程读取偏好。
    pub fn prepare(self) -> Result<PreparedStation> {
        let settings = {
            let db = self.store.lock().map_err(|_| anyhow!("数据库不可用"))?;
            Preferences::load(&db)
        };
        Ok(PreparedStation {
            station: self,
            settings,
            notice_loader: None,
            badge: None,
            switcher: None,
        })
    }
}

type Recorder = std::thread::JoinHandle<Result<()>>;

mod host;
pub use host::PlayerHost;

impl PlayerHost {
    /// 同一套会话工厂供主窗口内导航和独立窗口使用。预检失败时不改变主窗口外观。
    fn build(
        &self,
        prepared: PreparedStation,
        avatar: gpui::Task<Option<Arc<gpui::RenderImage>>>,
        mut options: Options,
        back: Option<ReturnToHome>,
    ) -> Result<impl FnOnce(&mut Window, &mut App) -> Entity<Room> + use<>> {
        let PreparedStation {
            station,
            settings,
            notice_loader,
            badge,
            switcher,
        } = prepared;
        // 直接使用已解析的元数据，GPUI 的平台窗口标题在此时可能仍为空。
        let title = room_caption(&station.room.title, &station.room.anchor);
        let caption = match &badge {
            Some((_, logo)) => simple_live_fluent::caption::Caption::with_logo(title, logo.clone()),
            None => simple_live_fluent::caption::Caption::new(title),
        };
        settings.apply_options(&mut options);
        anyhow::ensure!(
            !station.qualities.is_empty() && !station.sources.is_empty(),
            "没有可用线路"
        );
        let session = self.allocate(options.metrics.as_deref())?;
        let serial = session.serial;
        let workers = session.workers.clone();
        let capture = session.capture.clone();
        let errors = session.failure.clone();
        let metrics = session.metrics.take();
        let host = self.clone();
        let lease = host::Lease(session);
        options.live = Some(Box::new(LiveOptions {
            primary: station.sources[0].stream.clone(),
            switch: None,
            alternate: station.sources.get(1).map(|track| track.stream.clone()),
            refresh: None,
            automatic: None,
        }));
        Ok(move |window: &mut Window, cx: &mut App| {
            cx.new(move |cx| {
                let mut room = Room::new(
                    options,
                    workers,
                    capture,
                    metrics,
                    (errors, back),
                    window,
                    cx,
                );
                room.caption = Some(caption);
                if room.renderer.is_none() {
                    return room;
                }
                room.comments.external();
                room.avatar_job = Some(cx.spawn(async move |this, cx| {
                    if let Some(image) = avatar.await {
                        let _ = this.update(cx, |room, cx| {
                            room.panel.update(cx, |p, cx| {
                                p.set_avatar(image, cx.reduce_motion());
                                cx.notify();
                            });
                        });
                    }
                }));
                if room.live.is_some() {
                    settings.attach(&mut room, cx);
                    // 空库也要记住本次实际采用的默认音量和侧栏宽度，供关闭时比对。
                    let initial = Preferences::snapshot(&room, cx);
                    let db = station.store.clone();
                    cx.on_release(move |room, cx| {
                        let prefs = Preferences::snapshot(room, cx);
                        if let Err(error) = host.save(db, prefs, initial) {
                            room.failure.replace(Some(error));
                        }
                    })
                    .detach();
                }
                use simple_live_sites::Interaction as Params;
                let chat = match (station.room.site.as_str(), station.chat_params.as_ref()) {
                    ("bilibili", Some(Params::Bilibili(auth))) => {
                        Some(Chat::bilibili_auth(&station.room.id, auth))
                    }
                    ("bilibili", _) => Some(Chat::connect(&station.room.id)),
                    ("huya", Some(Params::HuyaWithPresenter { channel, presenter })) => Some(
                        Chat::huya_with_presenter(&station.room.id, *channel, Some(*presenter)),
                    ),
                    ("huya", Some(Params::Huya(channel))) => {
                        Some(Chat::huya_channel(&station.room.id, *channel))
                    }
                    ("huya", _) => Some(Chat::huya(&station.room.id)),
                    ("douyu", _) => Some(Chat::douyu(&station.room.id)),
                    ("douyin", Some(Params::Douyin(endpoint))) => {
                        Some(Chat::douyin_guest(endpoint))
                    }
                    ("douyin", Some(Params::DouyinFetch(guest))) => Some(Chat::douyin_fetch(guest)),
                    _ => None,
                };
                room.panel.update(cx, |p, cx| {
                    if station.room.site == "bilibili"
                        && let Some(loader) = notice_loader
                    {
                        p.attach_notice_avatars(loader, cx);
                    }
                    p.paid.enabled = matches!(station.room.site.as_str(), "douyu" | "huya");
                    if let Some((provider, on_switch)) = switcher {
                        p.attach_switcher(
                            provider,
                            on_switch,
                            station.room.site.clone(),
                            station.room.id.clone(),
                        );
                    }
                    p.set_station(badge, &station.room.anchor, station.room.online);
                    p.status = if chat.is_none() {
                        "当前房间未提供可用的公开互动入口"
                    } else {
                        "连接互动服务…"
                    }
                    .into();
                    cx.notify();
                });
                let snapshot = (station.room.site == "bilibili")
                    .then(|| room.load_paid(station.room.id.clone(), cx));
                room.station = Some(Playing {
                    snapshot,
                    serial,
                    _lease: lease,
                    station,
                    chat,
                    history: None,
                    interaction: Interaction::default(),
                    recorded: false,
                    saving: false,
                    request: None,
                    quality: 0,
                    route: 0,
                    chat_at: None,
                });
                room
            })
        })
    }

    /// 只接收本地文件的嵌入验收入口，沿用正式播放器的窗口、音画、截图及资源回收。
    pub fn embed_local(
        &self,
        options: Options,
        fixture_badge: Option<(&'static str, Arc<gpui::Image>)>,
        window: &mut Window,
        cx: &mut App,
        back: impl FnOnce(&mut Window, &mut App) + 'static,
    ) -> Result<gpui::AnyView> {
        anyhow::ensure!(
            options.input.is_some() && options.live.is_none(),
            "需要本地媒体文件"
        );
        let session = self.allocate(options.metrics.as_deref())?;
        let lease = host::Lease(session.clone());
        window.set_window_title(&simple_live_fluent::caption::window_title("本地播放"));
        window.set_background_appearance(WindowBackgroundAppearance::Transparent);
        let view = cx.new(move |cx| {
            let mut room = Room::new(
                options,
                session.workers.clone(),
                session.capture.clone(),
                session.metrics.take(),
                (session.failure.clone(), Some(Box::new(back))),
                window,
                cx,
            );
            room.caption = Some(simple_live_fluent::caption::Caption::new("本地播放"));
            if fixture_badge.is_some() {
                room.panel.update(cx, |p, cx| {
                    p.set_station(fixture_badge, "合成主播 · 用于验证长昵称省略", 123456);
                    #[cfg(feature = "ui-checks")]
                    {
                        // 离线窗口验收需要一个放不满视口的短列表。
                        p.limit = 3;
                    }
                    cx.notify();
                });
            }
            if std::env::var("SIMPLE_LIVE_DESKTOP_CHECK_NOTICES").as_deref() == Ok("1") {
                room.panel.update(cx, |p, cx| {
                    p.host_name = "合成主播".into();
                    p.set_popularity(123456);
                    p.paid.begin();
                    p.paid.complete(Ok(fixture_notices()));
                    cx.notify();
                });
            }
            cx.on_release(move |_, _| drop(lease)).detach();
            room
        });
        Ok(view.into())
    }

    pub fn embed(
        &self,
        prepared: PreparedStation,
        avatar: gpui::Task<Option<Arc<gpui::RenderImage>>>,
        options: Options,
        window: &mut Window,
        cx: &mut App,
        back: impl FnOnce(&mut Window, &mut App) + 'static,
    ) -> Result<gpui::AnyView> {
        self.mount(prepared, avatar, options, window, cx, Some(Box::new(back)))
    }

    /// 房间页已在独立窗口中显示，复用其 HWND。退出播放时直接关闭该窗口。
    pub fn mount_window(
        &self,
        prepared: PreparedStation,
        avatar: gpui::Task<Option<Arc<gpui::RenderImage>>>,
        options: Options,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<gpui::AnyView> {
        self.mount(prepared, avatar, options, window, cx, None)
    }

    fn mount(
        &self,
        prepared: PreparedStation,
        avatar: gpui::Task<Option<Arc<gpui::RenderImage>>>,
        options: Options,
        window: &mut Window,
        cx: &mut App,
        back: Option<ReturnToHome>,
    ) -> Result<gpui::AnyView> {
        let title = prepared.station.window_title();
        let build = self.build(prepared, avatar, options, back)?;
        window.set_window_title(&title);
        window.set_background_appearance(WindowBackgroundAppearance::Transparent);
        Ok(build(window, cx).into())
    }

    pub fn open(
        &self,
        prepared: PreparedStation,
        avatar: gpui::Task<Option<Arc<gpui::RenderImage>>>,
        options: Options,
        cx: &mut App,
    ) -> Result<()> {
        let title = prepared.station.window_title();
        let build = self.build(prepared, avatar, options, None)?;
        let failure = self.open_error();
        let bounds = Bounds::centered(None, size(px(1280.), px(720.)), cx);
        let opening = cx.open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                inactive_frame_interval: None,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(360.), px(230.))),
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            },
            build,
        );
        cx.spawn(async move |_| {
            if let Err(err) = opening.await {
                failure.replace(Some(err));
            }
        })
        .detach();
        Ok(())
    }
}

pub(super) struct Playing {
    pub(super) serial: u64,
    _lease: host::Lease,
    pub station: Station,
    chat: Option<Result<Chat, simple_live_chat::Error>>,
    pub(super) history: Option<panel::history::Handoff>,
    pub(super) interaction: Interaction,
    chat_at: Option<Instant>,
    recorded: bool,
    pub(super) saving: bool,
    request: Option<Arc<AtomicBool>>,
    snapshot: Option<Arc<AtomicBool>>,
    pub quality: usize,
    pub route: usize,
}

impl Drop for Playing {
    fn drop(&mut self) {
        for job in [self.request.take(), self.snapshot.take()]
            .into_iter()
            .flatten()
        {
            job.store(true, Ordering::Release);
        }
    }
}

impl Room {
    fn load_paid(&mut self, id: String, cx: &mut Context<Self>) -> Arc<AtomicBool> {
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        self.activity.paid_snapshot = Some("loading");
        self.panel.update(cx, |panel, _| panel.paid.begin());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { simple_live_chat::bilibili_super_chats(&id, &stop) })
                .await;
            let _ = this.update(cx, |room, cx| {
                room.activity.paid_snapshot = Some(match &result {
                    Ok(list) if list.is_empty() => "empty",
                    Ok(_) => "loaded",
                    Err(simple_live_chat::Error::Denied) => "denied",
                    Err(simple_live_chat::Error::Timeout) => "timeout",
                    Err(simple_live_chat::Error::Network) => "network",
                    Err(simple_live_chat::Error::Protocol) => "protocol",
                    Err(_) => "failed",
                });
                room.panel.update(cx, |panel, cx| {
                    panel.paid.complete(result);
                    cx.notify();
                });
            });
        })
        .detach();
        cancel
    }

    pub(super) fn copy_playback_link(&self, window: &Window, cx: &mut Context<Self>) {
        if !window.is_window_active() || self.station.is_none() || self.closing {
            return;
        }
        let source = self
            .live
            .as_ref()
            .and_then(|l| l.current_source(self.session.generation()));
        let message = match source {
            Some(link)
                if matches!(self.session.state(), State::Playing | State::Paused)
                    && self.local.as_ref().is_some_and(|p| p.presented() > 0)
                    && !link.expired() =>
            {
                if link.copy_link_for_user(native::copy_playback_link) {
                    "已复制当前播放直链"
                } else {
                    "无法复制播放直链"
                }
            }
            _ => "当前线路不可用",
        };
        self.station_notice(message, cx);
    }

    pub(super) fn station_notice(&self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.panel.update(cx, |panel, cx| {
            panel.notice = text.into();
            cx.notify()
        });
    }

    pub(super) fn poll_station(&mut self, window: &Window, cx: &mut Context<Self>) {
        let p = self.station.as_mut().unwrap();
        if !p.recorded && self.submitted > 0 {
            p.recorded = true;
            let store = p.station.store.clone();
            let room = p.station.saved();
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(
                        async move { store.lock().is_ok_and(|db| db.record_watch(&room).is_ok()) },
                    )
                    .await;
                if !result {
                    let _ = this.update(cx, |r, cx| r.station_notice("未能写入历史记录", cx));
                }
            })
            .detach();
        }
        if p.chat_at
            .is_some_and(|t| t.elapsed() < Duration::from_millis(90))
        {
            return;
        }
        p.chat_at = Some(Instant::now());
        let visible = !self.closing && window.is_visible() && !self.occluded();
        let sidebar = visible && self.layout(window).side > 0.;
        let drawer = visible && self.ui.drawer.as_ref().is_some_and(|d| d.chat());
        let interaction = sidebar && self.panel.read(cx).chat_tab();
        let p = self.station.as_mut().unwrap();
        if self.panel.read(cx).paid.enabled {
            self.panel
                .update(cx, |panel, cx| panel.tick_paid(sidebar, drawer, cx));
        }
        let state = match &p.chat {
            Some(Ok(chat)) => (Some(chat.state()), chat.dropped()),
            Some(Err(err)) => (Some(ChatState::Failed(*err)), 0),
            None => (None, 0),
        };
        let first_connection = !p.interaction.connected && state.0 == Some(ChatState::Connected);
        if p.interaction.observe(state) {
            if first_connection {
                self.ui.chat_revision = None;
            }
            let mut text = match state.0 {
                Some(ChatState::Connecting) => "正在连接弹幕…".to_owned(),
                Some(ChatState::Connected) => "实时互动".to_owned(),
                Some(ChatState::Reconnecting) => "弹幕重连中…".to_owned(),
                Some(ChatState::Failed(e)) => e.to_string(),
                None => "当前房间未提供可用的公开互动入口".to_owned(),
            };
            if state.1 > 0 {
                text.push_str(&format!(" · 已丢弃 {} 条", state.1));
            }
            self.panel.update(cx, |panel, cx| {
                if first_connection {
                    panel.start_receiving(self.session.generation());
                }
                panel.status = text;
                if interaction {
                    cx.notify();
                }
            });
        }
        let Some(Ok(chat)) = &p.chat else { return };
        let mut batch = Vec::new();
        let mut paid = Vec::new();
        let mut heat = None;
        let generation = self.session.generation();
        let at = self.session.position();
        for _ in 0..simple_live_danmaku::MAX_BATCH {
            let Some(event) = chat.try_recv() else { break };
            let (user, text, rgb, placement, emotes) = match event {
                Message::Popularity(n) => {
                    p.interaction.popularity_updates += 1;
                    heat = Some(n);
                    continue;
                }
                message @ (Message::SuperChat { .. } | Message::Pinned(_)) => {
                    p.interaction.paid += 1;
                    paid.push(message);
                    continue;
                }
                Message::Danmaku {
                    user,
                    text,
                    color,
                    placement,
                    emotes,
                } => (user, text, color, placement, emotes),
            };
            if self.settings.block_emotes && emotes.blockable {
                continue;
            }
            let kind = p.interaction.placement(placement);
            batch.push(simple_live_danmaku::Message {
                id: p.interaction.messages,
                generation,
                at,
                images: emotes.images,
                user: Some(user.into()),
                text: text.into(),
                kind,
                style: simple_live_danmaku::Style {
                    rgb,
                    ..Default::default()
                },
                priority: 0,
            });
        }
        if !paid.is_empty() || heat.is_some() {
            self.panel.update(cx, |panel, cx| {
                if let Some(n) = heat {
                    panel.set_popularity(n.into());
                }
                let notify = sidebar || (drawer && !paid.is_empty());
                panel.paid.receive(paid);
                if notify {
                    cx.notify();
                }
            });
        }
        if !batch.is_empty() {
            p.interaction.admitted += self.comments.ingest(
                at,
                generation,
                &batch,
                station_screen(self.session.state(), self.enabled, self.settings.colored),
            );
            if let Some(history) = &mut p.history {
                history.trim(self.panel.read(cx).limit, self.comments.chat_len());
            }
        }
        // 复用现有互动轮询补交节流窗口内的最后一批。暂停时没有视频帧驱动，
        // 即使本轮无新消息也需检查。只通知有变化的可见面板，不唤醒播放层。
        let stamp = (generation, self.comments.chat_revision());
        if self.ui.station_chat_due(stamp, interaction) {
            self.sync_chat(true, cx);
        }
    }

    pub(super) fn toggle_favorite(&mut self, cx: &mut Context<Self>) {
        let gamepad = self.gamepad.info.shown();
        let Some(p) = self.station.as_mut() else {
            return;
        };
        if p.saving {
            return;
        }
        p.saving = true;
        let enable = !p.station.favorite;
        let db = p.station.store.clone();
        let room = p.station.saved();
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move {
                    db.lock()
                        .is_ok_and(|db| db.set_favorite(&room, enable).is_ok())
                })
                .await;
            let _ = this.update(cx, |r, cx| {
                let p = r.station.as_mut().unwrap();
                p.saving = false;
                if saved {
                    p.station.favorite = enable;
                }
                if gamepad {
                    r.gamepad.info.favorite(saved, enable, cx);
                }
                r.station_notice(
                    if !saved {
                        "关注操作失败"
                    } else if enable {
                        "已添加到关注"
                    } else {
                        "已取消关注"
                    },
                    cx,
                );
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn choose_route(
        &mut self,
        selected: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let p = self.station.as_mut().unwrap();
        if p.request.is_some() {
            return Ok(());
        }
        if p.station.sources.len() < 2 {
            self.station_notice("当前仅有一条可用线路", cx);
            return Ok(());
        }
        let i = selected.unwrap_or_else(|| (p.route + 1) % p.station.sources.len());
        if i >= p.station.sources.len() || selected == Some(p.route) {
            return Ok(());
        }
        let src = p.station.sources[i].stream.clone();
        let previous = self.session.generation();
        self.replace_source(Some(src))?;
        self.handoff_station_chat(previous, cx);
        let p = self.station.as_mut().unwrap();
        p.route = i;
        let next = &p.station.sources;
        self.live
            .as_mut()
            .unwrap()
            .set_alternate((next.len() > 1).then(|| next[(i + 1) % next.len()].stream.clone()));
        self.station_notice(format!("已切换到线路 {}", i + 1), cx);
        Ok(())
    }

    pub(super) fn fetch_tracks(&mut self, next: bool, automatic: bool, cx: &mut Context<Self>) {
        let Some(p) = self.station.as_ref() else {
            return;
        };
        let i = (p.quality + usize::from(next)) % p.station.qualities.len();
        self.choose_quality(i, next, automatic, cx);
    }

    pub(super) fn choose_quality(
        &mut self,
        i: usize,
        next: bool,
        automatic: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.station.as_mut() else {
            return;
        };
        if let Some(active) = p.request.as_ref() {
            if !automatic {
                return;
            }
            // 已过期的播放代上仍在查询清晰度，不能再接受它的返回值。
            active.store(true, Ordering::Release);
        }
        if next && p.station.qualities.len() < 2 {
            self.station_notice("当前仅有一个可用清晰度", cx);
            return;
        }
        if i >= p.station.qualities.len() || (next && i == p.quality) {
            return;
        }
        let quality = p.station.qualities[i].clone();
        let room = p.station.room.clone();
        let site = p.station.site.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let current = cancel.clone();
        let generation = self.session.generation();
        p.request = Some(cancel.clone());
        self.station_notice("正在获取播放线路…", cx);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { site.streams(&room, &quality, &cancel) })
                .await;
            let _ = this.update(cx, |r, cx| {
                let p = r.station.as_mut().unwrap();
                if !accept_response(&mut p.request, &current, generation, r.session.generation()) {
                    return;
                }
                let msg = match result {
                    Ok(sources) if !sources.is_empty() => {
                        let route = if !next && p.route < sources.len() {
                            p.route
                        } else {
                            0
                        };
                        let stream = sources[route].stream.clone();
                        let opened = if automatic {
                            r.refresh_live(stream)
                        } else {
                            r.replace_source(Some(stream))
                        };
                        if opened.is_ok() {
                            if next && !automatic {
                                r.handoff_station_chat(generation, cx);
                            }
                            let p = r.station.as_mut().unwrap();
                            p.quality = i;
                            p.route = route;
                            r.live.as_mut().unwrap().set_alternate(
                                (sources.len() > 1)
                                    .then(|| sources[(route + 1) % sources.len()].stream.clone()),
                            );
                            p.station.sources = sources;
                            format!("{} · 线路 {}", p.station.qualities[i].label, route + 1)
                        } else {
                            "当前状态无法换源，请恢复播放后重试".into()
                        }
                    }
                    Err(simple_live_sites::SiteError::Forbidden) if next => {
                        // 站点宣传的低档也可能返回当前档位，保留正在播放的连接。
                        let p = r.station.as_mut().unwrap();
                        p.station.qualities.remove(i);
                        if i < p.quality {
                            p.quality -= 1;
                        }
                        "站点未提供所选清晰度，继续当前播放".into()
                    }
                    Err(e) => e.to_string(),
                    _ => "没有可用线路".into(),
                };
                r.station_notice(msg, cx);
                cx.notify();
            });
        })
        .detach();
    }
}

// 过期任务不能清掉更新的请求标记，也不能在切换会话后改写轨道。
fn accept_response(
    active: &mut Option<Arc<AtomicBool>>,
    token: &Arc<AtomicBool>,
    expected: u64,
    generation: u64,
) -> bool {
    if !active.as_ref().is_some_and(|job| Arc::ptr_eq(job, token)) {
        return false;
    }
    *active = None;
    generation == expected && !token.load(Ordering::Acquire)
}

/// 仅离线合成目录的本地验收入口使用，和站点消息、用户记录隔离。
fn fixture_notices() -> Vec<Message> {
    (1..=18u64)
        .map(|id| {
            let (color, bottom_color) = if id % 2 == 0 {
                (0xffdfb9, 0xe87918)
            } else {
                (0xbee8ff, 0x1565c0)
            };
            let start_time = 1_735_689_600 + id * 60;
            Message::SuperChat {
                id: Some(id),
                avatar: None,
                user: format!("离线观众 {id:02}"),
                text: format!("测试留言 {id:02}"),
                price: 30,
                start_time,
                end_time: start_time + 60,
                color,
                bottom_color,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_track_response_cannot_commit_or_clear_replacement() {
        let old = Arc::new(AtomicBool::new(false));
        let new = Arc::new(AtomicBool::new(false));
        let mut active = Some(new.clone());
        assert!(!accept_response(&mut active, &old, 7, 7));
        assert!(accept_response(&mut active, &new, 7, 7));
        assert!(!accept_response(&mut active, &new, 7, 7));
        active = Some(new.clone());
        assert!(!accept_response(&mut active, &new, 7, 8));
        assert!(active.is_none());
        old.store(true, Ordering::Release);
        active = Some(old.clone());
        assert!(!accept_response(&mut active, &old, 7, 7));
    }
}

#[test]
fn caption_joins_available_room_metadata_without_stray_separators() {
    assert_eq!(room_caption(" 直播标题 ", " 主播 "), "直播标题 - 主播");
    assert_eq!(room_caption("  ", "主播"), "主播");
    assert_eq!(room_caption("直播标题", ""), "直播标题");
    assert_eq!(room_caption("主播", "主播"), "主播");
    assert_eq!(room_caption("", ""), "Simple Live");
}
