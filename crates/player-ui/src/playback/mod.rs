//! macOS 和 Linux 的 GPUI 播放窗口。每个会话独立调度，音视频输出由平台实现。
#[cfg_attr(target_os = "macos", path = "../macos/audio.rs")]
#[cfg_attr(target_os = "linux", path = "../linux/audio.rs")]
mod audio;
#[cfg(feature = "client")]
mod chat;
#[cfg(feature = "client")]
mod client;
mod info;
#[cfg_attr(target_os = "macos", path = "../macos/mini.rs")]
#[cfg_attr(target_os = "linux", path = "../linux/mini.rs")]
mod mini;
#[cfg(target_os = "macos")]
mod power;
mod session;
#[cfg_attr(target_os = "macos", path = "../macos/video.rs")]
#[cfg_attr(target_os = "linux", path = "../linux/video.rs")]
mod video;

use crate::{
    Palette,
    cli::{Options, Theme},
};
use anyhow::{Result, anyhow, ensure};
use gpui::{
    App, Bounds, Context, Div, FocusHandle, KeyDownEvent, MouseButton, NavigationDirection, Window,
    WindowBounds, WindowOptions, div, linear_color_stop, linear_gradient, prelude::*, px, rgb,
    rgba, size,
};
use player_core::DecoderMode;
use session::{Session, Source};
use std::{
    cell::RefCell,
    io::Write,
    path::Path,
    rc::Rc,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};
use video::Picture;

#[cfg(feature = "client")]
pub use client::{PreparedStation, opening_surface};
pub use session::PlayerHost;

use simple_live_fluent::{APP_NAME, Icon, caption};
gpui::actions!(
    simple_live_desktop,
    [
        Quit,
        CloseWindow,
        HideApp,
        HideOthers,
        ShowAll,
        Minimize,
        Zoom,
        FullScreen,
        ToggleWindowFill,
        ToggleMini,
        ToggleInfo,
        ShowPreferences,
        FindRoom,
        GoBack
    ]
);

#[cfg(target_os = "macos")]
fn active(cx: &mut App, action: fn(&mut Window)) {
    if let Some(window) = cx.active_window() {
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, w, _| action(w));
        });
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn install_menu(cx: &mut App) {
    use gpui::{KeyBinding, Menu, MenuItem};
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &CloseWindow, cx| active(cx, |w| w.remove_window()));
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Minimize, cx| active(cx, |w| w.minimize_window()));
    cx.on_action(|_: &Zoom, cx| active(cx, |w| w.zoom_window()));
    cx.on_action(|_: &FullScreen, cx| active(cx, |w| w.toggle_fullscreen()));
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("ctrl-cmd-f", FullScreen, None),
        KeyBinding::new("cmd-[", GoBack, None),
        #[cfg(feature = "client")]
        KeyBinding::new("cmd-,", ShowPreferences, None),
        #[cfg(feature = "client")]
        KeyBinding::new("cmd-f", FindRoom, None),
    ]);
    cx.set_menus([
        Menu::new(APP_NAME).items([
            #[cfg(feature = "client")]
            MenuItem::action("设置…", ShowPreferences),
            #[cfg(feature = "client")]
            MenuItem::separator(),
            MenuItem::action(format!("隐藏 {APP_NAME}"), HideApp),
            MenuItem::action("隐藏其他", HideOthers),
            MenuItem::action("全部显示", ShowAll),
            MenuItem::separator(),
            MenuItem::action(format!("退出 {APP_NAME}"), Quit),
        ]),
        Menu::new("显示").items([
            #[cfg(feature = "client")]
            MenuItem::action("搜索直播间", FindRoom),
            MenuItem::action("返回", GoBack),
            MenuItem::separator(),
            MenuItem::action("播放与解码信息", ToggleInfo),
            MenuItem::action("切换小窗播放", ToggleMini),
            MenuItem::action("切换窗口全屏", ToggleWindowFill),
            MenuItem::action("切换全屏", FullScreen),
        ]),
        Menu::new("窗口").items([
            MenuItem::action("最小化", Minimize),
            MenuItem::action("缩放", Zoom),
            MenuItem::separator(),
            MenuItem::action("关闭窗口", CloseWindow),
        ]),
    ]);
}

impl Palette {
    pub fn new(theme: Theme, window: &Window) -> Self {
        Self::from_system(theme, window, None, || true)
    }
}

fn mode_name(mode: DecoderMode) -> &'static str {
    match mode {
        DecoderMode::Auto => "auto",
        DecoderMode::Hardware => "hardware",
        DecoderMode::Software => "software",
    }
}

fn hardware_label(backend: &str) -> &'static str {
    match backend {
        "nvdec" => "NVDEC 硬解",
        "vaapi" => "VA-API 硬解",
        "videotoolbox" => "VideoToolbox 硬解",
        _ => "硬件解码",
    }
}

fn decoder_name(hardware: u64, frames: u64, backend: Option<&'static str>) -> &'static str {
    match hardware {
        0 if frames == 0 => "none",
        0 => "software",
        n if n == frames => backend.unwrap_or("hardware"),
        _ => "mixed",
    }
}

pub fn headless(
    path: &Path,
    mode: DecoderMode,
    mut output: impl FnMut(player_ffmpeg::Frame) -> bool,
) -> Result<serde_json::Value> {
    let mut hardware = 0;
    let mut backend = None;
    let mut frames = 0;
    let stats = player_ffmpeg::decode_with_mode(path, mode, &Default::default(), |frame| {
        frames += 1;
        if let Some(name) = frame.hardware_name() {
            backend = Some(name);
            hardware += 1;
        }
        output(frame)
    })?;
    let mut stats = serde_json::to_value(stats)?;
    stats["decoder_requested"] = mode_name(mode).into();
    stats["decoder"] = decoder_name(hardware, frames, backend).into();
    stats["hardware_frames"] = hardware.into();
    stats["fallback_reason"] = (mode == DecoderMode::Auto && hardware < frames)
        .then_some("software")
        .into();
    Ok(stats)
}

type Back = Box<dyn FnOnce(&mut Window, &mut App)>;
type Failure = Rc<RefCell<Option<anyhow::Error>>>;

pub fn run(options: Options) -> Result<()> {
    struct Demo(Option<gpui::Entity<Player>>);

    impl Render for Demo {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().children(self.0.clone())
        }
    }

    let host = PlayerHost::default();
    let session_host = host.clone();
    let failure = Failure::default();
    let error = failure.clone();
    let activate = !options.no_activate;
    crate::run_application(move |cx| {
        let bounds = Bounds::centered(None, size(px(1100.), px(660.)), cx);
        let window_error = error.clone();
        let opening = cx.open_window(
            WindowOptions {
                titlebar: Some(caption::titlebar(APP_NAME)),
                #[cfg(target_os = "linux")]
                window_decorations: Some(gpui::WindowDecorations::Server),
                #[cfg(target_os = "linux")]
                app_id: Some("simple_live_desktop".into()),
                focus: activate,
                inactive_frame_interval: None,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(420.), px(280.))),
                ..Default::default()
            },
            move |w, cx| {
                w.set_window_title(&caption::window_title("播放器"));
                // 首次建立图形设备和编译着色器可能耗时数秒，窗口就绪后再启动播放时钟。
                let player = match Player::prepare(options, session_host) {
                    Ok(playback) => {
                        Some(cx.new(|cx| playback.mount(None, Some(window_error), w, cx)))
                    }
                    Err(e) => {
                        window_error.replace(Some(e));
                        w.remove_window();
                        None
                    }
                };
                cx.new(|_| Demo(player))
            },
        );
        cx.spawn(async move |cx| {
            if let Err(e) = opening.await {
                error.replace(Some(e.context("创建播放窗口失败")));
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        if activate {
            cx.activate(true);
        }
    });
    host.finish()?;
    if let Some(err) = failure.take() {
        return Err(err);
    }
    Ok(())
}

struct Playback {
    host: PlayerHost,
    state: Arc<Session>,
    source: Source,
    options: Options,
    metrics: Option<std::io::BufWriter<std::fs::File>>,
}

impl Playback {
    fn mount(
        self,
        back: Option<Back>,
        demo: Option<Failure>,
        window: &mut Window,
        cx: &mut Context<Player>,
    ) -> Player {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let now = Instant::now();
        let mut player = Player {
            focus,
            back,
            demo,
            started: now,
            submitted: 0,
            #[cfg(target_os = "linux")]
            gpu: window.gpu_specs(),
            current_backend: None,
            previous_decoded: 0,
            previous_hardware: 0,
            fallback: false,
            brightness: 100,
            volume_drag: false,
            mode: VideoMode::Normal,
            window_fill: false,
            mini: None,
            pending_mini: None,
            show_info: false,
            titlebar_hidden: false,
            last_input: now,
            mouse: window.mouse_position(),
            title: match window.window_title() {
                name if !name.trim().is_empty() => name.into(),
                _ if matches!(&self.source, Source::Local(_)) => {
                    caption::window_title("本地播放").into()
                }
                _ => caption::window_title("直播间").into(),
            },
            previous_samples: 0,
            last_failure: None,
            route_retries: 0,
            picture: None,
            ended: false,
            error: None,
            silent: false,
            muted: self.options.muted,
            volume: self.options.volume.unwrap_or(60),
            playback: self,
            #[cfg(feature = "client")]
            chat_polled_at: now,
            #[cfg(feature = "client")]
            room: None,
            #[cfg(target_os = "macos")]
            awake: power::KeepAwake::default(),
            #[cfg(target_os = "macos")]
            _visibility: None,
        };
        // 可见且正在播放时阻止空闲熄屏（macOS 的空闲锁屏由显示器休眠触发）。
        #[cfg(target_os = "macos")]
        {
            player._visibility = Some(cx.observe_window_visibility(
                window,
                |player, _visibility, window, cx| {
                    player.update_awake(window);
                    cx.notify();
                },
            ));
        }
        // 定时结束不依赖可见性或 GPU 刷新，SSH 验收也可使用。
        if let Some(seconds) = player.playback.options.seconds.take() {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs(seconds.into()))
                    .await;
                let _ = this.update_in(cx, |p, w, cx| p.leave(w, cx));
            })
            .detach();
        }
        player
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.state.cancel();
    }
}

const CONTROL_HEIGHT: f32 = 50.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VideoMode {
    Normal,
    WindowFill,
    Fullscreen,
    Mini,
}

impl VideoMode {
    // AppKit 异步切换系统全屏。保留切换前的窗口布局，绿色按钮、菜单和 F 共用同一状态。
    fn current(fullscreen: bool, window_fill: bool, mini: bool) -> Self {
        match (fullscreen, window_fill, mini) {
            (true, _, _) => Self::Fullscreen,
            (false, _, true) => Self::Mini,
            (false, true, false) => Self::WindowFill,
            (false, false, false) => Self::Normal,
        }
    }

    fn shows_toolbar(self) -> bool {
        matches!(self, Self::Normal | Self::WindowFill)
    }

    #[cfg(feature = "client")]
    fn allows_sidebar(self, width: f32) -> bool {
        self == Self::Normal && width >= client::INLINE_CHAT
    }
}

#[cfg(all(target_os = "macos", feature = "ui-checks"))]
pub fn set_mini_pointer(view: &gpui::AnyView, cx: &mut App, inside: bool) -> Result<()> {
    // 只替换测试窗口采样的局部坐标，不移动系统鼠标，仍走原生坐标转换和悬停检测。
    let entity = view
        .clone()
        .downcast::<Player>()
        .map_err(|_| anyhow!("不是播放视图"))?;
    entity.update(cx, |player, _| {
        let mini = player.mini.as_mut().ok_or_else(|| anyhow!("未进入小窗"))?;
        let p = if inside { 70. } else { -70. };
        mini.test_pointer = Some(objc2_core_foundation::CGPoint::new(p, p));
        Ok(())
    })
}

#[cfg(all(target_os = "macos", feature = "ui-checks"))]
pub fn check_video_layout(
    view: &gpui::AnyView,
    cx: &App,
    fill: bool,
    fullscreen: bool,
    hover: Option<bool>,
    info: bool,
) -> Result<()> {
    let entity = view
        .clone()
        .downcast::<Player>()
        .map_err(|_| anyhow!("不是播放视图"))?;
    let player = entity.read(cx);
    let mode = VideoMode::current(fullscreen, fill, hover.is_some());
    ensure!(
        player.mini.as_ref().map(|m| m.hovered) == hover,
        "小窗悬停状态不符"
    );
    ensure!(player.show_info == info, "播放信息显示状态不符");
    if info {
        let playback = player.playback.state.playback.lock().unwrap();
        let video = playback.video.ok_or_else(|| anyhow!("缺少解码信息"))?;
        ensure!(
            video.width > 0 && video.height > 0 && !video.codec.is_empty(),
            "解码信息不完整"
        );
        println!(
            "decoder_info={} {}x{} hw={}",
            video.codec,
            video.width,
            video.height,
            video.hardware.is_some()
        );
    }
    ensure!(
        player.mode == mode,
        "播放布局不符，预期 {mode:?}，实际 {:?}",
        player.mode
    );
    ensure!(
        player.submitted > 0 && player.error.is_none(),
        "视频未正常播放"
    );
    #[cfg(feature = "client")]
    if let Some(room) = &player.room {
        ensure!(
            room.inline_chat() == (mode == VideoMode::Normal),
            "右侧信息栏状态不符"
        );
    }
    Ok(())
}

fn video_bounds(bounds: Bounds<gpui::Pixels>, aspect: f32) -> Bounds<gpui::Pixels> {
    let width = bounds.size.width.min(bounds.size.height * aspect);
    let height = width / aspect;
    let origin = gpui::point(
        bounds.origin.x + (bounds.size.width - width) * 0.5,
        bounds.origin.y + (bounds.size.height - height) * 0.5,
    );
    Bounds::new(origin, size(width, height))
}

struct Player {
    focus: FocusHandle,
    back: Option<Back>,
    demo: Option<Failure>,
    playback: Playback,
    picture: Option<Picture>,
    started: Instant,
    submitted: u64,
    #[cfg(target_os = "linux")]
    gpu: Option<gpui::GpuSpecs>,
    current_backend: Option<&'static str>,
    previous_decoded: u64,
    previous_hardware: u64,
    fallback: bool,
    brightness: u8,
    volume_drag: bool,
    mode: VideoMode,
    window_fill: bool,
    mini: Option<mini::MiniWindow>,
    pending_mini: Option<gpui::Task<()>>,
    show_info: bool,
    titlebar_hidden: bool,
    last_input: Instant,
    mouse: gpui::Point<gpui::Pixels>,
    title: gpui::SharedString,
    previous_samples: u64,
    last_failure: Option<player_ffmpeg::MediaError>,
    route_retries: usize,
    ended: bool,
    error: Option<String>,
    silent: bool,
    muted: bool,
    volume: u8,
    #[cfg(feature = "client")]
    chat_polled_at: Instant,
    #[cfg(feature = "client")]
    room: Option<client::Room>,
    #[cfg(target_os = "macos")]
    awake: power::KeepAwake,
    #[cfg(target_os = "macos")]
    _visibility: Option<gpui::Subscription>,
}

impl Player {
    fn prepare(options: Options, host: PlayerHost) -> Result<Playback> {
        ensure!(
            options.simulation.is_none()
                && options.pause_at.is_none()
                && options.occlude_after.is_none()
                && options.danmaku.is_none()
                && options.seed.is_none()
                && !options.opaque
                && !options.reduced_motion
                && !options.long_danmaku,
            "此窗口测试选项仅限 Windows"
        );
        let source = if let Some(live) = &options.live {
            ensure!(
                live.switch.is_none()
                    && live.refresh.is_none()
                    && live.automatic.is_none()
                    && live.alternate.is_none(),
                "此直播测试选项仅限 Windows"
            );
            Source::Live(live.primary.clone())
        } else {
            Source::Local(
                options
                    .input
                    .clone()
                    .ok_or_else(|| anyhow!("需要本地文件或直播源"))?,
            )
        };
        let metrics = options.metrics.as_deref().map(crate::output).transpose()?;
        let volume = if options.muted {
            0
        } else {
            options.volume.unwrap_or(60)
        };
        let state = host.start(source.clone(), volume, !options.no_audio, options.decoder)?;
        Ok(Playback {
            host,
            state,
            source,
            options,
            metrics,
        })
    }

    fn leave(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.exit_mini(w, cx);
        self.hide_titlebar(false, w);
        self.playback.state.cancel();
        if let Some(back) = self.back.take() {
            back(w, cx);
        } else {
            w.remove_window();
        }
    }

    fn hide_titlebar(&mut self, hidden: bool, _w: &Window) {
        if self.titlebar_hidden != hidden {
            #[cfg(target_os = "macos")]
            _w.set_native_titlebar_visibility(!hidden);
            self.titlebar_hidden = hidden;
        }
    }

    fn restart(&mut self) {
        #[cfg(feature = "client")]
        if let Some(room) = &mut self.room {
            room.cancel_request();
            room.reset_overlay();
        }
        self.playback.state.cancel();
        self.ended = true;
        let volume = if self.muted { 0 } else { self.volume };
        match self.playback.host.start(
            self.playback.source.clone(),
            volume,
            !self.playback.options.no_audio,
            if self.fallback {
                DecoderMode::Software
            } else {
                self.playback.options.decoder
            },
        ) {
            Ok(next) => {
                self.previous_hardware +=
                    self.playback.state.hardware_frames.load(Ordering::Relaxed);
                self.previous_decoded += self.playback.state.decoded.load(Ordering::Relaxed);
                self.previous_samples += self.playback.state.samples.load(Ordering::Relaxed);
                self.playback.state = next;
                self.picture = None;
                self.ended = false;
                self.silent = false;
                self.error = None;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    fn action(&mut self, name: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.last_input = Instant::now();
        let mini = self.mini.is_some() || self.pending_mini.is_some();
        if mini && matches!(name, "fill" | "full") {
            self.exit_mini(w, cx);
        }
        match name {
            "info" => self.show_info = !self.show_info,
            "mini" => self.toggle_mini(w, cx),
            "close-mini" => return self.leave(w, cx),
            "back" if self.show_info => self.show_info = false,
            "back" if mini => self.exit_mini(w, cx),
            "back" if w.is_fullscreen() => w.toggle_fullscreen(),
            "back" if self.window_fill => self.window_fill = false,
            "back" => return self.leave(w, cx),
            "fill" if w.is_fullscreen() => {
                self.window_fill = true;
                w.toggle_fullscreen();
            }
            "fill" => self.window_fill = mini || !self.window_fill,
            "full" => {
                self.hide_titlebar(false, w);
                w.toggle_fullscreen();
            }
            "play" if self.ended => self.restart(),
            "play" => {
                #[cfg(feature = "client")]
                if let Some(room) = &mut self.room {
                    room.cancel_request();
                }
                let s = &self.playback.state;
                if matches!(self.playback.source, Source::Live(_)) {
                    if s.paused.load(Ordering::Acquire) {
                        self.restart();
                    } else {
                        s.paused.store(true, Ordering::Release);
                        s.cancel();
                    }
                } else {
                    s.paused.fetch_xor(true, Ordering::AcqRel);
                }
            }
            "mute" | "up" | "down" => {
                match name {
                    "up" => self.volume = (self.volume + 5).min(100),
                    "down" => self.volume = self.volume.saturating_sub(5),
                    _ => (),
                }
                self.muted = if name == "mute" {
                    !self.muted
                } else {
                    self.volume == 0
                };
                self.playback
                    .state
                    .volume
                    .store(if self.muted { 0 } else { self.volume }, Ordering::Relaxed);
            }
            #[cfg(feature = "client")]
            name if self.room.is_some() => self.room_action(name, cx),
            _ => return,
        }
        cx.notify();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.last_input = Instant::now();
        #[cfg(feature = "client")]
        if self.mini.is_none() && self.room_key(e, cx) {
            cx.stop_propagation();
            return;
        }
        let key = e.keystroke.key.as_str();
        if e.keystroke.modifiers.secondary(cx)
            || e.keystroke.modifiers.platform
            || (e.is_held && !matches!(key, "up" | "down"))
        {
            return;
        }
        let command = match key {
            "escape" => "back",
            "space" => "play",
            "m" => "mute",
            "t" | "f8" => "mini",
            "i" => "info",
            "w" | "f12" => "fill",
            "f" | "enter" | "f11" => "full",
            "up" | "down" => key,
            "n" => "route",
            "q" => "quality",
            "d" if self.mini.is_none() => "overlay",
            _ => return,
        };
        self.action(command, window, cx);
        cx.stop_propagation();
    }

    fn icon_button(
        &self,
        id: &'static str,
        icon: Icon,
        tip: impl Into<gpui::SharedString>,
        p: Palette,
        cx: &Context<Self>,
    ) -> gpui::Stateful<Div> {
        let tip = tip.into();
        div()
            .id(id)
            .role(gpui::Role::Button)
            .aria_label(tip.clone())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(32.))
            .rounded(px(8.))
            .cursor_pointer()
            .hover(move |el| el.bg(p.selected))
            .tooltip(move |_, cx| cx.new(|_| simple_live_fluent::LabelTip(tip.clone())).into())
            .on_click(cx.listener(move |this, _, w, cx| {
                this.action(id, w, cx);
                cx.stop_propagation();
            }))
            .child(icon.glyph(18.))
    }

    fn adjust_volume(&mut self, value: u8, cx: &mut Context<Self>) {
        self.volume = value.min(100);
        self.muted = self.volume == 0;
        self.playback
            .state
            .volume
            .store(self.volume, Ordering::Relaxed);
        cx.notify();
    }

    fn volume_control(&self, p: Palette, cx: &Context<Self>) -> gpui::Stateful<Div> {
        use std::{cell::Cell, rc::Rc};
        const WIDTH: f32 = 86.;
        let start = Rc::new(Cell::new(0.));
        let down = start.clone();
        let drag = start.clone();
        let volume = if self.muted { 0 } else { self.volume };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .cursor_pointer()
            .on_children_prepainted(move |bounds, _, _| {
                if let Some(rail) = bounds.first() {
                    start.set(f32::from(rail.origin.x) + 8.);
                }
            })
            .child(simple_live_fluent::slider_rail(
                WIDTH,
                f32::from(volume) / 100.,
                p.dim,
                p.accent,
                p.surface,
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |me, e: &gpui::MouseDownEvent, _, cx| {
                    me.volume_drag = true;
                    me.adjust_volume(slider_percent(e.position.x.into(), down.get(), WIDTH), cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_move(cx.listener(move |me, e: &gpui::MouseMoveEvent, _, cx| {
                if me.volume_drag && e.dragging() {
                    me.adjust_volume(slider_percent(e.position.x.into(), drag.get(), WIDTH), cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|me, _, _, cx| {
                    if std::mem::take(&mut me.volume_drag) {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|me, _, _, cx| {
                    if std::mem::take(&mut me.volume_drag) {
                        cx.notify();
                    }
                }),
            )
            .id("volume-slider")
            .role(gpui::Role::Slider)
            .aria_label("音量")
            .aria_value(format!("{volume}%"))
    }

    #[cfg(target_os = "macos")]
    fn update_awake(&mut self, window: &Window) {
        let playing = !self.ended
            && self.error.is_none()
            && self.picture.is_some()
            && !self.playback.state.paused.load(Ordering::Acquire);
        self.awake.update(playing && window.is_visible());
    }

    fn poll(&mut self, w: &mut Window, _cx: &mut Context<Self>) {
        #[cfg(feature = "client")]
        self.poll_chat(_cx);
        #[cfg(target_os = "linux")]
        if self
            .playback
            .state
            .paint_failed
            .swap(false, Ordering::AcqRel)
        {
            self.playback.state.cancel();
            self.ended = true;
            self.picture = None;
            self.error = Some("无法绘制视频画面".into());
            if let Some(error) = &self.demo {
                error.replace(Some(anyhow!("无法绘制视频画面")));
                w.on_next_frame(|w, _| w.remove_window());
                w.request_animation_frame();
            }
            return;
        }
        let state = self.playback.state.clone();
        let mut pending = state.playback.lock().unwrap();
        let frame = pending.picture.take();
        if frame.is_some() {
            self.current_backend = pending.video.and_then(|v| v.hardware);
        }
        self.silent = pending.silent;
        let done = pending.finished.take();
        drop(pending);
        if let Some(picture) = frame {
            let old = self.picture.replace(picture);
            #[cfg(target_os = "linux")]
            if let Some(previous) = old {
                // GPUI 延迟到上一帧不再引用时再释放纹理。
                let _ = w.drop_image(previous.buffer);
            }
            #[cfg(target_os = "macos")]
            drop(old);
            self.submitted += 1;
            #[cfg(feature = "client")]
            if self.submitted == 1
                && let Some(room) = &self.room
            {
                room.record_watch(_cx);
            }
        }
        if let Some(result) = done
            && (!state.paused.load(Ordering::Acquire)
                || matches!(self.playback.source, Source::Local(_)))
        {
            self.ended = true;
            if let Err(e) = result {
                self.last_failure = e.downcast_ref::<player_ffmpeg::MediaError>().copied();
                if !self.fallback
                    && self.playback.options.decoder == DecoderMode::Auto
                    && self.last_failure.is_some_and(|e| e.stage == "hardware")
                {
                    self.fallback = true;
                    self.restart();
                    w.request_animation_frame();
                    return;
                }
                #[cfg(feature = "client")]
                if let Some(failure) = self.last_failure
                    && self.recover(failure, _cx)
                {
                    w.request_animation_frame();
                    return;
                }
                self.error = Some(e.to_string());
                if let Some(error) = &self.demo {
                    error.replace(Some(e));
                }
            }
            if self.demo.is_some() {
                w.on_next_frame(|w, _| w.remove_window());
                w.request_animation_frame();
            }
        }
        if !self.ended && !state.paused.load(Ordering::Acquire) {
            // 即使没有新视频帧，也要在下一次显示刷新时推进滚动弹幕。
            w.request_animation_frame();
        }
        #[cfg(target_os = "macos")]
        self.update_awake(w);
    }
}

fn slider_percent(x: f32, start: f32, width: f32) -> u8 {
    ((x - start) * 100. / width).round().clamp(0., 100.) as u8
}

impl Player {
    fn controls(&self, width: f32, paused: bool, p: Palette, cx: &Context<Self>) -> Div {
        let label = if self.ended {
            "重新播放"
        } else if paused {
            "继续"
        } else {
            "暂停"
        };
        let mini = self.mode == VideoMode::Mini;
        let mut bar = div()
            .flex()
            .w_full()
            .items_center()
            .px(px(10.))
            .gap(px(4.))
            .h(px(CONTROL_HEIGHT))
            .flex_none()
            .text_color(p.text)
            .child(self.icon_button(
                "play",
                if paused || self.ended {
                    Icon::Play
                } else {
                    Icon::Pause
                },
                label,
                p,
                cx,
            ));
        if !self.playback.options.no_audio {
            let sound = if self.silent {
                "无音频".into()
            } else if self.muted {
                "取消静音 (M)".into()
            } else {
                format!("静音 (M) · 音量 {}%", self.volume)
            };
            bar = bar.child(self.icon_button(
                "mute",
                if self.muted || self.silent {
                    Icon::Muted
                } else {
                    Icon::Speaker
                },
                sound,
                p,
                cx,
            ));
            if width >= 660. || (mini && width >= 340.) {
                bar = bar.child(self.volume_control(p, cx));
            }
        }
        bar = bar.child(div().flex_1());
        #[cfg(feature = "client")]
        if !mini {
            bar = self.room_controls(bar, width, p, cx);
        }
        bar = bar
            .child(
                self.icon_button("info", Icon::Info, "播放与解码信息 (I)", p, cx)
                    .aria_keyshortcuts("I")
                    .aria_expanded(self.show_info)
                    .when(self.show_info, |el| {
                        el.text_color(if p.dark { rgb(0x94ccff) } else { p.accent })
                    }),
            )
            .child(
                self.icon_button(
                    "mini",
                    if mini { Icon::ExitMini } else { Icon::Mini },
                    if mini {
                        "还原播放窗口 (T)"
                    } else if cfg!(target_os = "linux") {
                        "小窗播放 (T)"
                    } else {
                        "置顶小窗 (T)"
                    },
                    p,
                    cx,
                )
                .aria_keyshortcuts("T F8"),
            );
        if mini {
            return bar.child(self.icon_button("close-mini", Icon::Close, "关闭播放", p, cx));
        }
        let fill = self.mode == VideoMode::WindowFill;
        let full = self.mode == VideoMode::Fullscreen;
        bar.child(
            self.icon_button(
                "fill",
                if fill {
                    Icon::ExitFillWindow
                } else {
                    Icon::FillWindow
                },
                if fill {
                    "退出窗口全屏 (W)"
                } else {
                    "窗口全屏 (W)"
                },
                p,
                cx,
            )
            .aria_keyshortcuts("W"),
        )
        .child(
            self.icon_button(
                "full",
                if full {
                    Icon::Restore
                } else {
                    Icon::Fullscreen
                },
                if full {
                    "退出视频全屏 (F)"
                } else {
                    "视频全屏 (F)"
                },
                p,
                cx,
            )
            .aria_keyshortcuts("F"),
        )
    }

    fn toolbar(&self, w: &Window, width: f32, p: Palette, cx: &Context<Self>) -> Div {
        let leading = self.back.is_some().then(|| {
            let (label, key) = if cfg!(target_os = "linux") {
                ("返回 (Esc)", "Escape")
            } else {
                ("返回 (⌘[)", "Meta+[")
            };
            self.icon_button("back", Icon::Back, label, p, cx)
                .aria_keyshortcuts(key)
                .into_any_element()
        });
        let hw = self.current_backend;
        let badge = (width >= 680. && self.picture.is_some()).then(|| {
            div()
                .text_size(px(11.))
                .text_color(p.dim)
                .px(px(9.))
                .py(px(3.))
                .rounded_full()
                .bg(p.selected)
                .child(hw.map_or("软件解码", hardware_label))
                .into_any_element()
        });
        caption::toolbar(w, p.text, p.dim, self.title.clone(), leading, badge).bg(p.background)
    }
}

impl Render for Player {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 在取视频帧、更新纹理和布局前取样，避免这些工作的耗时改变弹幕步长。
        #[cfg(feature = "client")]
        let frame_at = Instant::now();
        self.poll(w, cx);
        let width = f32::from(w.viewport_size().width);
        let mode = VideoMode::current(w.is_fullscreen(), self.window_fill, self.mini.is_some());
        let mini = mode == VideoMode::Mini;
        let changed = self.mode != mode;
        if changed {
            self.mode = mode;
            self.last_input = Instant::now();
            self.volume_drag = false;
        }
        #[cfg(feature = "client")]
        if let Some(room) = &mut self.room {
            room.layout(width, mode, changed);
            if mini && changed {
                room.reset_overlay();
            }
        }
        let floating = mode != VideoMode::Normal;
        let paused = self.playback.state.paused.load(Ordering::Acquire);
        let hide_bar = floating
            && self.last_input.elapsed() >= Duration::from_millis(2600)
            && !self.ended
            && !paused
            && !self.volume_drag
            && self.picture.is_some();
        #[cfg(feature = "client")]
        let hide_bar = hide_bar && !self.room.as_ref().is_some_and(client::Room::menu_open);
        let hide_bar = if let Some(mini) = &mut self.mini {
            #[cfg(target_os = "linux")]
            {
                mini.hovered = w.is_window_hovered();
            }
            #[cfg(target_os = "macos")]
            {
                mini.hovered = mini.contains_pointer();
            }
            !mini.hovered && !self.volume_drag
        } else {
            hide_bar
        };
        self.hide_titlebar(mini, w);
        let p = Palette::new(self.playback.options.theme, w);
        let controls_palette = if floating && !p.dark {
            Palette::new(Theme::Dark, w)
        } else {
            p
        };
        let mut screen = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &gpui::MouseDownEvent, w, cx| {
                    if e.click_count == 2 {
                        this.action(if mini { "mini" } else { "full" }, w, cx);
                    } else if mini && e.click_count == 1 {
                        cx.stop_propagation();
                        w.start_window_move();
                    }
                }),
            );
        if let Some(image) = &self.picture {
            let aspect = image.aspect;
            let buffer = image.buffer.clone();
            #[cfg(target_os = "linux")]
            let session = self.playback.state.clone();
            screen = screen.child(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| {
                        let rect = video_bounds(bounds, aspect);
                        #[cfg(target_os = "macos")]
                        w.paint_surface(rect, buffer);
                        #[cfg(target_os = "linux")]
                        {
                            let width = (f32::from(rect.size.width) * w.scale_factor()).ceil();
                            session.display_width.store(width as u32, Ordering::Relaxed);
                            if w.paint_image(rect, rect, Default::default(), buffer, 0, false)
                                .is_err()
                            {
                                session.paint_failed.store(true, Ordering::Release);
                                w.request_animation_frame();
                            }
                        }
                    },
                )
                .size_full(),
            );
            if self.brightness < 100 {
                let alpha = u32::from(100 - self.brightness) * 255 / 100;
                screen = screen.child(div().absolute().inset_0().bg(gpui::rgba(alpha)));
            }
        } else if self.error.is_none() && !paused {
            screen = screen.child(simple_live_fluent::progress_ring(
                "video-loading",
                p.accent,
                40.,
            ));
        }
        #[cfg(feature = "client")]
        if !mini && let Some(room) = &mut self.room {
            let aspect = self
                .picture
                .as_ref()
                .filter(|_| !paused && !self.ended)
                .map(|f| f.aspect);
            screen = room.draw_overlay(screen, aspect, frame_at, cx);
        }
        if let Some(text) = self
            .error
            .as_ref()
            .cloned()
            .or_else(|| (paused && !mini).then(|| "已暂停".into()))
        {
            screen = screen.child(
                div()
                    .absolute()
                    .rounded(px(8.))
                    .p(px(14.))
                    .bg(p.surface)
                    .child(text),
            );
        }
        if self.show_info {
            screen = screen.child(self.info_panel(w, cx));
        }
        // 控制条在画面内独立叠放。显示、隐藏或拖动音量时不会重新计算视频和弹幕尺寸。
        if floating && !hide_bar {
            let controls = self.controls(width, paused, controls_palette, cx);
            screen = screen.child(
                controls
                    .absolute()
                    .left_0()
                    .bottom_0()
                    .occlude()
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(rgba(0x07090d99), 0.),
                        linear_color_stop(rgba(0x07090dea), 1.),
                    ))
                    .when(p.high_contrast, |el| el.bg(p.background))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            );
        }
        let body = div()
            .relative()
            .flex()
            .min_h_0()
            .flex_1()
            .bg(rgb(0x080b10))
            .child(screen);
        #[cfg(feature = "client")]
        let body = if mini {
            body
        } else {
            self.room_body(body, p, cx)
        };

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(p.surface)
            .text_color(p.text)
            .font_family(simple_live_fluent::UI_FONT)
            .text_size(px(14.))
            .track_focus(&self.focus)
            .when(floating && !mini, |el| {
                el.on_mouse_move(cx.listener(move |this, e: &gpui::MouseMoveEvent, _, cx| {
                    if this.mouse == e.position {
                        return;
                    }
                    this.mouse = e.position;
                    this.last_input = Instant::now();
                    if hide_bar {
                        cx.notify();
                    }
                }))
            })
            .on_key_down(cx.listener(Self::key))
            .on_action(|_: &CloseWindow, w, cx| {
                cx.stop_propagation();
                w.remove_window();
            })
            .on_action(cx.listener(|this, _: &ToggleMini, w, cx| this.action("mini", w, cx)))
            .on_action(cx.listener(|this, _: &ToggleInfo, w, cx| this.action("info", w, cx)))
            .on_action(cx.listener(|this, _: &FullScreen, w, cx| {
                this.action("full", w, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &GoBack, w, cx| this.action("back", w, cx)))
            .on_action(cx.listener(|this, _: &ToggleWindowFill, w, cx| this.action("fill", w, cx)))
            .when(self.playback.options.mouse_back, |d| {
                d.on_mouse_down(
                    MouseButton::Navigate(NavigationDirection::Back),
                    cx.listener(|this, _, w, cx| this.action("back", w, cx)),
                )
            })
            .when(mode.shows_toolbar(), |root| {
                root.child(self.toolbar(w, width, p, cx))
            })
            .child(body)
            .when(!floating, |root| {
                root.child(
                    self.controls(width, paused, p, cx)
                        .border_t_1()
                        .border_color(p.line),
                )
            })
            .children(caption::resize_handles(w))
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.playback.state.cancel();
        let s = &self.playback.state;
        let hardware = self.previous_hardware + s.hardware_frames.load(Ordering::Relaxed);
        let frames = self.previous_decoded + s.decoded.load(Ordering::Relaxed);
        let stats = serde_json::json!({
            "decoder_requested": mode_name(self.playback.options.decoder),
            "decoder": decoder_name(hardware, frames, s.backend.get().copied()),
            "fallback": self.fallback || (self.playback.options.decoder == DecoderMode::Auto && hardware < frames),
            "hardware_frames": hardware, "renderer": if cfg!(target_os = "macos") { "metal" } else { "wgpu" }, "elapsed_ms": self.started.elapsed().as_millis(),
            "decoded_frames": frames, "submitted_frames": self.submitted,
            "audio_frames": self.previous_samples + s.samples.load(Ordering::Relaxed), "failed": self.error.is_some(),
            "route_retries": self.route_retries, "last_failure": self.last_failure,
        });
        #[cfg(target_os = "linux")]
        let stats = {
            let mut stats = stats;
            stats["audio_failed"] = self.silent.into();
            stats["display_width"] = s.display_width.load(Ordering::Relaxed).into();
            if let Some(gpu) = &self.gpu {
                stats["gpu"] = gpu.device_name.clone().into();
                stats["software_renderer"] = gpu.is_software_emulated.into();
            }
            stats
        };
        if let Some(metrics) = &mut self.playback.metrics
            && writeln!(metrics, "{stats}")
                .and_then(|_| metrics.flush())
                .is_err()
        {
            eprintln!("无法写入播放指标");
        }
        if let Some(error) = &self.demo {
            println!("{stats}");
            if self.submitted == 0 && error.borrow().is_none() {
                error.replace(Some(anyhow!("未提交视频画面")));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_fullscreen_returns_to_previous_window_layout() {
        for (fill, expected) in [(true, VideoMode::WindowFill), (false, VideoMode::Normal)] {
            assert_eq!(VideoMode::current(false, fill, false), expected);
            assert_eq!(VideoMode::current(true, fill, false), VideoMode::Fullscreen);
            assert_eq!(VideoMode::current(false, fill, true), VideoMode::Mini);
            assert_eq!(VideoMode::current(false, fill, false), expected);
        }
    }

    #[test]
    #[cfg(feature = "client")]
    fn sidebar_only_fits_in_a_regular_wide_window() {
        for width in [360., 709., 710., 1030., 3840.] {
            assert_eq!(VideoMode::Normal.allows_sidebar(width), width >= 710.);
            assert!(!VideoMode::WindowFill.allows_sidebar(width));
            assert!(!VideoMode::Fullscreen.allows_sidebar(width));
            assert!(!VideoMode::Mini.allows_sidebar(width));
        }
    }

    #[test]
    fn volume_slider_rounds_and_clamps() {
        assert_eq!(slider_percent(-5., 10., 86.), 0);
        assert_eq!(slider_percent(53., 10., 86.), 50);
        assert_eq!(slider_percent(119., 10., 86.), 100);
    }
    #[test]
    fn statistics_never_guess_a_hardware_decoder_from_preferences() {
        assert_eq!(decoder_name(0, 0, None), "none");
        assert_eq!(decoder_name(0, 10, None), "software");
        assert_eq!(decoder_name(2, 10, Some("nvdec")), "mixed");
        assert_eq!(decoder_name(10, 10, Some("nvdec")), "nvdec");
    }
}
