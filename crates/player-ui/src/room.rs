#[cfg(feature = "client")]
pub(crate) mod client;
mod controls;
mod danmaku;
mod drawer;
pub(crate) mod gamepad;
mod input;
#[cfg(test)]
mod lifecycle;
mod live;
mod local;
mod metrics;
mod native;
mod pacing;
mod panel;
mod perf;
mod pointer;
mod popularity;
mod power;
#[cfg(feature = "client")]
mod preferences;
mod screenshot;
mod slide;
mod sound;
mod visibility;
mod worker;

use std::{
    cell::RefCell,
    rc::Rc,
    sync::mpsc::SyncSender,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow, bail};
use gpui::{
    App, Bounds, Context, Entity, FocusHandle, KeyDownEvent, MouseButton, MouseMoveEvent, Render,
    StyleRefinement, TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, div, prelude::*, px, size,
};
use player_core::{Command, DecoderMode, ErrorKind, Session, Signal, Source, Stage, State};
use player_renderer::Renderer;

use crate::{
    cli::Options,
    decoder::{Backend, WindowDevice, mode_name},
};
use controls::Action;
pub use controls::Palette;
use local::{Playback, Presented};
use panel::Panel;
#[cfg(feature = "client")]
pub use panel::opening_surface;
use worker::Workers;

type Failure = Rc<RefCell<Option<anyhow::Error>>>;

const DEFAULT_SIDEBAR: f32 = 280.;
// 对应 UWP ColumnRight。宽度包含 GridRight 左右留白，左侧留白兼作拖动区。
const SIDE_INSET: f32 = 8.;
const OPENING_BG: u32 = 0x0b1016;

pub fn run(options: Options) -> Result<()> {
    if std::env::var("GPUI_DISABLE_DIRECT_COMPOSITION").is_ok_and(|v| v == "true" || v == "1") {
        bail!("GPUI 的 DirectComposition 已禁用，无法合成视频与悬浮层");
    }
    let (tx, writer) = match options.metrics.as_deref() {
        Some(path) => {
            let (tx, writer) = metrics::start(path)?;
            (Some(tx), Some(writer))
        }
        None => (None, None),
    };
    let workers = Workers::default();
    let screenshots = screenshot::Capture::default();
    let pending = screenshots.clone();
    let joins = workers.clone();
    let has_video = options.input.is_some() || options.live.is_some();
    let title = simple_live_fluent::caption::window_title(if options.live.is_some() {
        "直播播放"
    } else if options.input.is_some() {
        "本地播放"
    } else {
        "湖畔落日  ·  合成测试  —  测试主播"
    });
    let outcome = Failure::default();
    let failure = outcome.clone();
    crate::run_application(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.), px(720.)), cx);
        let errors = failure.clone();
        let focus = !options.no_activate;
        let opening = cx.open_window(
            WindowOptions {
                focus,
                // 可见但失去焦点时，GPUI 默认的 30 Hz 限制会使 60 fps 视频持续落后。
                // 视频播放解除失焦限速，保留隐藏、暂停、节电与热保护策略。
                inactive_frame_interval: if has_video {
                    None
                } else {
                    WindowOptions::default().inactive_frame_interval
                },
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(360.), px(230.))),
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    Room::new(
                        options,
                        workers,
                        screenshots,
                        tx,
                        (errors, None),
                        window,
                        cx,
                    )
                })
            },
        );
        cx.spawn(async move |cx| {
            if let Err(e) = opening.await {
                failure.replace(Some(e.context("创建 GPUI 窗口失败")));
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        if focus {
            cx.activate(true);
        }
    });
    let decoded = joins.join();
    pending.finish()?;
    if let Some(writer) = writer {
        writer.join().map_err(|_| anyhow!("指标线程异常退出"))??;
    }
    decoded?;
    let live = player_ffmpeg::live_hardware_frames();
    println!("live_hardware_frames={live}");
    anyhow::ensure!(live == 0, "窗口关闭后仍有未归还的硬解帧");
    if let Some(e) = outcome.take() {
        return Err(e);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    top: f32,
    width: f32,
    height: f32,
    video_w: f32,
    video_h: f32,
    side: f32,
    commands: bool,
    scale: f32,
}

impl Layout {
    fn sidebar_width(width: f32, requested: f32) -> f32 {
        requested.clamp(100., (width - 480.).max(100.))
    }

    fn card_width(self) -> f32 {
        (self.side - 2. * SIDE_INSET).max(0.)
    }

    fn new(width: f32, height: f32, scale: f32, side: f32, normal: bool) -> Self {
        let side = if normal && width >= Self::DOCK_WIDTH {
            Self::sidebar_width(width, side)
        } else {
            0.
        };
        let video_w = width - side;
        Self {
            top: 0.,
            width,
            height,
            video_w,
            video_h: (height - if normal { 48. } else { 0. }).max(0.),
            side,
            commands: normal,
            scale,
        }
    }

    fn for_window(
        width: f32,
        height: f32,
        scale: f32,
        side: f32,
        mode: Mode,
        caption: bool,
    ) -> Self {
        let top = if caption && mode != Mode::Fullscreen {
            simple_live_fluent::caption::HEIGHT
        } else {
            0.
        };
        let mut layout = Self::new(
            width,
            (height - top).max(0.),
            scale,
            side,
            mode == Mode::Normal,
        );
        layout.top = top;
        layout
    }

    fn area(self) -> [u32; 4] {
        [
            0,
            (self.top * self.scale).round() as u32,
            (self.video_w * self.scale).round() as u32,
            (self.video_h * self.scale).round() as u32,
        ]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Normal,
    Fill,
    Fullscreen,
    Mini,
}

type ReturnToHome = Box<dyn FnOnce(&mut Window, &mut App)>;

struct Room {
    caption: Option<simple_live_fluent::caption::Caption>,
    back: Option<ReturnToHome>,
    is_pattern: bool,
    _window_observers: [gpui::Subscription; 3],
    closing: bool,
    mouse_back: bool,
    gamepad: gamepad::Gamepad,
    #[cfg(feature = "client")]
    station: Option<client::Playing>,
    #[cfg(feature = "client")]
    avatar_job: Option<gpui::Task<()>>,
    session: Session,
    live: Option<live::Live>,
    local: Option<Playback>,
    renderer: Option<Renderer>,
    failed_presentation: Option<metrics::Presentation>,
    adapter: Option<String>,
    pause_at: Option<u64>,
    occlude_after: Option<(u64, u32)>,
    submitted: u64,
    inactive_submits: u64,
    frame_pending: bool,
    pacing: pacing::Pacing,
    visible: bool,
    awake: power::KeepAwake,
    activity: perf::Activity,
    hidden_task: Option<gpui::Task<()>>,
    last_tick: Option<u128>,
    last_layout: Option<Layout>,
    ui_layout: Option<Layout>,
    first: Instant,
    last_input: Instant,
    pointer: pointer::Pointer,
    slide: Option<slide::Slide>,
    shade: slide::Shade,
    painted_controls: Option<bool>,
    focus: FocusHandle,
    windowed_focus: Option<Instant>,
    palette: Palette,
    panel: Entity<Panel>,
    sidebar: f32,
    dragging: bool,
    mode: Mode,
    restore: Option<native::Placement>,
    menu: bool,
    ui: controls::UiState,
    keyboard_focus: Option<Action>,
    comments: danmaku::Overlay,
    enabled: bool,
    settings: simple_live_danmaku::Settings,
    perf: perf::Composition,
    screenshots: screenshot::Capture,
    capture_mode: Option<screenshot::Request>,
    capture_tip: Option<screenshot::Tip>,
    last_overlay: Instant,
    next_overlay: Duration,
    keyword_editing: bool,
    chat_numbers: (u16, usize, &'static str),
    metrics: Option<SyncSender<metrics::Sample>>,
    reason: &'static str,
    failure: Failure,
}

impl Room {
    fn new(
        mut options: Options,
        workers: Workers,
        screenshots: screenshot::Capture,
        metrics: Option<SyncSender<metrics::Sample>>,
        host: (Failure, Option<ReturnToHome>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (failure, back) = host;
        let first = Instant::now();
        let is_pattern = options.live.is_none() && options.input.is_none();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        native::init_appearance(options.opaque, options.reduced_motion);
        let palette = Palette::new(options.theme, window);
        let panel = Self::build_panel(palette, window, cx);
        let density = if options.long_danmaku {
            3
        } else {
            options.danmaku.unwrap_or(danmaku::DEFAULT_DENSITY)
        };
        let seed = options.seed.unwrap_or(42);
        println!(
            "overlay target={density} seed={seed} theme={:?} opaque={} reduced_motion={}",
            options.theme,
            native::opaque(),
            native::reduced_motion()
        );
        let mut session = Session::default();
        let mut local = None;
        let mut live = None;
        let renderer = (|| -> Result<_> {
            let renderer = if back.is_some() {
                Renderer::embedded(window)?
            } else {
                Renderer::new(window)?
            };
            if let Some(plan) = options.live.take() {
                live = Some(live::Live::new(plan, &options, workers, &mut session)?);
                session.send(Command::SetVolume(
                    f32::from(options.volume.unwrap_or(50)) / 100.,
                ))?;
                session.send(Command::SetMuted(options.muted))?;
            } else if let Some(path) = options.input.take() {
                session.send(Command::Open(Source::Local, options.decoder))?;
                session.send(Command::SetVolume(
                    f32::from(options.volume.unwrap_or(50)) / 100.,
                ))?;
                session.send(Command::SetMuted(options.muted))?;
                let factory = WindowDevice {
                    renderer: &renderer,
                    simulation: options.simulation,
                };
                let backend = Backend::select(options.decoder, &factory);
                let mut playback =
                    Playback::start(path, options.decoder, options.simulation, backend, workers)?;
                if !options.no_audio {
                    playback.enable_audio(session.volume(), session.muted())?;
                }
                local = Some(playback);
            } else {
                session.send(Command::Open(Source::Pattern, DecoderMode::Auto))?;
                session.report(session.generation(), Signal::Tracks)?;
            }
            Ok(renderer)
        })();
        let renderer = match renderer {
            Ok(renderer) => {
                println!(
                    "{}=D3D11 DXGI HWND adapter={} overlay=GPUI DirectComposition gpu={:?}",
                    if live.is_some() {
                        "live"
                    } else if local.is_some() {
                        "local"
                    } else {
                        "pattern"
                    },
                    renderer.adapter(),
                    window.gpu_specs()
                );
                Some(renderer)
            }
            Err(e) => {
                failure.replace(Some(e));
                Self::defer_dismiss(window, cx);
                None
            }
        };

        cx.on_release(|room, cx| room.pointer.cursor.restore(cx))
            .detach();
        let activation = cx.observe_window_activation(window, |room, window, cx| {
            if !window.is_window_active() {
                room.pointer.cursor.restore(cx);
                room.interrupt_slide(cx);
                room.cancel_chat_drag(cx);
            }
        });
        let visibility = cx.observe_window_visibility(window, |room, visibility, window, cx| {
            room.visible = visibility.is_visible();
            room.update_power();
            if !visibility.is_visible() {
                room.pointer.cursor.restore(cx);
                room.interrupt_slide(cx);
                room.cancel_chat_drag(cx);
                if let Some(request) = &room.capture_mode {
                    request.cancel();
                }
                room.comments.clear_visible();
                room.pacing.reset();
                if (room.live.is_some() || room.local.is_some()) && room.hidden_task.is_none() {
                    room.hidden_task = Some(Self::monitor_hidden(window, cx));
                }
            } else if !room.occluded()
                && room.hidden_task.take().is_some()
                && let Some(local) = &mut room.local
            {
                // 最小化期间没有正常刷新样本。旧布局仍由辅助定时器逐次核对。
                local.resume_wakes();
                room.arm_video_assist(window, cx);
            }
            cx.notify();
        });
        let appearance = cx.observe_window_appearance(window, move |room, window, cx| {
            room.palette = Palette::new(options.theme, window);
            room.panel.update(cx, |panel, cx| {
                panel.palette = room.palette;
                cx.notify();
            });
            cx.notify();
        });
        // 与帧率无关，暂停或最小化也按单调时钟关闭窗口。
        let limit = options.seconds.map(|s| Duration::from_secs(s.into()));
        if limit.is_some() || metrics.is_some() {
            let sampling = metrics.is_some();
            cx.spawn_in(window, async move |this, cx| {
                let mut deadline = Duration::from_secs(1);
                loop {
                    let next = if sampling {
                        deadline
                    } else {
                        limit.unwrap_or(deadline)
                    };
                    cx.background_executor()
                        .timer(next.saturating_sub(first.elapsed()))
                        .await;
                    let done = limit.is_some_and(|d| first.elapsed() >= d);
                    let result = cx.update(|window, cx| {
                        this.update(cx, |room, cx| {
                            if done {
                                if sampling {
                                    room.sample(None);
                                }
                                room.reason = "time_limit";
                                room.dismiss(window, cx);
                            } else {
                                room.sample(None);
                            }
                        })
                    });
                    if done || !matches!(result, Ok(Ok(()))) {
                        break;
                    }
                    deadline = Duration::from_secs(first.elapsed().as_secs() + 1);
                }
            })
            .detach();
        }
        if live.is_some() {
            Self::monitor_live(window, cx);
        }
        let mut awake = power::KeepAwake::default();
        if !is_pattern && renderer.is_some() {
            awake.prepare();
        }
        let comments = danmaku::Overlay::new(density, seed);
        if is_pattern && options.long_danmaku {
            comments.wide_fixture(session.generation());
        }
        comments.set_chat_limit(panel.read(cx).limit);
        Self {
            #[cfg(feature = "client")]
            station: None,
            caption: None,
            back,
            is_pattern,
            _window_observers: [activation, visibility, appearance],
            closing: false,
            mouse_back: options.mouse_back,
            gamepad: gamepad::Gamepad::new(options.gamepad, window, cx),
            #[cfg(feature = "client")]
            avatar_job: None,
            session,
            live,
            local,
            adapter: renderer.as_ref().map(|r| r.adapter().to_owned()),
            failed_presentation: None,
            pause_at: options.pause_at,
            occlude_after: options.occlude_after,
            renderer,
            submitted: 0,
            inactive_submits: 0,
            frame_pending: false,
            pacing: pacing::Pacing::new(),
            visible: window.is_visible(),
            awake,
            activity: Default::default(),
            hidden_task: None,
            last_tick: None,
            last_layout: None,
            ui_layout: None,
            first,
            last_input: first,
            pointer: pointer::Pointer::default(),
            slide: None,
            shade: slide::Shade::default(),
            painted_controls: None,
            focus,
            windowed_focus: None,
            palette,
            panel,
            sidebar: DEFAULT_SIDEBAR,
            dragging: false,
            mode: Mode::Normal,
            restore: None,
            menu: false,
            ui: Default::default(),
            keyboard_focus: None,
            comments,
            enabled: !options.no_danmaku && density > 0,
            settings: Default::default(),
            perf: perf::Composition::new(metrics.is_some()),
            screenshots,
            capture_mode: None,
            capture_tip: None,
            last_overlay: first,
            next_overlay: Duration::ZERO,
            keyword_editing: false,
            chat_numbers: (0, 0, "none"),
            metrics,
            reason: "user_close",
            failure,
        }
    }

    fn sample(&self, reason: Option<&'static str>) {
        let live = self.live.as_ref().map(live::Live::snapshot);
        self.record(reason, live, self.session.generation());
    }

    fn record(&self, reason: Option<&'static str>, live: Option<live::Report>, generation: u64) {
        if let Some(tx) = &self.metrics {
            let mut counts = self.local.as_ref().map(Playback::snapshot);
            let mut sound = self.sound().map(sound::Sound::snapshot);
            if let Some(l) = &self.live {
                counts = Some(l.counts(counts));
                if self.local.is_none() && self.session.state() != State::Opening {
                    sound = l.last_audio;
                }
            }
            if let (Some(c), Some(renderer)) = (&mut counts, &self.renderer) {
                c.gpu = renderer.gpu_stats();
            }
            let elapsed = self.first.elapsed();
            // live_event 只导出事件和首帧音画数据。避免在首帧提交后额外调用
            // DXGI GetFrameStatistics、扫描直方图和复制不会写出的适配器名称。
            let (adapter, visible, comments, perf, screenshot_reads, display) =
                if live.is_some_and(|report| report.event.is_some()) {
                    Default::default()
                } else {
                    (
                        self.adapter.clone(),
                        self.comments.visible(),
                        self.comments.stats(),
                        self.perf.snapshot(),
                        self.screenshots.reads(),
                        metrics::Display::new(self),
                    )
                };
            let sample = metrics::Sample {
                generation,
                live,
                elapsed,
                submits: self.submitted,
                inactive_submits: self.inactive_submits,
                local: counts,
                sound,
                muted: self.session.muted(),
                volume: self.session.volume(),
                adapter,
                visible,
                comments,
                perf,
                screenshot_reads,
                display,
                reason,
            };
            if tx.try_send(sample).is_err() {
                self.failure
                    .replace(Some(anyhow!("指标队列溢出或写线程退出")));
            }
        }
    }

    fn update_power(&mut self) {
        self.awake.update(
            self.visible
                && !self.occluded()
                && self.local.is_some()
                && self.session.state() == State::Playing,
        );
    }

    fn events(&mut self) {
        self.flush_events(false);
    }

    fn flush_events(&mut self, timed: bool) -> Option<Instant> {
        use std::{fmt::Write as _, io::Write as _};
        if self.session.state() != State::Playing {
            self.pacing.reset();
        }
        self.update_power();
        let output_start = timed.then(Instant::now);
        // 一次状态变化可产生多条消息。将同一批输出合为一次写入，保持事件顺序。
        // 仅非空批次分配，事件队列最多 64 条，日志管道断开不应使播放器崩溃。
        let mut events = self.session.drain_events();
        if let Some(first) = events.next() {
            let mut batch = String::with_capacity(512);
            for event in std::iter::once(first).chain(events) {
                let _ = writeln!(batch, "{event:?}");
            }
            let _ = std::io::stdout().write_all(batch.as_bytes());
        }
        output_start
    }

    fn sound(&self) -> Option<&sound::Sound> {
        self.local.as_ref()?.sound.as_ref()
    }

    fn paused(&self) -> bool {
        self.session.state() == State::Paused
    }

    fn overlay_tick(&self) -> u128 {
        self.session.position().as_nanos() * 60 / 1_000_000_000
    }

    fn finish_media(&mut self, partial: bool) -> Result<()> {
        if self.live.is_some() {
            return Err(live::network_error("eof").into());
        }
        self.session
            .report(self.session.generation(), Signal::Drained)?;
        self.reason = if partial { "partial" } else { "eof" };
        self.events();
        Ok(())
    }

    // 跟随 GPUI 的刷新机会。高刷屏上同一 60 Hz 图案周期内不重新布局或提交，
    // 唤醒延迟时直接跟随播放时钟。只保留一个弱引用回调，暂停与最小化时停止调度。
    fn schedule_frame(&mut self, window: &Window, cx: &Context<Self>) {
        if self.metrics.is_some()
            && let Some(local) = &mut self.local
        {
            local.trace_lateness(
                &self.perf,
                self.first,
                self.session.generation(),
                self.renderer.as_ref(),
            );
        }
        if self.frame_pending
            || self.occluded()
            || !window.is_visible()
            || self.paused()
            || (self.live.is_some() && self.local.is_none())
        {
            return;
        }
        self.frame_pending = true;
        let view = cx.weak_entity();
        window.on_next_frame(move |w, app| {
            let _ = view.update(app, |room, cx| {
                room.frame_pending = false;
                if !w.is_visible()
                    || room.paused()
                    || room.occluded()
                    || room.renderer.is_none()
                    || room.closing
                {
                    room.pacing.reset();
                    return;
                }
                // 图案依靠 60 Hz 时钟推进。视频有自己的到期时间，弹幕关闭后
                // 不再为弹幕主动触发布局，低帧率视频也不需要按显示器刷新率重绘。
                let at = room.session.position();
                let animate =
                    room.enabled && room.comments.needs_frame(at, room.session.generation());
                let overlay = if room.local.is_some() {
                    animate && at >= room.next_overlay
                } else {
                    room.last_tick != Some(room.overlay_tick())
                };
                let video = match &mut room.local {
                    Some(local) => {
                        if room.metrics.is_some() {
                            local.trace_lateness(
                                &room.perf,
                                room.first,
                                room.session.generation(),
                                room.renderer.as_ref(),
                            );
                        }
                        local.ready(room.session.position())
                    }
                    None => Ok(false),
                };
                let due = match video {
                    Ok(due) => due,
                    Err(e) => {
                        room.fail(e, w, cx);
                        return;
                    }
                };
                // 静态覆盖层走直提时，记录这次 GPUI 检查实际遇到的配额阻塞。
                // 需重绘弹幕时仍在 present 内检查，避免重复查询信号。
                let blocked =
                    !overlay && due && !room.renderer.as_mut().is_some_and(Renderer::frame_ready);
                room.arm_frame_assist(w, cx, due, blocked);
                if overlay || (due && !blocked) {
                    // 静态覆盖层可复用上一次 DComp 树。保留聊天刷新和控件隐藏期限，
                    // 尺寸、菜单、诊断、截图和会话状态变化仍走完整 GPUI 绘制。
                    if due && let Some(layout) = room.static_layout(w, animate) {
                        let before = room.submitted;
                        let result = room.submit_video_layer(layout, w, cx);
                        if room.enabled {
                            room.activity.idle_overlay_submitted +=
                                room.submitted.saturating_sub(before);
                        }
                        match result {
                            Err(e) => room.fail(e, w, cx),
                            Ok(()) if room.session.state() == State::Playing => {
                                room.schedule_frame(w, cx)
                            }
                            Ok(()) => cx.notify(),
                        }
                    } else {
                        room.activity.request(if due {
                            perf::Cause::Video
                        } else {
                            perf::Cause::Overlay
                        });
                        cx.notify()
                    }
                } else if !animate
                    && room
                        .painted_controls
                        .is_some_and(|shown| shown != room.controls_visible())
                {
                    // 视频可能停发或刚被辅助定时器提交。控件超时不能等下一帧视频。
                    room.activity.request(perf::Cause::Overlay);
                    cx.notify();
                } else {
                    // 消息面板只在内容发生变化时通知子视图，空闲时不重排播放器。
                    if !animate
                        && let Some(layout) = room.last_layout
                        && layout.side > 0.
                        && room.frame_chat_due()
                    {
                        room.sync_panel(layout, cx);
                    }
                    room.schedule_frame(w, cx);
                }
            });
        });
    }

    fn frame_chat_due(&self) -> bool {
        // 站点互动由已有的网络事件轮询驱动。面板不可见或没有新行时，
        // 聊天节流时间到期不应中断视频层直提。回放仍跟随媒体时钟。
        #[cfg(feature = "client")]
        if self.station.is_some() {
            return false;
        }
        self.ui.chat_due(self.session.generation())
    }

    fn static_layout(&self, window: &Window, animate: bool) -> Option<Layout> {
        let previous = self.last_layout?;
        (!animate
            && !self.ui.diagnostics
            && !self.menu
            && !self.dragging
            && self.keyboard_focus.is_none()
            && self.capture_mode.is_none()
            && self.session.state() == State::Playing
            && self.ui.tracks.is_none()
            // 控件显隐变化必须整帧重绘。悬停样式、菜单及操作仍由 GPUI 正常失效。
            && self.painted_controls == Some(self.controls_visible())
            && (previous.side == 0. || !self.frame_chat_due())
            && self.last_overlay.elapsed() < Duration::from_millis(250))
        .then(|| self.layout(window))
        .filter(|layout| *layout == previous)
    }

    fn present(
        &mut self,
        layout: Layout,
        window: &Window,
        cx: &Context<Self>,
        clock: &mut perf::VideoClock,
    ) -> Result<()> {
        let changed = self.last_layout != Some(layout);
        if !window.is_visible() || self.renderer.is_none() || self.session.state() == State::Ended {
            return Ok(());
        }
        if matches!(self.occlude_after, Some((0, _))) {
            self.inject_occlusion();
        }
        if self.occluded() {
            return Ok(());
        }
        self.schedule_frame(window, cx);
        if !self.renderer.as_mut().is_some_and(Renderer::frame_ready) {
            if self.paused() && changed {
                window.request_animation_frame();
            }
            return Ok(());
        }
        let tick = self.overlay_tick();
        if self.local.is_some() {
            self.last_tick = Some(tick);
            return self.present_local(layout, changed, window, cx, clock);
        }
        if self.live.is_some() {
            return Ok(());
        }
        if !changed && (self.paused() || self.last_tick == Some(tick)) {
            return Ok(());
        }
        let Some(renderer) = &mut self.renderer else {
            return Ok(());
        };
        clock.prepare();
        let area = layout.area();
        let position = self.session.position();
        if clock.api("pattern", || renderer.present(area, position))? {
            if changed {
                println!("layout={layout:?} mode={:?}", self.mode);
                self.last_layout = Some(layout);
            }
            self.submitted += 1;
            self.last_tick = Some(tick);
            if !self.paused() {
                self.session
                    .report(self.session.generation(), Signal::Presented)?;
                if self.submitted == 1 {
                    self.events();
                }
            }
        } else if self.paused() && changed {
            window.request_animation_frame();
        }
        Ok(())
    }

    fn present_local(
        &mut self,
        layout: Layout,
        changed: bool,
        window: &Window,
        cx: &Context<Self>,
        clock: &mut perf::VideoClock,
    ) -> Result<()> {
        let paused = self.paused();
        let (Some(local), Some(renderer)) = (&mut self.local, &mut self.renderer) else {
            return Ok(());
        };
        let generation = self.session.generation();
        let begin = self.metrics.is_some().then(Instant::now);
        let outcome = local.present_timed(
            renderer,
            layout.area(),
            changed,
            paused,
            self.session.position(),
            clock,
        );
        // 未提交时也须封闭准备阶段，包括等待、自然结束和早退错误。
        clock.end_prepare();
        let outcome = outcome?;
        if let Some(begin) = begin {
            self.activity.local_max = self.activity.local_max.max(begin.elapsed());
        }
        match outcome {
            Presented::Wait => {
                if paused && changed {
                    window.request_animation_frame();
                }
                return Ok(());
            }
            Presented::Redraw => {}
            Presented::Video => {
                let state_start = self.metrics.is_some().then(Instant::now);
                self.inactive_submits += u64::from(!window.is_window_active());
                let opening = self.session.state() == State::Opening;
                let resumed = self.session.state() == State::Buffering;
                let presented = local.presented();
                let first = opening || presented == 1;
                if first {
                    let counts = local.snapshot();
                    let mode = counts.actual().ok_or_else(|| anyhow!("缺少解码器信息"))?;
                    println!(
                        "decoder={} pixel_format={} adapter={} video_processes={} gpu_copies={} readbacks={}",
                        mode_name(mode),
                        counts.format.unwrap_or("unknown"),
                        renderer.adapter(),
                        counts.gpu.video_processes,
                        counts.gpu.gpu_copies,
                        counts.gpu.readbacks
                    );
                    if opening {
                        self.session.report(generation, Signal::Tracks)?;
                        self.session
                            .report(generation, Signal::DecoderChanged(mode))?;
                    }
                }
                self.session.report(generation, Signal::Presented)?;
                let pause = self.pause_at == Some(presented);
                if pause {
                    self.pause_at = None;
                    self.session.send(Command::Pause)?;
                    if let Some(sound) = &local.sound {
                        sound.control.pause(true);
                    }
                }
                self.live_video_progress(first);
                let setup = (first && state_start.is_some()).then(Instant::now);
                if first && !pause {
                    self.pacing.reset();
                    self.arm_video_assist(window, cx);
                }
                let armed = setup.map(|_| Instant::now());
                let output_start = if first || pause || resumed {
                    self.flush_events(armed.is_some())
                } else {
                    None
                };
                if let Some(begin) = state_start {
                    let done = Instant::now();
                    self.activity.state_max = self.activity.state_max.max(done - begin);
                    if let (Some(setup), Some(armed), Some(output)) = (setup, armed, output_start) {
                        self.activity
                            .record_first(begin, setup, armed, output, done);
                    }
                }
            }
            Presented::Finished { partial } => {
                self.finish_media(partial)?;
                Self::defer_dismiss(window, cx);
                return Ok(());
            }
        }
        self.last_layout = Some(layout);
        self.submitted += 1;
        Ok(())
    }

    fn fail(&mut self, mut e: anyhow::Error, window: &mut Window, cx: &mut Context<Self>) {
        if self.live.is_some()
            && let Some(err) = e.downcast_ref::<player_ffmpeg::MediaError>()
        {
            self.handle_live_error(*err, window, cx);
            return;
        }
        if let Some(err) = e.downcast_ref::<player_ffmpeg::MediaError>()
            && let (Some(local), Some(renderer)) = (&mut self.local, &mut self.renderer)
        {
            match local.fallback(renderer, err) {
                Ok(true) => {
                    if self.session.state() == State::Paused {
                        self.pause_at = Some(local.snapshot().presented + 1);
                    }
                    match self.session.send(Command::Switch(Source::Local)) {
                        Ok(()) => {
                            self.adapter = Some(renderer.adapter().to_owned());
                            self.last_tick = None;
                            self.last_layout = None;
                            self.events();
                            self.schedule_frame(window, cx);
                            return;
                        }
                        Err(failure) => e = failure.into(),
                    }
                }
                Ok(false) => local.error(err),
                Err(failure) => e = failure,
            }
        }
        let (stage, kind, code) = if let Some(err) = e.downcast_ref::<player_ffmpeg::MediaError>() {
            self.reason = if matches!(err.stage, "decode" | "hardware") {
                "decode_error"
            } else {
                "input_error"
            };
            let stage = match err.stage {
                "decode" | "hardware" => Stage::Decode,
                "read" => Stage::Read,
                _ => Stage::Open,
            };
            let kind = match err.kind {
                "device_lost" => ErrorKind::DeviceLost,
                "unsupported_codec" => ErrorKind::UnsupportedCodec,
                _ if stage == Stage::Decode => ErrorKind::Decode,
                _ => ErrorKind::InvalidInput,
            };
            (stage, kind, err.native_code)
        } else {
            (
                Stage::Render,
                ErrorKind::Render,
                e.downcast_ref::<windows::core::Error>().map(|e| e.code().0),
            )
        };
        let _ = self.session.report(
            self.session.generation(),
            Signal::Fault {
                stage,
                kind,
                native_code: code,
            },
        );
        self.failure.replace(Some(e));
        self.failed_presentation = self
            .renderer
            .take()
            .as_ref()
            .map(metrics::Presentation::from);
        Self::defer_dismiss(window, cx);
    }

    fn defer_dismiss(window: &Window, cx: &Context<Self>) {
        // 最小化时无下一帧，仍要让失败和 EOF 路径及时释放资源。
        cx.spawn_in(window, async move |view, cx| {
            let _ = cx.update(|window, cx| {
                let _ = view.update(cx, |room, cx| room.dismiss(window, cx));
            });
        })
        .detach();
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.closing, true) {
            return;
        }
        self.pointer.cursor.restore(cx);
        self.capture_mode.take();
        let Some(back) = self.back.take() else {
            window.remove_window();
            return;
        };
        if self.mode == Mode::Fullscreen {
            window.toggle_fullscreen();
        }
        // 脱离窗口事件后再恢复小窗和 Z 序，避免同步 WM_SIZE 重入。主视图只由弱引用回调持有。
        let restore = self.restore.take();
        let pinned = self.ui.pinned;
        let hwnd = native::handle(window);
        cx.spawn_in(window, async move |this, cx| {
            let Some(view) = this.upgrade() else { return };
            if (pinned || restore.is_some())
                && let Err(error) = hwnd.and_then(|hwnd| native::restore_home(hwnd, restore))
            {
                view.update(cx, |room, _| {
                    room.failure.replace(Some(error));
                });
            }
            let _ = cx.update(back);
        })
        .detach();
    }

    fn change_mode(
        &mut self,
        target: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let next = if self.mode == target {
            Mode::Normal
        } else {
            target
        };
        // Windows 的 toggle_fullscreen 异步执行。只在播放页原先持有焦点时，
        // 给退出全屏后的首次普通窗口绘制保留一次检查机会。
        self.windowed_focus = (self.mode == Mode::Fullscreen
            && next == Mode::Normal
            && self.focus.is_focused(window))
        .then_some(self.last_input);
        if self.mode == Mode::Fullscreen {
            window.toggle_fullscreen();
        }
        if self.mode == Mode::Mini || next == Mode::Mini {
            native::Placement::schedule(window, next == Mode::Mini, cx)?;
            self.comments.clear_screen();
        }
        if next == Mode::Fullscreen {
            window.toggle_fullscreen();
        }
        println!(
            "action={:?} active={}",
            if next == Mode::Normal {
                self.mode
            } else {
                next
            },
            next != Mode::Normal
        );
        self.end_slide(cx);
        self.mode = next;
        self.ui.drawer = None;
        self.ui.sidebar = false;
        self.ui.more = false;
        self.menu = false;
        self.clear_focus(cx);
        self.dragging = false;
        self.ui.slider = None;
        Ok(())
    }

    fn controls_visible(&self) -> bool {
        if self.gamepad.info.owns_controls() {
            return false;
        }
        self.menu
            || self.ui.more
            || self.ui.volume_open
            || self.ui.tracks.is_some()
            || self.keyboard_focus.is_some()
            || (!self.pointer.hidden()
                && (self.paused() || self.last_input.elapsed() < Duration::from_millis(2500)))
    }

    fn motion(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.pointer.cursor.restore(cx);
        if self.ui.volume_drag.is_some() {
            if event.dragging() {
                self.seek_volume(f32::from(event.position.x), window, cx);
            } else {
                self.ui.volume_drag = None;
            }
        }
        self.move_setting_slider(event, cx);
        if self.slide.is_some() {
            if event.dragging() {
                self.move_slide(event.position, window, cx);
            } else {
                self.end_slide(cx);
            }
        }
        let hidden = !self.controls_visible();
        self.pointer.motion(event.position);
        let reveal = hidden && !self.pointer.hidden();
        self.gamepad.info.desktop();
        self.last_input = Instant::now();
        let old = self.sidebar;
        if self.dragging && event.dragging() {
            self.resize_sidebar(event.position.x, window);
        } else {
            self.dragging = false;
        }
        // GPUI 自行处理悬停样式。已显示控制栏时，只更新隐藏期限，不为每条移动消息重画弹幕。
        if self.activity.motion(reveal, old != self.sidebar) {
            cx.notify();
        }
    }

    fn resize_sidebar(&mut self, x: gpui::Pixels, window: &Window) {
        let w = f32::from(window.viewport_size().width);
        self.sidebar = Layout::sidebar_width(w, w - f32::from(x) + SIDE_INSET / 2.);
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        #[cfg(feature = "client")]
        if let Some(station) = &self.station {
            println!(
                "station_closed session={} presented={}",
                station.serial,
                self.room_presented()
            );
        }
        if self.is_pattern && self.submitted == 0 && self.failure.borrow().is_none() {
            self.failure
                .replace(Some(anyhow!("窗口关闭前未成功提交测试画面")));
        }
        if self.failure.borrow().is_some() && self.reason == "user_close" {
            self.reason = "render_error";
        }
        self.awake.shutdown();
        self.sample(Some(self.reason));
        let _ = self.session.send(Command::Shutdown);
        let local = self.local.take().is_some() || self.live.is_some();
        self.events();
        self.renderer.take();
        println!(
            "end={} elapsed_ms={} {}={}",
            self.reason,
            self.first.elapsed().as_millis(),
            if local {
                "video_submits"
            } else {
                "pattern_submits"
            },
            self.submitted
        );
    }
}

impl Room {
    fn layout(&self, window: &Window) -> Layout {
        let size = window.viewport_size();
        Layout::for_window(
            size.width.into(),
            size.height.into(),
            window.scale_factor(),
            self.sidebar,
            self.mode,
            self.caption.is_some(),
        )
        .with_sidebar(self.ui.sidebar)
    }
}

impl Render for Room {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.windowed_focus.is_some() && !window.is_fullscreen() {
            self.check_windowed_focus(window, cx);
        }
        let start = Instant::now();
        // 在提交视频前采样，避免每帧不同的呈现和面板排版耗时叠加到滚动位移上。
        let overlay_at = self.session.position();
        if let Some(local) = &self.local {
            self.next_overlay = local.next_overlay(overlay_at, self.next_overlay);
        }
        let mut clock = perf::VideoClock::new(self.metrics.is_some().then_some(start));
        self.last_overlay = start;
        let cause = std::mem::take(&mut self.activity.pending);
        if window.is_window_hovered() {
            self.activity.hovered_renders += 1;
        }
        if self.visible != window.is_visible() {
            self.visible = window.is_visible();
            self.update_power();
        }
        let layout = self.layout(window);
        self.reconcile_controls(layout, cx);
        if let Err(e) = self.present(layout, window, cx, &mut clock) {
            clock.other();
            self.fail(e, window, cx);
        }
        self.watch_after_present(window, cx);
        let video_work = clock.finish();
        self.sync_panel(layout, cx);
        self.keyword_editing = self.panel.read(cx).editing(window);
        if self.metrics.is_some() {
            self.ui_layout = Some(layout);
            self.chat_numbers = self.panel.read(cx).number_state(window, cx);
        }
        let show = self.controls_visible();
        self.sync_video_cursor(show, layout, window, cx);
        self.painted_controls = self.capture_mode.is_none().then_some(show);
        if self.is_pattern && self.capture_mode.is_none() {
            self.trace_video_ui(show);
        }
        let capture = self.capture_mode.as_ref().map(|request| {
            request.validate(layout, self.session.generation(), self.can_capture());
            request.overlay
        });
        let draw_comments = self.enabled
            && !self.occluded()
            && capture != Some(false)
            && (self.live.is_none() || self.local.is_some())
            && !matches!(
                self.session.state(),
                State::Opening | State::Reconnecting | State::Failed
            );
        let video = div()
            .id("video")
            .when(
                self.live.is_some()
                    && matches!(
                        self.session.state(),
                        State::Opening | State::Reconnecting | State::Failed
                    ),
                |v| v.bg(gpui::rgb(OPENING_BG)),
            )
            .relative()
            .overflow_hidden()
            .w(px(layout.video_w))
            .h(px(layout.video_h))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::start_slide))
            .on_click(cx.listener(Self::video_click))
            .on_aux_click(cx.listener(Self::video_click))
            .child(self.comments.paint(
                layout,
                overlay_at,
                self.session.generation(),
                draw_comments,
                self.settings.for_mini(self.mode == Mode::Mini),
            ))
            .when(capture.is_none(), |v| v.children(self.shade.overlay()))
            .when(self.gamepad.info.shown() && capture.is_none(), |v| {
                v.child(self.gamepad_bar(layout, cx))
            })
            .when(capture.is_none(), |v| {
                v.child(self.frame_info(layout, cx).occlude())
            })
            .when(capture.is_none(), |v| {
                v.children(self.volume_hint())
                    .children(self.slide_tip())
                    .children(self.screenshot_tip())
            })
            .when(self.ui.volume_open && capture.is_none(), |v| {
                v.child(self.volume_popup(layout, cx))
            })
            .when(self.ui.more && capture.is_none(), |v| {
                v.child(self.more_popup(layout, cx))
            })
            .when_some(self.ui.tracks.filter(|_| capture.is_none()), |v, kind| {
                v.child(self.track_popup(layout, kind, cx))
            })
            .when(show && capture.is_none(), |v| {
                v.child(
                    self.controls(layout, cx)
                        .capture_any_mouse_down(cx.listener(|room, _, _, _| room.pointer.block()))
                        .on_aux_click(|_, _, cx| cx.stop_propagation()),
                )
            });
        let mut root = div().relative().size_full().overflow_hidden();
        if layout.top > 0.
            && let Some(caption) = &self.caption
        {
            let p = self.palette;
            let back = self.back.is_some().then(|| self.caption_back(cx));
            root = root.child(
                caption
                    .draw(window, p.text, p.dim, p.dark, p.high_contrast, back)
                    .bg(p.background),
            );
        }
        root.child(
            div()
                .absolute()
                .top(px(layout.top))
                .left_0()
                .w_full()
                .h(px(layout.height))
                .overflow_hidden()
                .font_family("Microsoft YaHei UI")
                .text_size(px(14.))
                .text_color(self.palette.text)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::key))
                .when(self.trace_embedded_input(), |v| {
                    v.on_key_up(cx.listener(Self::trace_key_up))
                })
                .capture_any_mouse_down(cx.listener(Self::mouse_navigation))
                .on_mouse_move(cx.listener(Self::motion))
                .on_mouse_exit(cx.listener(|room, _, _, cx| {
                    room.pointer.cursor.restore(cx);
                    room.activity.exits += 1;
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|room, _, window, cx| {
                        room.clear_focus(cx);
                        room.focus.focus(window, cx);
                        room.last_input = Instant::now();
                        cx.notify();
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|room, _, _, cx| {
                        room.end_slide(cx);
                        room.ui.volume_drag = None;
                        room.ui.slider = None;
                        room.dragging = false;
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|room, event: &gpui::MouseUpEvent, window, cx| {
                        if room.slide.is_some() {
                            room.move_slide(event.position, window, cx);
                            room.end_slide(cx);
                        }
                        if room.dragging {
                            room.resize_sidebar(event.position.x, window);
                            println!("action=Split width={:.0}", room.sidebar);
                            cx.notify();
                        }
                        room.ui.volume_drag = None;
                        room.ui.slider = None;
                        room.dragging = false;
                    }),
                )
                .child(video)
                .when(layout.commands, |root| {
                    root.child(self.command_bar(layout, cx))
                })
                .when(
                    layout.side > 0. && (!self.ui.sidebar || capture.is_none()),
                    |root| {
                        // 左侧 8 DIP 单独接收拖动，不能被互动栏的命中区域覆盖。
                        let root = if self.ui.sidebar {
                            root.child(self.sidebar_shield(layout, cx))
                        } else {
                            root.child(self.splitter(layout, cx))
                        };
                        root.child(
                            div()
                                .absolute()
                                .top_0()
                                .right_0()
                                .w(px(layout.side - SIDE_INSET))
                                .when(self.ui.sidebar, |el| {
                                    el.occlude()
                                        .w(px(layout.side))
                                        .pl(px(SIDE_INSET))
                                        .bg(self.palette.background)
                                })
                                .h_full()
                                .child(
                                    self.panel
                                        .clone()
                                        .cached(StyleRefinement::default().size_full()),
                                ),
                        )
                    },
                )
                .when(self.menu && capture.is_none(), |root| {
                    root.child(self.popup(layout, cx))
                })
                .when_some(
                    self.ui.drawer.as_ref().filter(|_| capture.is_none()),
                    |root, drawer| root.child(self.draw_drawer(drawer, layout, cx)),
                )
                .when(self.metrics.is_some() && window.is_visible(), |root| {
                    root.child(self.perf.finish(
                        start,
                        start.saturating_duration_since(self.first),
                        video_work,
                        cause,
                        self.comments.monitor(),
                    ))
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_chat_deadline_depends_on_generation_even_without_video() {
        let mut ui = controls::UiState::default();
        assert!(ui.chat_due(7));
        ui.chat_revision = Some((7, 9));
        ui.chat_at = Some(Instant::now());
        assert!(!ui.chat_due(7));
        assert!(ui.chat_due(8));
        ui.chat_at = Some(Instant::now() - Duration::from_millis(250));
        assert!(ui.chat_due(7));
    }

    #[test]
    fn caption_displaces_video_and_preserves_total_height() {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let normal = Layout::for_window(1030., 620., scale, 280., Mode::Normal, true);
            assert_eq!(
                normal.area(),
                [
                    0,
                    (32. * scale) as u32,
                    (750. * scale).round() as u32,
                    (540. * scale) as u32
                ]
            );
            assert_eq!(normal.height + normal.top, 620.);
            let mini = Layout::for_window(480., 302., scale, 280., Mode::Mini, true);
            assert_eq!((mini.top, mini.video_h, mini.side), (32., 270., 0.));
            let fill = Layout::for_window(1030., 620., scale, 280., Mode::Fill, true);
            assert_eq!((fill.top, fill.video_w, fill.video_h), (32., 1030., 588.));
            assert_eq!(fill.side, 0.);
            assert!(!fill.commands);
            for (mode, caption) in [(Mode::Fullscreen, true), (Mode::Fill, false)] {
                let full = Layout::for_window(1030., 620., scale, 280., mode, caption);
                assert_eq!((full.top, full.video_h, full.side), (0., 620., 0.));
            }
        }
    }

    #[test]
    fn viewport_dpi_and_collapse() {
        for scale in [1., 1.5, 1.75, 2.] {
            let l = Layout::new(1280., 720., scale, 280., true);
            assert_eq!(
                l.area(),
                [0, 0, (1000. * scale) as u32, (672. * scale) as u32]
            );
            assert_eq!(l.card_width(), 264.);
            assert_eq!(l.video_w + 2. * SIDE_INSET + l.card_width(), l.width);
        }
        assert_eq!(Layout::new(640., 480., 1., 280., true).side, 0.);
        assert_eq!(Layout::new(900., 600., 1., 82., true).side, 100.);
        assert_eq!(
            Layout::new(1024., 640., 1., 280., false).area(),
            [0, 0, 1024, 640]
        );
    }
}
