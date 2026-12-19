//! 只保存离线合成场景，联网检查只读播放器布局状态，不读取直播画面或桌面。
use super::*;
use actions::Action;
use std::time::Duration;

// GPUI 截图不含系统按钮。独立播放时主窗口也可见，按当前视图的标题匹配本进程窗口。
fn check_titlebar(
    scene: &str,
    player_window: &Window,
    mini: bool,
) -> anyhow::Result<impl PartialEq + use<>> {
    use anyhow::{Context as _, ensure};
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSApplication, NSWindowButton, NSWindowStyleMask, NSWindowTitleVisibility,
    };
    use simple_live_fluent::caption::{HEIGHT, WINDOW_BUTTONS_WIDTH};
    let app = NSApplication::sharedApplication(MainThreadMarker::new().context("需要主线程")?);
    let windows = app.windows();
    let title = player_window.window_title();
    let window = (0..windows.count())
        .map(|i| windows.objectAtIndex(i))
        .find(|w| {
            w.isVisible()
                && w.styleMask()
                    .contains(NSWindowStyleMask::FullSizeContentView)
                && w.title().to_string() == title
        })
        .context("没有可见的全尺寸内容窗口")?;
    ensure!(
        window.titlebarAppearsTransparent()
            && window.titleVisibility() == NSWindowTitleVisibility::Hidden,
        "标题栏未与内容区合并"
    );
    let view = window.contentView().context("窗口无内容视图")?;
    let bounds = view.bounds();
    let mut right = 0.;
    for (name, kind) in [
        ("close", NSWindowButton::CloseButton),
        ("minimize", NSWindowButton::MiniaturizeButton),
        ("zoom", NSWindowButton::ZoomButton),
    ] {
        let button = window
            .standardWindowButton(kind)
            .with_context(|| format!("缺少 {name} 按钮"))?;
        if mini || scene == "window-idle" {
            ensure!(button.isHiddenOrHasHiddenAncestor(), "{name} 按钮仍然显示");
            continue;
        }
        let visible = button.visibleRect().size;
        ensure!(
            button.isEnabled()
                && !button.isHiddenOrHasHiddenAncestor()
                && button.alphaValue() > 0.
                && visible.width > 0.
                && visible.height > 0.,
            "{name} 按钮不可见或不可用 enabled={} hidden={} alpha={} size={visible:?} frame={:?} level={}",
            button.isEnabled(),
            button.isHiddenOrHasHiddenAncestor(),
            button.alphaValue(),
            window.frame(),
            window.level()
        );
        // 按钮与 GPUI 视图分属不同层级，统一换算成内容区左上角为原点的逻辑点。
        let rect = button.convertRect_toView(button.bounds(), Some(&view));
        let x = rect.origin.x - bounds.origin.x;
        let y = if view.isFlipped() {
            rect.origin.y - bounds.origin.y
        } else {
            bounds.origin.y + bounds.size.height - rect.origin.y - rect.size.height
        };
        let (width, height) = (rect.size.width, rect.size.height);
        println!("titlebar={scene} {name} x={x} y={y} w={width} h={height}");
        ensure!(
            x >= right
                && x + width <= f64::from(WINDOW_BUTTONS_WIDTH)
                && y >= 0.
                && y + height <= f64::from(HEIGHT),
            "{name} 超出标题栏预留区或与前一个按钮重叠"
        );
        right = x + width;
    }
    if mini {
        ensure!(
            window.level() == objc2_app_kit::NSFloatingWindowLevel,
            "小窗未置顶"
        );
        ensure!(
            bounds.size.width <= 448. && bounds.size.height <= 456.,
            "小窗未正确缩放"
        );
    }
    Ok((window.frame(), window.contentMinSize(), window.level()))
}

pub(super) fn start(dir: PathBuf, w: &Window, cx: &Context<Home>) {
    run(Some(dir), w, cx);
}

pub(super) fn check_live(w: &Window, cx: &Context<Home>) {
    if std::env::var("SIMPLE_LIVE_DESKTOP_CHECK_LIVE_LAYOUT").as_deref() == Ok("1") {
        run(None, w, cx);
    }
}

fn run(dir: Option<PathBuf>, w: &Window, cx: &Context<Home>) {
    let live = dir.is_none();
    let video = live || std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_VIDEO").is_some();
    let fullscreen = live
        || (video && std::env::var("SIMPLE_LIVE_DESKTOP_CHECK_FULLSCREEN").as_deref() == Ok("1"));
    let original = w.viewport_size();
    cx.spawn_in(w, async move |this, cx| {
        let mut original_window = None;
        for (name, action) in [
            ("home", Some(Action::Search)),
            ("search", Some(Action::Menu)),
            ("sidebar", Some(Action::Menu)),
            ("dark", Some(Action::Page(Page::Settings))),
            ("settings", Some(Action::Page(Page::Home))),
            ("narrow", None),
            ("catalog", video.then_some(Action::Open(0))),
            ("video", None),
            ("window-fill", None),
            ("window-idle", None),
            ("fullscreen-controls", None),
            ("fullscreen", None),
            ("window-return", None),
            ("restored", None),
            ("info", None),
            ("mini", None),
            ("mini-controls", None),
            ("mini-info", None),
            ("mini-idle", None),
            ("mini-fullscreen", None),
            ("fullscreen-mini", None),
            ("mini-fill", None),
            ("mini-return", None),
            ("fill-restored", None),
            ("mini-restored", None),
        ]
        .into_iter()
        .skip_while(|(name, _)| live && *name != "video")
        {
            let native = matches!(
                name,
                "fullscreen-controls" | "fullscreen" | "mini-fullscreen"
            );
            if !fullscreen && (native || matches!(name, "window-return" | "fullscreen-mini")) {
                continue;
            }
            let delay = match name {
                "video" if live => 3500,
                "info" | "mini-info" => 1250,
                "mini-fullscreen" | "fullscreen-mini" => 1700,
                "window-fill" | "restored" | "mini" | "mini-fill" | "mini-return"
                | "mini-restored" => 600,
                "mini-idle" | "mini-controls" | "fill-restored" => 300,
                "fullscreen-controls" | "window-return" => 1400,
                "window-idle" | "fullscreen" => 2800, // 等待播放控件自动隐藏。
                _ => 900,
            };
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            let hover = match name {
                "mini" | "mini-idle" | "fullscreen-mini" | "mini-return" => Some(false),
                "mini-controls" | "mini-info" => Some(true),
                _ => None,
            };
            if let Some(inside) = hover {
                let injected = this.update_in(cx, |h, _, cx| {
                    let view = h
                        .player
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("未进入播放器"))?;
                    player_ui::set_mini_pointer(view, cx, inside)
                });
                if let Err(err) = injected.and_then(|result| result) {
                    eprintln!("scene_failed={name} {err:#}");
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
            }
            let capture = this.update_in(cx, |h, w, cx| {
                anyhow::ensure!(w.is_fullscreen() == native, "系统全屏状态不符");
                let fill = matches!(
                    name,
                    "window-fill" | "window-idle" | "window-return" | "mini-fill" | "fill-restored"
                );
                if fill || name == "restored" {
                    anyhow::ensure!(w.viewport_size() == original, "窗口全屏改变了窗口尺寸");
                }
                if name == "narrow" {
                    anyhow::ensure!(w.viewport_size().width <= px(500.), "未缩小窗口");
                }
                if !w.is_fullscreen() {
                    let geometry = check_titlebar(name, w, hover.is_some())?;
                    if name == "video" {
                        original_window = Some(geometry);
                    } else if original_window.is_some() && hover.is_none() {
                        anyhow::ensure!(
                            original_window.as_ref() == Some(&geometry),
                            "窗口位置、尺寸、最小尺寸或层级未恢复"
                        );
                    }
                }
                if original_window.is_some() {
                    let view = h
                        .player
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("未进入播放器"))?;
                    player_ui::check_video_layout(
                        view,
                        cx,
                        fill,
                        native,
                        hover,
                        matches!(name, "info" | "mini-info"),
                    )?;
                }
                let pixels = if live {
                    None
                } else {
                    Some(w.render_to_image()?)
                };
                if let Some(action) = action {
                    h.handle(action, w, cx);
                }
                // 仅修改临时场景。搜索框、展开的侧栏和深色外观分别读回。
                match name {
                    "home" => h.input.replace_value(APP_NAME),
                    "search" => h.input.replace_value(""),
                    "sidebar" => h.prefs.theme = Theme::Dark,
                    "dark" => h.prefs.theme = Theme::Light,
                    "settings" => w.resize(size(px(480.), px(450.))),
                    "narrow" => w.resize(original),
                    "video" => w.dispatch_action(Box::new(player_ui::ToggleWindowFill), cx),
                    "restored" => w.dispatch_action(Box::new(player_ui::ToggleInfo), cx),
                    "info" | "mini-fullscreen" | "mini-fill" => {
                        w.dispatch_action(Box::new(player_ui::ToggleMini), cx)
                    }
                    "mini-controls" | "mini-info" | "mini-return" => {
                        let key = match name {
                            "mini-controls" => "i",
                            "mini-info" => "escape",
                            _ => "t",
                        };
                        let stroke = gpui::Keystroke::parse(key)?;
                        w.defer(cx, move |w, cx| {
                            w.dispatch_keystroke(stroke, cx);
                        });
                    }
                    "mini-idle" if fullscreen => {
                        w.dispatch_action(Box::new(player_ui::FullScreen), cx)
                    }
                    "mini-idle" | "fullscreen-mini" => {
                        w.dispatch_action(Box::new(player_ui::ToggleWindowFill), cx)
                    }
                    "window-idle" if fullscreen => w.toggle_fullscreen(),
                    "window-idle" | "fullscreen" | "window-return" | "fill-restored" => {
                        w.dispatch_action(Box::new(player_ui::GoBack), cx)
                    }
                    _ => {}
                }
                cx.notify();
                anyhow::Ok(pixels)
            });
            let pixels = match capture.and_then(|result| result) {
                Ok(pixels) => pixels,
                Err(err) => {
                    eprintln!("scene_failed={name} {err:#}");
                    break;
                }
            };
            if let (Some(dir), Some(pixels)) = (&dir, pixels) {
                let path = dir.join(format!("{name}.png"));
                let save = cx
                    .background_executor()
                    .spawn(async move {
                        let mut file = std::fs::File::create_new(path)?;
                        pixels.write_to(&mut file, image::ImageFormat::Png)?;
                        anyhow::Ok(())
                    })
                    .await;
                if save.is_err() {
                    eprintln!("scene_failed={name}");
                    break;
                }
            }
            println!("scene_ready={name}");
            if name == "catalog" && !video {
                break;
            }
        }
        let _ = this.update_in(cx, |_, w, _| w.remove_window());
    })
    .detach();
}
