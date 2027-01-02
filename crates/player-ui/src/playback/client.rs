use super::*;
use crate::{Station, cli::LiveOptions};
use controls::{Menu, Pane};
use gpui::{AnyView, Image, RenderImage, Task, img};
use preferences::Preferences;
use simple_live_danmaku::Settings;
use std::sync::atomic::AtomicBool;

mod controls;
mod preferences;

pub(super) const INLINE_CHAT: f32 = 710.;
const CHAT_POLL_INTERVAL: Duration = Duration::from_millis(200);

type Avatar = Task<Option<Arc<RenderImage>>>;
type Badge = (&'static str, Arc<Image>);

pub struct PreparedStation {
    station: Station,
    prefs: Preferences,
    badge: Option<Badge>,
    switcher: Option<(
        crate::station::FavoritesProvider,
        crate::station::SwitchRoomCallback,
    )>,
}

impl Station {
    pub fn prepare(self) -> Result<PreparedStation> {
        let prefs = {
            let db = self.store.lock().map_err(|_| anyhow!("数据库不可用"))?;
            Preferences::load(&db)?
        };
        Ok(PreparedStation {
            station: self,
            prefs,
            badge: None,
            switcher: None,
        })
    }
}

impl PreparedStation {
    pub fn avatar_url(&self) -> &str {
        &self.station.room.avatar
    }
    pub fn with_site_badge(mut self, name: &'static str, logo: Arc<Image>) -> Self {
        self.badge = Some((name, logo));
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
}

#[derive(Default)]
struct Retries {
    alternates: usize,
    douyin_flv_rejected: bool,
    refreshed: bool,
    reopens: usize,
}

#[derive(Debug, PartialEq)]
enum Recovery {
    Alternate,
    Refresh,
}

impl Retries {
    // 同一轮播放最多重开六次。拒绝的 Location 永不跟随，只向原站请求一次新地址。
    fn next(
        &mut self,
        site: &str,
        count: usize,
        error: player_ffmpeg::MediaError,
    ) -> Option<Recovery> {
        if self.reopens >= 6 || count == 0 {
            return None;
        }
        let has_alternate = self.alternates < count - 1;
        // 抖音的公开 FLV 校验 CDN 域名，HLS 备线只允许同源。两条线路均拒绝
        // 跳转时，最后的 redirect_origin 不能掩盖前面 FLV 的 redirect_domain。
        let reason = error.redirect_reason();
        let rejected = matches!(site, "bilibili" | "douyin") && reason == Some("redirect_domain");
        self.douyin_flv_rejected |= site == "douyin" && rejected;
        let blocked_backup =
            site == "douyin" && self.douyin_flv_rejected && reason == Some("redirect_origin");
        let refresh_routes = !has_alternate && (rejected || blocked_backup);
        let action = if !self.refreshed
            && (refresh_routes || matches!(error.kind, "expired" | "forbidden"))
        {
            self.refreshed = true;
            self.alternates = 0;
            Recovery::Refresh
        } else if has_alternate
            && matches!(
                error.kind,
                "network"
                    | "timeout"
                    | "eof"
                    | "not_found"
                    | "invalid_input"
                    | "invalid_data"
                    | "no_video"
                    | "queue_stalled"
                    | "unsupported_codec"
                    | "expired"
                    | "forbidden"
            )
        {
            self.alternates += 1;
            Recovery::Alternate
        } else {
            return None;
        };
        self.reopens += 1;
        Some(action)
    }
}

pub(super) struct Room {
    station: Station,
    switcher: Option<(
        crate::station::FavoritesProvider,
        crate::station::SwitchRoomCallback,
    )>,
    fav_items: Vec<crate::station::SwitchRoomItem>,
    avatar: Option<Arc<RenderImage>>,
    badge: Option<Badge>,
    chat: chat::Panel,
    chat_view: gpui::Entity<ChatView>,
    visible: bool,
    compact: bool,
    overlay: bool,
    style: Settings,
    menu: Option<Menu>,
    notice_until: Option<Instant>,
    quality: usize,
    request: Option<Arc<AtomicBool>>,
    route: usize,
    retries: Retries,
    saving: bool,
    warning: Option<&'static str>,
}

// 弹幕按显示刷新率绘制，互动列表只在内容或交互变化时重排。
struct ChatView(gpui::WeakEntity<Player>);

impl Render for ChatView {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(player) = self.0.upgrade() else {
            return div();
        };
        let player = player.read(cx);
        let Some(room) = &player.room else {
            return div();
        };
        room.chat
            .render(Palette::new(player.playback.options.theme, w))
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        self.cancel_request();
    }
}

impl Room {
    fn invalidate_chat(&self, cx: &mut App) {
        cx.notify(self.chat_view.entity_id());
    }

    fn notice(&mut self, message: &'static str) {
        self.warning = Some(message);
        self.notice_until = Some(Instant::now() + Duration::from_secs(3));
    }

    pub(super) fn reset_overlay(&mut self) {
        self.chat.enable_overlay(false);
    }

    pub(super) fn cancel_request(&mut self) {
        if let Some(token) = self.request.take() {
            token.store(true, Ordering::Release);
        }
    }

    pub(super) fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    pub(super) fn layout(&mut self, width: f32, mode: VideoMode, changed: bool) {
        if changed {
            self.menu = None;
        }
        self.compact = !mode.allows_sidebar(width);
        if !self.compact && self.showing(Pane::Chat) {
            self.visible = true;
            self.menu = None;
        }
    }

    pub(super) fn draw_overlay(
        &mut self,
        mut screen: Div,
        aspect: Option<f32>,
        frame_at: Instant,
        cx: &App,
    ) -> Div {
        self.chat.enable_overlay(aspect.is_some() && self.overlay);
        self.chat.set_style(self.style);
        if let Some(aspect) = aspect
            && self.overlay
        {
            screen = screen.child(self.chat.overlay(aspect, frame_at, cx));
        }
        if let Some(message) = self
            .warning
            .or(self.request.is_some().then_some("正在获取播放线路…"))
        {
            screen = screen.child(
                div()
                    .absolute()
                    .top(px(16.))
                    .rounded(px(6.))
                    .bg(rgb(0x222222))
                    .text_color(rgb(0xffffff))
                    .p(px(10.))
                    .child(message),
            );
        }
        screen
    }

    pub(super) fn record_watch(&self, cx: &Context<Player>) {
        let db = self.station.store.clone();
        let room = self.station.saved();
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move { db.lock().is_ok_and(|db| db.record_watch(&room).is_ok()) })
                .await;
            if !saved {
                let _ = this.update(cx, |p, cx| {
                    if let Some(room) = &mut p.room {
                        room.notice("历史记录保存失败");
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

impl PlayerHost {
    pub fn embed_local(
        &self,
        options: Options,
        _: Option<Badge>,
        w: &mut Window,
        cx: &mut App,
        back: impl FnOnce(&mut Window, &mut App) + 'static,
    ) -> Result<AnyView> {
        ensure!(
            options.input.is_some() && options.live.is_none(),
            "需要本地媒体文件"
        );
        let startup = Player::prepare(options, self.clone())?;
        w.set_window_title(&simple_live_fluent::caption::window_title("本地播放"));
        Ok(cx
            .new(|cx| startup.mount(Some(Box::new(back)), None, w, cx))
            .into())
    }

    pub fn mount_window(
        &self,
        prepared: PreparedStation,
        avatar: Avatar,
        options: Options,
        w: &mut Window,
        cx: &mut App,
    ) -> Result<AnyView> {
        self.mount(prepared, avatar, options, w, cx, None)
    }

    pub fn embed(
        &self,
        prepared: PreparedStation,
        avatar: Avatar,
        options: Options,
        w: &mut Window,
        cx: &mut App,
        back: impl FnOnce(&mut Window, &mut App) + 'static,
    ) -> Result<AnyView> {
        self.mount(prepared, avatar, options, w, cx, Some(Box::new(back)))
    }

    fn mount(
        &self,
        prepared: PreparedStation,
        avatar: Avatar,
        mut options: Options,
        w: &mut Window,
        cx: &mut App,
        back: Option<Back>,
    ) -> Result<AnyView> {
        let PreparedStation {
            station,
            prefs,
            badge,
            switcher,
        } = prepared;
        ensure!(
            !station.sources.is_empty() && !station.qualities.is_empty(),
            "没有可用线路"
        );
        prefs.apply(&mut options);
        options.live = Some(Box::new(LiveOptions {
            primary: station.sources[0].stream.clone(),
            alternate: None,
            refresh: None,
            switch: None,
            automatic: None,
        }));
        let startup = Player::prepare(options, self.clone())?;
        w.set_window_title(&station.window_title());
        Ok(cx
            .new(|cx| {
                let mut player = startup.mount(back, None, w, cx);
                player.brightness = prefs.brightness;
                let overlay = prefs.basic.danmaku;
                let chat = chat::Panel::new(&station, prefs.basic.clone());
                let owner = cx.weak_entity();
                player.room = Some(Room {
                    station,
                    switcher,
                    fav_items: Vec::new(),
                    badge,
                    chat,
                    chat_view: cx.new(|_| ChatView(owner)),
                    visible: true,
                    compact: false,
                    overlay,
                    style: prefs.style,
                    menu: None,
                    notice_until: None,
                    quality: 0,
                    request: None,
                    route: 0,
                    retries: Retries::default(),
                    avatar: None,
                    saving: false,
                    warning: None,
                });
                player.track_preferences(prefs, cx);
                cx.spawn(async move |this, cx| {
                    if let Some(image) = avatar.await {
                        let _ = this.update(cx, |p, cx| {
                            if let Some(room) = &mut p.room {
                                room.avatar = Some(image);
                            }
                            cx.notify();
                        });
                    }
                })
                .detach();
                // 暂停、音视频中断时，侧栏仍按独立频率接收互动；播放中
                // Player::poll 也按相同间隔轮询，避免依赖后台定时器准时唤醒。
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(CHAT_POLL_INTERVAL).await;
                        if this
                            .update(cx, |p, cx| {
                                p.poll_chat(cx);
                                if let Some(room) = &mut p.room
                                    && room.notice_until.is_some_and(|at| Instant::now() >= at)
                                {
                                    room.warning = None;
                                    room.notice_until = None;
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
                player
            })
            .into())
    }
}

impl Player {
    // 播放中的每帧都会调用；与后台定时器共用节流时间，任一先到都能消费弹幕。
    pub(super) fn poll_chat(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        if now.saturating_duration_since(self.chat_polled_at) < CHAT_POLL_INTERVAL {
            return;
        }
        self.chat_polled_at = now;
        let Some(room) = &mut self.room else {
            return;
        };
        if room.chat.poll() && (room.inline_chat() || room.showing(Pane::Chat)) {
            room.invalidate_chat(cx);
        }
    }

    pub(super) fn recover(
        &mut self,
        error: player_ffmpeg::MediaError,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(room) = self.room.as_mut() else {
            return false;
        };
        if room.request.is_some() {
            return false;
        }
        let count = room.station.sources.len();
        match room.retries.next(&room.station.room.site, count, error) {
            Some(Recovery::Alternate) => {
                room.route = (room.route + 1) % count;
                self.playback.source =
                    Source::Live(room.station.sources[room.route].stream.clone());
                self.restart();
            }
            Some(Recovery::Refresh) => {
                let current = room.quality;
                self.fetch_tracks(current, true, cx);
            }
            None => return false,
        }
        self.route_retries += 1;
        true
    }

    fn fetch_tracks(&mut self, next: usize, refresh: bool, cx: &mut Context<Self>) {
        let Some(room) = self.room.as_mut() else {
            return;
        };
        let Some(quality) = room.station.qualities.get(next).cloned() else {
            return;
        };
        room.cancel_request();
        let site = room.station.site.clone();
        let info = room.station.room.clone();
        let stop = Arc::new(AtomicBool::new(false));
        room.request = Some(stop.clone());
        room.warning = None;
        cx.spawn(async move |this, cx| {
            let cancel = stop.clone();
            let result = cx
                .background_executor()
                .spawn(async move { site.streams(&info, &quality, &cancel) })
                .await;
            let _ = this.update(cx, |player, cx| {
                let Some(room) = &mut player.room else { return };
                if !room.request.as_ref().is_some_and(|r| Arc::ptr_eq(r, &stop)) {
                    return;
                }
                room.request = None;
                match result {
                    Ok(tracks) if !tracks.is_empty() => {
                        if room.showing(Pane::Route) {
                            room.menu = None;
                        }
                        room.quality = next;
                        room.route = 0;
                        if !refresh {
                            room.retries = Retries::default();
                        }
                        player.playback.source = Source::Live(tracks[0].stream.clone());
                        room.station.sources = tracks;
                        player.restart();
                    }
                    _ if refresh => {
                        player.error = Some("刷新播放地址失败，请尝试其他线路或重新播放".into())
                    }
                    _ => room.notice("获取清晰度失败，已保留当前线路"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn room_action(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(room) = self.room.as_mut() else {
            return;
        };
        let popup = match name {
            "room-more" => Some(Pane::More),
            "quality-list" => Some(Pane::Quality),
            "route-list" => Some(Pane::Route),
            "comment-settings" => Some(Pane::Settings),
            "favorites" => Some(Pane::Favorites),
            "chat" if room.compact => Some(Pane::Chat),
            _ => None,
        };
        if let Some(pane) = popup {
            room.toggle_menu(pane);
            return;
        }
        room.menu = None;
        match name {
            "route" => {
                let next = (room.route + 1) % room.station.sources.len();
                self.switch_route(next);
            }
            "chat" => room.visible = !room.visible,
            "chat-close" if !room.compact => room.visible = false,
            "overlay" => room.overlay = !room.overlay,
            "page-link" => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                    room.station.page_url.clone(),
                ));
                room.notice("已复制直播间链接");
            }
            "browser" => cx.open_url(&room.station.page_url),
            "refresh-room" => {
                let current = room.quality;
                room.retries = Retries::default();
                self.fetch_tracks(current, false, cx);
            }
            "quality" if room.request.is_none() && room.station.qualities.len() > 1 => {
                let next = (room.quality + 1) % room.station.qualities.len();
                self.fetch_tracks(next, false, cx);
            }
            "favorite" if !room.saving => {
                room.saving = true;
                let db = room.station.store.clone();
                let saved = room.station.saved();
                let enable = !room.station.favorite;
                cx.spawn(async move |this, cx| {
                    let ok = cx
                        .background_executor()
                        .spawn(async move {
                            db.lock()
                                .is_ok_and(|db| db.set_favorite(&saved, enable).is_ok())
                        })
                        .await;
                    let _ = this.update(cx, |p, cx| {
                        if let Some(room) = &mut p.room {
                            room.saving = false;
                            if ok {
                                room.station.favorite = enable;
                                room.notice(if enable {
                                    "已关注"
                                } else {
                                    "已取消关注"
                                });
                            } else {
                                room.notice("关注操作失败");
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            _ => {}
        }
    }

    fn switch_route(&mut self, index: usize) {
        let Some(room) = self.room.as_mut() else {
            return;
        };
        let Some(source) = room.station.sources.get(index) else {
            return;
        };
        room.retries = Retries::default();
        room.route = index;
        self.playback.source = Source::Live(source.stream.clone());
        self.restart();
    }
}

pub fn opening_surface(_: &Window, p: Palette, anchor: &str, status: gpui::AnyElement) -> Div {
    div()
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .font_family(simple_live_fluent::UI_FONT)
        .gap(px(16.))
        .bg(p.background)
        .text_color(p.text)
        .when(!anchor.is_empty(), |d| d.child(anchor.to_owned()))
        .child(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_redirects_exhaust_routes_before_one_refresh() {
        let mut retries = Retries::default();
        let mut error = player_ffmpeg::MediaError {
            stage: "network",
            kind: "invalid_input",
            native_code: Some(302),
            description: "redirect_domain",
        };
        assert_eq!(retries.next("huya", 1, error), None);
        assert_eq!(
            retries.next("bilibili", 2, error),
            Some(Recovery::Alternate)
        );
        assert_eq!(retries.next("bilibili", 2, error), Some(Recovery::Refresh));
        assert_eq!(
            retries.next("bilibili", 2, error),
            Some(Recovery::Alternate)
        );
        assert_eq!(retries.next("bilibili", 2, error), None);
        error.kind = "expired";
        assert_eq!(retries.next("bilibili", 2, error), None);
    }

    #[test]
    fn douyin_flv_then_cross_origin_hls_refreshes_once_after_last_backup() {
        let flv = player_ffmpeg::MediaError {
            stage: "network",
            kind: "invalid_input",
            native_code: Some(302),
            description: "redirect_domain",
        };
        let hls = player_ffmpeg::MediaError {
            description: "redirect_origin",
            ..flv
        };
        let mut retries = Retries::default();
        assert_eq!(retries.next("douyin", 3, flv), Some(Recovery::Alternate));
        assert_eq!(retries.next("douyin", 3, hls), Some(Recovery::Alternate));
        assert_eq!(retries.next("douyin", 3, hls), Some(Recovery::Refresh));
        assert_eq!(retries.next("douyin", 2, flv), Some(Recovery::Alternate));
        assert_eq!(retries.next("douyin", 2, hls), None);

        // 单独的 HLS 拒绝、其他站点或不同的拒绝原因不增加原站请求。
        assert_eq!(Retries::default().next("douyin", 1, hls), None);
        for site in ["bilibili", "huya", "douyu"] {
            let mut retries = Retries::default();
            assert_eq!(retries.next(site, 2, flv), Some(Recovery::Alternate));
            assert_eq!(retries.next(site, 2, hls), None);
        }
        let mut retries = Retries::default();
        assert_eq!(retries.next("douyin", 2, flv), Some(Recovery::Alternate));
        let malformed = player_ffmpeg::MediaError {
            description: "redirect_format",
            ..flv
        };
        assert_eq!(retries.next("douyin", 2, malformed), None);
    }

    #[test]
    fn renewed_urls_share_the_same_reopen_budget() {
        let mut retries = Retries::default();
        let error = player_ffmpeg::MediaError {
            stage: "network",
            kind: "expired",
            native_code: Some(403),
            description: "expired",
        };
        assert_eq!(retries.next("douyin", 16, error), Some(Recovery::Refresh));
        for _ in 0..5 {
            assert_eq!(retries.next("douyin", 16, error), Some(Recovery::Alternate));
        }
        assert_eq!(retries.next("douyin", 16, error), None);
    }
}
