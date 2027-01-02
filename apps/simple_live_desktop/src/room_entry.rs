//! 直播间先进入窗口，首帧提交后才解析分享链接、房间和线路。
//! 目录状态留在原处。独立窗口拥有自己的请求令牌和焦点，可以先于主窗或晚于主窗关闭。
use super::*;
use actions::Action;
use gpui::{Div, KeyDownEvent, Role, div, rgb};
use simple_live_fluent::caption::Caption;
use simple_live_sites::{LiveSite, share::Share};
use std::time::Duration;

pub(super) enum Start {
    Main(Args),
    Room(Box<Separate>),
}

pub(super) struct Separate {
    target: Target,
    hub: Arc<simple_live_sites::AccountHub>,
    avatars: std::rc::Rc<std::cell::RefCell<covers::AvatarPool>>,
    metrics: Option<PathBuf>,
    muted: bool,
    pub(super) offline: bool,
}

#[derive(Clone)]
enum Source {
    Room(String),
    Share(Share),
    Local(PathBuf),
    Preview,
}

struct Target {
    index: usize,
    source: Source,
    title: String,
    anchor: String,
}

pub(super) struct Opening {
    target: Target,
    pub(super) caption: Caption,
    // 首次绘制取走令牌，后续重绘（动画、缩放、进度环）绝不重复调度。
    after_paint: Option<Arc<AtomicBool>>,
    error: Option<String>,
}

enum Ready {
    Station(Resolution),
    Local(PathBuf),
}

impl Source {
    fn load(
        self,
        db: Database,
        index: usize,
        stop: &AtomicBool,
        service: Option<Arc<dyn LiveSite>>,
    ) -> anyhow::Result<Ready> {
        anyhow::ensure!(!stop.load(Ordering::Acquire), "已取消");
        let id = match self {
            Self::Local(path) => return Ok(Ready::Local(path)),
            Self::Preview => return offair::preview_fixture(&db, index, stop).map(Ready::Station),
            Self::Room(id) => id,
            Self::Share(link) => link
                .resolve(stop)
                .ok()
                .filter(|id| valid_room(id))
                .ok_or_else(|| anyhow::anyhow!("未能解析分享链接，请使用直播间原始链接或房间号"))?,
        };
        anyhow::ensure!(!stop.load(Ordering::Acquire), "已取消");
        resolve(db, index, &id, stop, service).map(Ready::Station)
    }
}

impl Home {
    pub(super) fn play(&mut self, index: usize, id: String, cx: &mut Context<Self>) {
        let sample = self.preview_sample
            && self.catalog.fixture
            && platform("douyu") == Some(index)
            && id == "321";
        let source = if sample {
            Source::Preview
        } else {
            Source::Room(id)
        };
        self.enter_room(index, source, cx);
    }

    pub(super) fn open_share(&mut self, index: usize, share: Share, cx: &mut Context<Self>) {
        self.enter_room(index, Source::Share(share), cx);
    }

    pub(super) fn open_fixture(&mut self, index: usize, path: PathBuf, cx: &mut Context<Self>) {
        if self.offline && self.catalog.fixture {
            self.enter_room(index, Source::Local(path), cx);
        }
    }

    // 只沿用当前选中卡片的公开标题与主播名，不在输入链接时显示上一个房间的信息。
    fn card_text(&self, index: usize, source: &Source) -> Option<(String, String)> {
        let i = self.selected?;
        let (site, id) = self.entries.room_key(i)?;
        if platform(site) != Some(index)
            || !matches!(source, Source::Room(value) if value == id)
                && !matches!(source, Source::Local(_))
        {
            return None;
        }
        if let Some(page) = &self.entries.library {
            let (room, _) = page.rows.get(i)?;
            Some((room.title.clone(), room.anchor.clone()))
        } else {
            let room = self.entries.rooms.get(i)?;
            Some((room.title.clone(), room.anchor.clone()))
        }
    }

    fn enter_room(&mut self, index: usize, source: Source, cx: &mut Context<Self>) {
        if self.importing || self.player.is_some() || self.opening.is_some() {
            return;
        }
        self.notice = None;
        if self.offline && !matches!(source, Source::Local(_) | Source::Preview) {
            self.notice = Some("离线模式下无法播放".into());
            cx.notify();
            return;
        }
        let (title, anchor) = self.card_text(index, &source).unwrap_or_default();
        let target = Target {
            index,
            source,
            title,
            anchor,
        };
        if !self.room_only && (self.force_new_window || self.prefs.new_window) {
            self.open_separate(target, cx);
        } else {
            self.show_opening(target, cx);
        }
    }

    fn open_separate(&mut self, target: Target, cx: &mut Context<Self>) {
        let prefs = self.prefs.clone();
        let db = self.db.clone();
        let host = self.host.clone();
        let form = self.form.for_room();
        let launch = Box::new(Separate {
            target,
            hub: self.account.hub.clone(),
            avatars: self.avatars.clone(),
            metrics: self.metrics.take(),
            muted: self.force_muted,
            offline: self.offline,
        });
        let bounds = Bounds::centered(None, size(px(1280.), px(720.)), cx);
        let opening = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(360.), px(230.))),
                ..desktop_window_options()
            },
            move |w, cx| {
                cx.new(move |cx| Self::new(Start::Room(launch), prefs, db, host, form, w, cx))
            },
        );
        cx.spawn(async move |this, cx| {
            if opening.await.is_err() {
                let _ = this.update(cx, |h, cx| {
                    h.notice = Some("无法打开直播窗口".into());
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn start_separate(&mut self, launch: Box<Separate>, cx: &mut Context<Self>) {
        let Separate {
            target,
            hub,
            avatars,
            metrics,
            muted,
            ..
        } = *launch;
        self.account = login::Account::for_room(hub);
        self.avatars = avatars;
        self.metrics = metrics;
        self.force_muted = muted;
        self.show_opening(target, cx);
    }

    fn show_opening(&mut self, target: Target, cx: &mut Context<Self>) {
        self.catalog.stop_motion();
        self.preview_list = None;
        self.offair = None;
        self.options = None;
        self.notice = None;
        let title = if target.title.is_empty() {
            SITES[target.index].1.to_owned()
        } else {
            target.title.clone()
        };
        self.opening = Some(Opening {
            caption: Caption::with_logo(title, self.icons[target.index].clone()),
            target,
            after_paint: Some(self.resolving.begin()),
            error: None,
        });
        self.transition.begin(transition::Direction::Enter);
        cx.notify();
    }

    pub(super) fn retry_opening(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self.opening.as_mut()
            && page.error.take().is_some()
        {
            page.after_paint = Some(self.resolving.begin());
            cx.notify();
        }
    }

    pub(super) fn cancel_opening(&mut self, cx: &mut Context<Self>) {
        if self.opening.take().is_some() {
            self.resolving.cancel();
            if self.catalog.fixture {
                println!("room_entry=cancelled");
            }
            self.resume_catalog(cx);
        }
    }

    pub(super) fn resume_catalog(&mut self, cx: &mut Context<Self>) {
        self.transition.begin(transition::Direction::Back);
        if std::mem::take(&mut self.deferred_catalog) {
            self.load(cx);
        }
        cx.notify();
    }

    fn request_room(&mut self, token: Arc<AtomicBool>, cx: &mut Context<Self>) {
        // 返回或改开另一房间可能早于帧回调。
        if !self.resolving.current(&token) {
            return;
        }
        let Some(page) = &self.opening else { return };
        let index = page.target.index;
        let source = page.target.source.clone();
        let mut delay = 0;
        if self.catalog.fixture {
            println!("room_entry=request");
            if matches!(source, Source::Local(_)) {
                delay = std::env::var("SIMPLE_LIVE_DESKTOP_CHECK_ROOM_DELAY_MS")
                    .ok()
                    .and_then(|ms| ms.parse::<u64>().ok())
                    .unwrap_or(0)
                    .min(3000);
            }
        }
        let db = self.db.clone();
        let handle = self.window;
        let service = simple_live_sites::SiteId::parse(SITES[index].0)
            .map(|site| self.account.hub.live_site(site));
        cx.spawn(async move |this, cx| {
            if delay > 0 {
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
            }
            if token.load(Ordering::Acquire) {
                return;
            }
            let stop = token.clone();
            let result = cx
                .background_executor()
                .spawn(async move { source.load(db, index, &stop, service) })
                .await;
            let _ = handle.update(cx, |_, w, cx| {
                let _ = this.update(cx, |h, cx| {
                    if h.resolving.finish(&token) && h.opening.is_some() {
                        h.complete_room(index, result, w, cx);
                    }
                });
            });
        })
        .detach();
    }

    fn complete_room(
        &mut self,
        index: usize,
        result: anyhow::Result<Ready>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = match result {
            Ok(Ready::Station(Resolution::OffAir(details))) => {
                if self.prefs.auto_switch_offline && !self.offline {
                    let db = self.db.clone();
                    let hub = self.account.hub.clone();
                    let current_site = SITES[index].0.to_owned();
                    let current_id = self
                        .opening
                        .as_ref()
                        .and_then(|p| match &p.target.source {
                            Source::Room(id) => Some(id.clone()),
                            _ => None,
                        })
                        .unwrap_or_default();
                    let generation = self.switch_generation.wrapping_add(1);
                    self.switch_generation = generation;
                    let window_handle = self.window;
                    cx.spawn(async move |this, cx| {
                        let next = cx
                            .background_executor()
                            .spawn(async move {
                                let rows = db.lock().ok()?.favorites(0, 200).ok()?;
                                let stop = AtomicBool::new(false);
                                for row in rows {
                                    if row.site == current_site && row.id == current_id {
                                        continue;
                                    }
                                    if let Some(site_idx) = platform(&row.site)
                                        && let Some(site) = browsing_adapter(site_idx, &hub)
                                        && site.live_status(&row.id, &stop).unwrap_or(false)
                                    {
                                        return Some((site_idx, row.id, row.anchor));
                                    }
                                }
                                None
                            })
                            .await;
                        let _ = window_handle.update(cx, |_, _, cx| {
                            let _ = this.update(cx, |h, cx| {
                                if h.switch_generation == generation
                                    && h.offair.is_some()
                                    && let Some((site_idx, id, anchor)) = next
                                {
                                    h.offair = None;
                                    h.notice =
                                        Some(format!("当前主播已下播，已自动切换：{anchor}"));
                                    h.show_opening(
                                        Target {
                                            index: site_idx,
                                            source: Source::Room(id),
                                            title: String::new(),
                                            anchor,
                                        },
                                        cx,
                                    );
                                }
                            });
                        });
                    })
                    .detach();
                }
                self.opening = None;
                self.favorites.cancel();
                if self.covers.is_none() && !self.offline {
                    self.covers = Some(covers::Covers::new(cx));
                }
                self.offair = Some(details);
                self.transition.begin(transition::Direction::Enter);
                cx.notify();
                return;
            }
            Ok(Ready::Station(Resolution::Live(station))) => {
                offair::marker("offair_live");
                self.mount_station(index, *station, w, cx)
            }
            Ok(Ready::Local(path)) => self.mount_fixture(path, w, cx),
            Err(error) => {
                offair::marker("offair_lookup_failed");
                Err(error)
            }
        };
        match result {
            Ok(player) => {
                self.opening = None;
                if !self.favorites.scanning() {
                    self.favorites.cancel();
                }
                self.player = Some(player);
                #[cfg(all(target_os = "macos", feature = "ui-checks"))]
                if !self.offline && self.force_muted && self.metrics.is_some() {
                    crate::macos_checks::check_live(w, cx);
                }
                self.form.record("打开播放窗口");
                self.metrics = None;
            }
            Err(e) => {
                self.form.record("打开播放窗口失败");
                if let Some(opening) = self.opening.as_mut() {
                    opening.error = Some(e.to_string());
                }
            }
        }
        cx.notify();
    }

    fn switch_room_from_player(
        &mut self,
        site: String,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = platform(&site) else {
            return;
        };
        if self.player.is_none() || self.opening.is_some() {
            return;
        }
        self.switch_generation = self.switch_generation.wrapping_add(1);
        self.player.take();
        self.after_room_close(cx);
        self.backdrop.apply(
            window,
            Material::Solid,
            self.palette.dark,
            self.palette.high_contrast,
        );
        let target = Target {
            index,
            source: Source::Room(id),
            title: String::new(),
            anchor: String::new(),
        };
        let handle = self.window;
        cx.spawn(async move |this, cx| {
            // 等待上一个播放视图释放视频表面与硬件帧后再挂载新房间。
            for _ in 0..20 {
                let ready = this.update(cx, |h, _| h.host.ready()).unwrap_or(false);
                if ready {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            }
            let _ = handle.update(cx, |_, _, cx| {
                let _ = this.update(cx, |h, cx| {
                    if h.player.is_none() && h.opening.is_none() {
                        h.show_opening(target, cx);
                    }
                });
            });
        })
        .detach();
    }

    fn mount_station(
        &mut self,
        index: usize,
        station: player_ui::PreparedStation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<gpui::AnyView> {
        let options = Options {
            theme: self.prefs.theme,
            gamepad: self.prefs.gamepad,
            mouse_back: self.prefs.mouse_back,
            muted: self.prefs.muted || self.force_muted,
            metrics: self.metrics.clone(),
            ..Default::default()
        };
        let avatars = self.avatars.borrow_mut().session();
        let avatar = cx
            .background_executor()
            .spawn(avatars.clone().fetch(station.avatar_url().to_owned()));
        let station = station.with_site_badge(SITES[index].1, self.icons[index].clone());
        #[cfg(windows)]
        let station = station.with_notice_avatars(move |url| avatars.clone().fetch(url));
        let fav_db = self.db.clone();
        let live_snapshot = self.favorites.live_status_snapshot();
        let provider: player_ui::FavoritesProvider = Arc::new(move || {
            let Ok(store) = fav_db.try_lock() else {
                return Vec::new();
            };
            let Ok(rows) = store.favorites(0, 200) else {
                return Vec::new();
            };
            rows.into_iter()
                .map(|r| {
                    let site_label = platform(&r.site)
                        .map_or(r.site.as_str(), |idx| SITES[idx].1)
                        .to_owned();
                    let live = live_snapshot.get(&(r.site.clone(), r.id.clone())).copied();
                    player_ui::SwitchRoomItem {
                        site: r.site,
                        site_label,
                        id: r.id,
                        anchor: r.anchor,
                        title: r.title,
                        live,
                    }
                })
                .collect()
        });
        let (switch_tx, mut switch_rx) = tokio::sync::mpsc::unbounded_channel::<(String, String)>();
        let on_switch: player_ui::SwitchRoomCallback = Arc::new(move |site, id| {
            let _ = switch_tx.send((site, id));
        });
        let station = station.with_room_switcher(provider, on_switch);
        let switch_window = self.window;
        cx.spawn(async move |this, cx| {
            if let Some((site, id)) = switch_rx.recv().await {
                let _ = switch_window.update(cx, |_, w, cx| {
                    let _ = this.update(cx, |h, cx| {
                        h.switch_room_from_player(site, id, w, cx);
                    });
                });
            }
        })
        .detach();
        let generation = self.switch_generation.wrapping_add(1);
        self.switch_generation = generation;
        let interval_min = self.prefs.auto_switch_minutes;
        if interval_min > 0 && !self.offline {
            let db = self.db.clone();
            let hub = self.account.hub.clone();
            let current_site = SITES[index].0.to_owned();
            let current_id = self
                .opening
                .as_ref()
                .and_then(|p| match &p.target.source {
                    Source::Room(id) => Some(id.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            let timer_window = self.window;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs(u64::from(interval_min) * 60))
                    .await;
                let still_playing = this
                    .update(cx, |h, _| {
                        h.switch_generation == generation && h.player.is_some()
                    })
                    .unwrap_or(false);
                if !still_playing {
                    return;
                }
                let next = cx
                    .background_executor()
                    .spawn(async move {
                        let rows = db.lock().ok()?.favorites(0, 200).ok()?;
                        let stop = AtomicBool::new(false);
                        for row in rows {
                            if row.site == current_site && row.id == current_id {
                                continue;
                            }
                            if let Some(site_idx) = platform(&row.site)
                                && let Some(site) = browsing_adapter(site_idx, &hub)
                                && site.live_status(&row.id, &stop).unwrap_or(false)
                            {
                                return Some((row.site, row.id));
                            }
                        }
                        None
                    })
                    .await;
                if let Some((site, id)) = next {
                    let _ = timer_window.update(cx, |_, w, cx| {
                        let _ = this.update(cx, |h, cx| {
                            if h.switch_generation == generation {
                                h.switch_room_from_player(site, id, w, cx);
                            }
                        });
                    });
                }
            })
            .detach();
        }
        self.backdrop.apply(
            window,
            Material::Solid,
            self.palette.dark,
            self.palette.high_contrast,
        );
        if self.room_only {
            return self.host.mount_window(station, avatar, options, window, cx);
        }
        let home = cx.weak_entity();
        self.host
            .embed(station, avatar, options, window, cx, move |w, cx| {
                let _ = home.update(cx, |h, cx| h.return_from_player(w, cx));
            })
    }

    pub(super) fn opening_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if !event.is_held {
            if key == "escape"
                || (key == "left" && mods.alt)
                || (cfg!(target_os = "macos") && mods.platform && key == "[")
            {
                self.handle(Action::Back, w, cx);
            } else if matches!(key, "enter" | "space" | "f5") || (key == "r" && mods.secondary(cx))
            {
                self.retry_opening(cx);
            }
        }
        cx.stop_propagation();
    }

    pub(super) fn opening_view(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let page = self.opening.as_mut().expect("opening page");
        if let Some(token) = page.after_paint.take() {
            self.focus.focus(w, cx);
            let title = if page.target.title.is_empty() {
                SITES[page.target.index].1
            } else {
                &page.target.title
            };
            w.set_window_title(&simple_live_fluent::caption::window_title(title));
            if self.catalog.fixture {
                println!("room_entry=mounted");
            }
            let home = cx.weak_entity();
            w.on_next_frame(move |_, cx| {
                let _ = home.update(cx, |h, cx| h.request_room(token, cx));
            });
        }
        let p = self.palette;
        let page = self.opening.as_ref().unwrap();
        let status = if let Some(error) = &page.error {
            let mut buttons = div().flex().gap(px(8.)).child(
                self.button("room-retry", "重试", Action::RetryRoom, cx)
                    .bg(p.selected)
                    .text_color(p.accent)
                    .aria_keyshortcuts("F5")
                    .child("重试"),
            );
            if let Source::Room(id) = &page.target.source {
                buttons = buttons.child(
                    self.button(
                        "room-web",
                        "打开原直播间",
                        Action::Web(web(page.target.index, id)),
                        cx,
                    )
                    .child("打开原站"),
                );
            }
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(12.))
                .p(px(16.))
                .max_w_full()
                .rounded(px(8.))
                .bg(p.surface)
                .text_color(p.text)
                .child(error.clone())
                .child(buttons)
                .into_any_element()
        } else {
            div()
                .id("room-loading")
                .role(Role::ProgressIndicator)
                .aria_label("正在加载直播间")
                .child(simple_live_fluent::progress_ring(
                    "room-progress",
                    if p.high_contrast {
                        rgb(0xffffff)
                    } else {
                        p.accent
                    },
                    48.,
                ))
                .into_any_element()
        };
        player_ui::opening_surface(w, p, &page.target.anchor, status)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::opening_key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obsolete_frame_callbacks_and_results_cannot_start_or_replace_another_room() {
        let mut pending = Pending::default();
        let first = pending.begin();
        pending.cancel();
        assert!(!pending.current(&first));
        assert!(first.load(Ordering::Acquire));
        let second = pending.begin();
        assert!(!pending.finish(&first));
        assert!(pending.current(&second));
        assert!(pending.finish(&second));
        assert!(!pending.finish(&second));
    }
}
