//! 桌面入口。只使用独立数据目录和显式导入的 UWP 快照。
#![forbid(unsafe_code)]
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod actions;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod catalog;
mod cli;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod covers;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod entry;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod exchange;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod import_report;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod library;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod login;
mod model;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod navigation;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod offair;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod remote;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod room_entry;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod search;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod settings;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod transition;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod updates;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod view;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use simple_live_fluent::{
    APP_NAME,
    backdrop::{Backdrop, Material, State as MaterialState},
};

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn main() {
    eprintln!("桌面客户端需要 Windows、macOS 或 Linux");
}

use cli::Args;
#[cfg(windows)]
use gpui::TitlebarOptions;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use gpui::{
    App, Bounds, Context, FocusHandle, Image, ImageFormat, UniformListScrollHandle, Window,
    WindowBounds, WindowOptions, prelude::*, px, size,
};
use model::*;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use player_ui::{
    Palette, PlayerHost,
    cli::{Options, Theme},
};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

#[cfg(all(target_os = "macos", feature = "ui-checks"))]
mod macos_checks;
#[cfg(all(windows, feature = "ui-checks"))]
mod scenes;

#[cfg(target_os = "linux")]
fn linux_data_home(xdg: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    // XDG 路径必须是绝对路径，避免从不同目录启动时产生多份数据库。
    xdg.filter(|p| p.is_absolute()).or_else(|| {
        home.filter(|p| p.is_absolute())
            .map(|p| p.join(".local/share"))
    })
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn default_data_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::home_dir().map(|dir| dir.join("Library/Application Support"));
    #[cfg(target_os = "linux")]
    let base = linux_data_home(
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
        std::env::home_dir(),
    );
    base.map(|dir| dir.join(env!("CARGO_PKG_NAME")))
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn desktop_window_options() -> WindowOptions {
    // X11 的窗口图标需要 RGBA 像素。启动时解码一次，独立播放窗口共享。
    #[cfg(target_os = "linux")]
    static ICON: std::sync::LazyLock<Option<Arc<image::RgbaImage>>> =
        std::sync::LazyLock::new(|| {
            image::load_from_memory(&simple_live_fluent::caption::app_icon().bytes)
                .ok()
                .map(|image| Arc::new(image.into_rgba8()))
        });
    WindowOptions {
        inactive_frame_interval: None,
        #[cfg(target_os = "linux")]
        app_id: Some(env!("CARGO_PKG_NAME").into()),
        #[cfg(target_os = "linux")]
        icon: ICON.clone(),
        #[cfg(target_os = "linux")]
        window_decorations: Some(gpui::WindowDecorations::Server),
        #[cfg(not(windows))]
        titlebar: Some(simple_live_fluent::caption::titlebar(APP_NAME)),
        #[cfg(windows)]
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            appears_transparent: true,
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn main() -> anyhow::Result<()> {
    // 独立 WebView 登录子进程必须在参数解析和 SQLite 打开前接管。
    let mut raw_args = std::env::args_os().skip(1);
    if raw_args
        .next()
        .is_some_and(|arg| arg == simple_live_weblogin::INTERNAL_FLAG)
    {
        let code = match (raw_args.next(), raw_args.next(), raw_args.next()) {
            (Some(site), Some(mode), None) => match (site.to_str(), mode.to_str()) {
                (Some(site), Some(mode)) => simple_live_weblogin::run_subprocess(site, mode),
                _ => 1,
            },
            _ => 1,
        };
        std::process::exit(code);
    }
    let Some(args) = cli::parse(std::env::args_os().skip(1))? else {
        return Ok(());
    };
    let dir = args
        .data
        .clone()
        .or_else(default_data_dir)
        .ok_or_else(|| anyhow::anyhow!("无法确定本地数据目录，请指定 --data-dir"))?;
    let mut store =
        simple_live_store::Store::open(dir.join(concat!(env!("CARGO_PKG_NAME"), ".sqlite3")))?;
    if let Some((path, apply)) = args.settings_snapshot {
        let snapshot = simple_live_store::UwpSettings::read(path)?;
        let plan = store.preview_uwp_settings(snapshot)?;
        let (fields, added, unchanged) = (plan.fields(), plan.added_words(), plan.unchanged());
        if apply {
            store.apply_uwp_settings(plan)?;
        }
        println!(
            "settings_fields={fields} added_words={added} unchanged={unchanged} applied={apply}"
        );
        return Ok(());
    }
    if let Some(path) = args.import {
        let r = store.import_uwp_snapshot(path)?;
        println!(
            "batch={} favorites={} history={} skipped={} issues={} already_imported={}",
            r.batch_id, r.favorites, r.history, r.skipped, r.issues, r.already_imported
        );
        return Ok(());
    }
    #[cfg(windows)]
    anyhow::ensure!(
        !std::env::var("GPUI_DISABLE_DIRECT_COMPOSITION").is_ok_and(|s| s == "true" || s == "1"),
        "GPUI DirectComposition 已禁用"
    );
    let site = args
        .site
        .or_else(|| {
            store
                .setting("site")
                .ok()
                .flatten()
                .as_deref()
                .and_then(platform)
        })
        .unwrap_or(0);
    let writer = settings::Writer::default();
    let prefs = Prefs::load(&store, site)?;
    // 临时资料目录、离线模式与命令行直达均不触发凭据读取。
    let normal_profile = login::startup_allowed(&args);
    let form = settings::Form::new(store.player_defaults()?, writer.clone());
    let account = login::Account::new(
        normal_profile,
        normal_profile.then(|| login::default_accounts_dir(&dir)),
    );
    let host = PlayerHost::default();
    let playback = host.clone();
    let db = Arc::new(Mutex::new(store));
    let failed = Arc::new(AtomicBool::new(false));
    let closed = failed.clone();
    let options = desktop_window_options();
    player_ui::run_application(move |cx: &mut App| {
        #[cfg(all(windows, feature = "ui-checks"))]
        if args.offline
            && args.data.is_some()
            && std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_CATALOG").as_deref()
                == Some("1".as_ref())
            && std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_SCENES").as_deref() == Some("1".as_ref())
        {
            scenes::install(cx);
        }
        let bounds = Bounds::centered(None, size(px(1030.), px(620.)), cx);
        let opening = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(480.), px(320.))),
                ..options
            },
            move |window, cx| {
                cx.new(move |cx| {
                    let mut home = Home::new(
                        room_entry::Start::Main(args),
                        prefs,
                        db,
                        playback,
                        form,
                        window,
                        cx,
                    );
                    home.account = account;
                    home.remote.init_webdav(normal_profile.then(|| dir.clone()));
                    if normal_profile {
                        home.restore_accounts(cx);
                        home.startup_webdav_sync(cx);
                    }
                    home.schedule_update_check(cx);
                    home
                })
            },
        );
        cx.spawn(async move |cx| {
            if opening.await.is_err() {
                closed.store(true, Ordering::Release);
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.activate(true);
    });
    anyhow::ensure!(!failed.load(Ordering::Acquire), "无法创建主窗口");
    host.finish().and(writer.finish())
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn linux_uses_only_absolute_data_paths() {
    let home = Some(PathBuf::from("/home/demo"));
    let xdg = Some(PathBuf::from("/data/中文 目录"));
    assert_eq!(linux_data_home(xdg.clone(), home.clone()), xdg);
    for invalid in [None, Some("".into()), Some("relative/path".into())] {
        assert_eq!(
            linux_data_home(invalid, home.clone()),
            Some("/home/demo/.local/share".into())
        );
    }
    assert!(linux_data_home(None, None).is_none());
    assert!(linux_data_home(None, Some("relative".into())).is_none());
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn linux_desktop_and_room_share_the_same_window_identity() {
    let desktop = desktop_window_options();
    let room = desktop_window_options();
    assert_eq!(desktop.app_id.as_deref(), Some(env!("CARGO_PKG_NAME")));
    assert_eq!(room.app_id, desktop.app_id);
    assert!(Arc::ptr_eq(&desktop.icon.unwrap(), &room.icon.unwrap()));
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
#[derive(Clone)]
struct Prefs {
    site: usize,
    theme: Theme,
    material: Material,
    muted: bool,
    top_nav: bool,
    new_window: bool,
    gamepad: bool,
    mouse_back: bool,
    auto_update_check: bool,
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
impl Prefs {
    fn load(store: &simple_live_store::Store, site: usize) -> anyhow::Result<Self> {
        let theme = match store.setting("theme")?.as_deref() {
            Some("light") => Theme::Light,
            Some("dark") => Theme::Dark,
            Some("contrast") => Theme::Contrast,
            _ => Theme::System,
        };
        let muted = store.setting("muted")?.as_deref() == Some("1");
        Ok(Self {
            site,
            theme,
            material: Material::from_key(store.setting("material")?.as_deref().unwrap_or_default()),
            muted,
            top_nav: store.setting("navigation")?.as_deref() == Some("top"),
            new_window: store.setting("new_window")?.as_deref() == Some("1"),
            gamepad: cfg!(windows) && store.setting("gamepad")?.as_deref() == Some("1"),
            mouse_back: store.setting("mouse_back")?.as_deref() != Some("0"),
            auto_update_check: store.setting("auto_update_check")?.as_deref() != Some("0"),
        })
    }
}

#[derive(Default)]
struct Pending(Option<Arc<AtomicBool>>);
impl Pending {
    fn begin(&mut self) -> Arc<AtomicBool> {
        self.cancel();
        let stop = Arc::new(AtomicBool::new(false));
        self.0 = Some(stop.clone());
        stop
    }
    fn cancel(&mut self) {
        if let Some(token) = self.0.take() {
            token.store(true, Ordering::Release)
        }
    }
    fn busy(&self) -> bool {
        self.0.is_some()
    }
    fn current(&self, token: &Arc<AtomicBool>) -> bool {
        self.0
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, token))
    }
    fn finish(&mut self, token: &Arc<AtomicBool>) -> bool {
        if !self.current(token) {
            return false;
        }
        self.0.take();
        !token.load(Ordering::Acquire)
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel()
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
struct Home {
    catalog: catalog::Catalog,
    navigation: navigation::Navigation,
    prefs: Prefs,
    page: Page,
    number: u32,
    entries: Entries,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
    columns: usize,
    offline: bool,
    db: Database,
    host: PlayerHost,
    window: gpui::AnyWindowHandle,
    player: Option<gpui::AnyView>,
    caption: simple_live_fluent::caption::Caption,
    force_new_window: bool,
    force_muted: bool,
    metrics: Option<PathBuf>,
    focus: FocusHandle,
    input: search::Search,
    expanded: bool,
    palette: Palette,
    icons: Vec<Arc<Image>>,
    hot: Arc<Image>,
    backdrop: Backdrop,
    material_state: Option<(Material, MaterialState)>,
    options: Option<(settings::Field, usize)>,
    covers: Option<covers::Covers>,
    avatars: std::rc::Rc<std::cell::RefCell<covers::AvatarPool>>,
    loading: Pending,
    resolving: Pending,
    opening: Option<room_entry::Opening>,
    room_only: bool,
    deferred_catalog: bool,
    transition: transition::Transition,
    offair: Option<Box<offair::Details>>,
    preview_list: Option<offair::Transcript>,
    preview_sample: bool,
    error: Option<String>,
    notice: Option<String>,
    updates: updates::Updates,
    form: settings::Form,
    importing: bool,
    exchange: exchange::Transfer,
    account: login::Account,
    remote: remote::Remote,
    editing_list: bool,
    favorites: library::Favorites,
    library_trace: Option<(u32, usize, usize, usize, usize)>,
    trace: Option<(&'static str, bool, bool)>,
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
impl Home {
    fn new(
        start: room_entry::Start,
        prefs: Prefs,
        db: Database,
        host: PlayerHost,
        form: settings::Form,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (args, separate) = match start {
            room_entry::Start::Main(args) => (args, None),
            room_entry::Start::Room(launch) => (
                Args {
                    offline: launch.offline,
                    ..Args::default()
                },
                Some(launch),
            ),
        };
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let palette = Palette::new(prefs.theme, window);
        let icons = [
            include_bytes!("../assets/bilibili.png").as_slice(),
            include_bytes!("../assets/douyu.png").as_slice(),
            include_bytes!("../assets/huya.png").as_slice(),
            include_bytes!("../assets/douyin.png").as_slice(),
        ]
        .into_iter()
        .map(|b| Arc::new(Image::from_bytes(ImageFormat::Png, b.to_vec())))
        .collect();
        let mut home = Self {
            catalog: catalog::Catalog::new(args.offline),
            navigation: Default::default(),
            prefs,
            page: Page::Home,
            number: 1,
            entries: Entries::default(),
            selected: None,
            scroll: Default::default(),
            columns: 1,
            offline: args.offline,
            window: window.window_handle(),
            player: None,
            caption: simple_live_fluent::caption::Caption::new(APP_NAME),
            force_new_window: args.new_window,
            force_muted: args.muted,
            metrics: args.metrics,
            db,
            host,
            focus,
            input: search::Search::new(cx.focus_handle()),
            expanded: false,
            palette,
            icons,
            hot: Arc::new(Image::from_bytes(
                ImageFormat::Svg,
                include_bytes!("../assets/hot.svg").to_vec(),
            )),
            backdrop: Backdrop::new(),
            material_state: None,
            options: None,
            covers: (!args.offline && separate.is_none()).then(|| covers::Covers::new(cx)),
            avatars: Default::default(),
            loading: Pending::default(),
            resolving: Pending::default(),
            opening: None,
            room_only: separate.is_some(),
            deferred_catalog: false,
            transition: Default::default(),
            offair: None,
            preview_list: None,
            preview_sample: args.offline
                && args.data.is_some()
                && args.room.as_deref() == Some("321")
                && args.site == platform("douyu")
                && std::env::var("SIMPLE_LIVE_DESKTOP_CHECK_DOUYU_PREVIEW").as_deref() == Ok("1"),
            error: None,
            notice: None,
            updates: Default::default(),
            importing: false,
            exchange: Default::default(),
            account: login::Account::default(),
            remote: Default::default(),
            editing_list: false,
            favorites: Default::default(),
            library_trace: None,
            trace: None,
            form,
        };
        home.sync_motion(cx);
        cx.observe_window_visibility(window, |h, _, w, cx| {
            if !w.is_visible() {
                h.catalog.stop_motion();
            }
            h.sync_pad(w, cx)
        })
        .detach();
        cx.observe_window_activation(window, |h, w, cx| {
            if w.is_window_active() {
                h.sync_motion(cx);
                if h.updates.has_prompt() {
                    cx.notify();
                }
            } else {
                h.catalog.stop_motion();
            }
            h.sync_pad(w, cx);
            if w.is_window_active() && h.player.is_none() && h.opening.is_none() && !h.room_only {
                if h.host.take_error() {
                    h.notice = Some("播放器启动或渲染失败".into());
                    cx.notify();
                }
                if h.page == Page::Settings && !h.form.editing() {
                    h.read_settings(cx);
                }
                if h.page.library()
                    && !h.editing_list
                    && !h.favorites.scanning()
                    && h.offair.is_none()
                {
                    h.refresh(cx);
                }
            }
        })
        .detach();
        if !home.room_only {
            let owner = cx.weak_entity();
            cx.on_window_closed(move |cx, _| {
                let _ = owner.update(cx, |h, cx| h.after_room_close(cx));
            })
            .detach();
        }
        cx.on_release(|h, cx| {
            h.close_cookie_dialog();
            h.account.clear(cx);
        })
        .detach();
        if let Some(launch) = separate {
            home.start_separate(launch, cx);
        } else {
            #[cfg(all(target_os = "macos", feature = "ui-checks"))]
            if home.offline
                && home.catalog.fixture
                && args.room.is_none()
                && std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_SCENES").as_deref()
                    == Some("1".as_ref())
                && let Some(dir) = args.data.as_ref()
            {
                macos_checks::start(dir.clone(), window, cx);
            }
            if let Some(room) = args.room {
                home.submit_room(&room, true, cx);
            }
            // 直达房间时不要抢先请求首页。首次返回时再取目录。
            home.deferred_catalog = home.opening.is_some();
            if !home.deferred_catalog {
                home.load(cx);
            }
        }
        home
    }

    fn sync_motion(&self, cx: &mut Context<Self>) {
        let test = self
            .catalog
            .fixture
            .then(|| std::env::var("SIMPLE_LIVE_DESKTOP_CHECK_MOTION").ok())
            .flatten();
        let reduced = match test.as_deref() {
            Some("normal") => false,
            Some("reduced") => true,
            _ => simple_live_fluent::reduced_motion(),
        };
        cx.set_reduce_motion(reduced);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.load_at(None, cx);
    }

    fn load_at(&mut self, position: Option<catalog::Bookmark>, cx: &mut Context<Self>) {
        self.favorites.reset();
        self.catalog.reset();
        self.catalog.resume = position;
        self.entries = Entries::default();
        self.selected = None;
        self.scroll = Default::default();
        self.request_entries(Load::Replace, cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.favorites.scanning() {
            self.favorite_command(library::Command::All, cx);
            return;
        }
        if self.page.library() {
            // 本地列表刷新期间保留已显示的头像和滚动位置，不闪空白页。
            self.request_entries(Load::Replace, cx);
        } else {
            self.number = 1;
            self.load(cx);
        }
    }

    fn request_entries(&mut self, load: Load, cx: &mut Context<Self>) {
        self.loading.cancel();
        self.catalog.fetching = None;
        self.library_trace = None;
        self.error = None;
        cx.notify();
        if matches!(self.page, Page::Settings | Page::Sync) {
            return;
        }
        let fixture = self.catalog.fixture && !self.page.local();
        if self.offline && !self.page.local() && !fixture {
            self.error = Some("离线模式下无法获取直播列表".into());
            return;
        }
        let page = self.page.clone();
        let site = self.prefs.site;
        let retry_delay = self
            .catalog
            .take_retry_delay(load, std::time::Instant::now());
        #[cfg(all(windows, feature = "ui-checks"))]
        let retry_delay = if fixture
            && site == 1
            && page == Page::Home
            && std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_EMPTY").is_some_and(|v| v == "1")
        {
            std::time::Duration::from_secs(2)
        } else {
            retry_delay
        };
        let (number, batches) = self.entries.request(self.number, load);
        let matches = self.favorites.matches(number, batches);
        self.catalog.fetching = Some(load);
        let db = self.db.clone();
        let hub = self.account.hub.clone();
        let stop = self.loading.begin();
        let token = stop.clone();
        cx.spawn(async move |this, cx| {
            if !retry_delay.is_zero() {
                cx.background_executor().timer(retry_delay).await;
                if stop.load(Ordering::Acquire) {
                    return;
                }
            }
            let response = cx
                .background_executor()
                .spawn(async move {
                    if let Some(matches) = matches {
                        matches.read(db, &stop)
                    } else if fixture {
                        catalog::Catalog::fixture_entries(site, page, number, &stop)
                    } else {
                        list(db, &hub, site, page, number, batches, &stop)
                    }
                })
                .await;
            let _ = this.update(cx, |h, cx| {
                if !h.loading.finish(&token) {
                    return;
                }
                h.catalog.fetching = None;
                match response {
                    Ok(entries) if h.page.library() => h.replace_library(entries, load, cx),
                    Ok(entries) if load != Load::Replace => h.merge_rooms(entries, load),
                    Ok(entries) => {
                        if !h.restore_position(&entries) {
                            h.refresh(cx);
                            return;
                        }
                        if h.page == Page::Home && !fixture {
                            println!("catalog_ready count={}", entries.rooms.len());
                        }
                        h.catalog.received();
                        h.entries = entries;
                    }
                    Err(_) if h.favorites.scanning() => h.invalidate_scan(cx),
                    Err(msg) if load != Load::Replace => {
                        h.catalog.backoff(load, std::time::Instant::now());
                        h.error = Some(msg);
                    }
                    Err(msg) => {
                        h.favorites.reset();
                        h.entries = Entries::default();
                        h.selected = None;
                        h.error = Some(msg);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn return_from_player(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.player.take();
        if self.room_only {
            window.remove_window();
            return;
        }
        self.after_room_close(cx);
        window.set_window_title(APP_NAME);
        // GPUI 0.3 的 Transparent 写入旧版 AccentPolicy，而 Mica 只更新
        // DWMWA_SYSTEMBACKDROP_TYPE。先撤销视频窗口的透明策略，再恢复材质，
        // 否则即使 DWM 回报 Mica，标题栏和导航底色仍可能为黑色。
        window.set_background_appearance(gpui::WindowBackgroundAppearance::Opaque);
        self.backdrop = Backdrop::new();
        self.material_state = None;
        self.focus.focus(window, cx);
        if self.host.take_error() {
            self.notice = Some("播放器启动或渲染失败".into());
        }
        self.resume_catalog(cx);
        if self.page.library() && !self.editing_list && !self.favorites.scanning() {
            self.refresh(cx);
        }
        cx.notify();
    }
}
