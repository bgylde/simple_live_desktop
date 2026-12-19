//! GPUI 在 macOS 上用系统字体及 Core Text 的中文回退，不依赖 Windows 字体文件。
use gpui::{Div, canvas, div, prelude::*, px};
#[cfg(target_os = "macos")]
use gpui::{Rgba, rgb};

#[cfg(target_os = "macos")]
pub const UI_FONT: &str = ".SystemUIFont";

#[cfg(target_os = "macos")]
pub fn reduced_motion() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

#[cfg(target_os = "macos")]
pub fn accent(dark: bool) -> Rgba {
    // 播放器按帧渲染，避免每帧都让 AppKit 解析动态色。
    use std::{
        cell::Cell,
        time::{Duration, Instant},
    };
    thread_local! {
        static ACCENT: Cell<Option<(Instant,bool,Rgba)>> = const { Cell::new(None) };
    }
    ACCENT.with(|cache| {
        if let Some((time, night, color)) = cache.get()
            && night == dark
            && time.elapsed() < Duration::from_secs(1)
        {
            return color;
        }
        let color = system_accent().unwrap_or_else(|| rgb(if dark { 0x64bcff } else { 0x0066cc }));
        cache.set(Some((Instant::now(), dark, color)));
        color
    })
}

#[cfg(target_os = "macos")]
fn system_accent() -> Option<Rgba> {
    use objc2_app_kit::{NSColor, NSColorSpace};
    let color =
        NSColor::controlAccentColor().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
    let channel = |value: f64| value.clamp(0., 1.) as f32;
    Some(Rgba {
        r: channel(color.redComponent()),
        g: channel(color.greenComponent()),
        b: channel(color.blueComponent()),
        a: 1.,
    })
}

/// 调用端按 Segoe Fluent 的私用区码点指定动作。只把它用作图集键，
/// 由 GPUI 按窗口缩放渲染矢量图标，颜色跟随父控件的悬停、选中和高对比度状态。
pub fn glyph(code: &'static str, size: f32) -> Div {
    let data = icon(code);
    let image = canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let color = window.text_style().color;
            let _ = window.paint_svg(
                bounds,
                code.into(),
                Some(data),
                Default::default(),
                color,
                cx,
            );
        },
    );
    div().flex_none().size(px(size)).child(image.size_full())
}

macro_rules! path {
    ($d:literal) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d=""#,
            $d,
            r#""/></svg>"#
        )
        .as_bytes()
    };
}

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Star,
    StarFilled,
    Link,
    Copy,
    More,
    Sidebar,
    Chat,
    Danmaku,
    DanmakuOff,
    Adjust,
    ChevronDown,
    Check,
    Close,
    Settings,
    External,
    Retry,
    Pin,
    Info,
    Play,
    Pause,
    Mini,
    ExitMini,
    FillWindow,
    ExitFillWindow,
    Fullscreen,
    Restore,
    Speaker,
    Muted,
    Back,
    Search,
    Trash,
}

#[cfg(target_os = "macos")]
impl Icon {
    pub fn glyph(self, size: f32) -> Div {
        let code = match self {
            Self::Star => "star",
            Self::StarFilled => "star-on",
            Self::Link => "link",
            Self::Copy => "\u{e8c8}",
            Self::More => "\u{e712}",
            Self::Sidebar => "sidebar",
            Self::Chat => "chat",
            Self::Danmaku => "danmaku",
            Self::DanmakuOff => "danmaku-off",
            Self::Adjust => "\u{e115}",
            Self::ChevronDown => "\u{e70d}",
            Self::Check => "check",
            Self::Close => "\u{e711}",
            Self::Settings => "settings",
            Self::External => "external",
            Self::Retry => "\u{e72c}",
            Self::Pin => "pin",
            Self::Info => "\u{e783}",
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Mini => "mini",
            Self::ExitMini => "exit-mini",
            Self::FillWindow => "fill-window",
            Self::ExitFillWindow => "exit-fill-window",
            Self::Fullscreen => "full",
            Self::Restore => "restore",
            Self::Speaker => "speaker",
            Self::Muted => "muted",
            Self::Back => "back",
            Self::Search => "\u{e721}",
            Self::Trash => "\u{e74d}",
        };
        glyph(code, size)
    }
}

fn icon(code: &str) -> &'static [u8] {
    match code {
        "star" => path!("M12 2L15 8.6L22.4 9.5L17 14.5L18.3 22L12 18.3L5.7 22L7 14.5L1.6 9.5L9 8.6Z"),
        "star-on" => br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 1L15.3 8L23 9L17.5 14.5L19 22.5L12 18.5L5 22.5L6.5 14.5L1 9L8.7 8Z"/></svg>"#,
        "link" => path!("M9 15L15 9M11 6L13 4A5 5 0 0 1 20 11L17 14M13 18L11 20A5 5 0 0 1 4 13L7 10"),
        "sidebar" => path!("M5 4H19Q22 4 22 7V17Q22 20 19 20H5Q2 20 2 17V7Q2 4 5 4ZM9 4V20M5 8H6M5 12H6"),
        "chat" => path!("M6 4H18Q22 4 22 8V14Q22 18 18 18H10L5 22V18Q2 18 2 14V8Q2 4 6 4ZM7 9H17M7 13H13"),
        "danmaku" => path!("M5 4H19Q22 4 22 7V17Q22 20 19 20H5Q2 20 2 17V7Q2 4 5 4ZM6 9H10M14 9H18M6 14H15"),
        "danmaku-off" => path!("M3 2L21 22M8 4H19Q22 4 22 7V17M16 20H5Q2 20 2 17V7M14 9H18M6 14H9"),
        "check" => path!("M4 12L10 18L21 6"),
        "settings" => path!("M10 2H14L15 5L18 6L21 6L22 10L20 12L21 15L19 19L16 18L14 22H10L8 18L5 19L3 15L4 12L2 10L3 6L6 6L9 5ZM16 12A4 4 0 1 1 8 12A4 4 0 1 1 16 12"),
        "external" => path!("M9 4H4V20H20V15M13 3H21V11M21 3L10 14"),
        "pin" => path!("M9 3H19L17 11L20 16H4L7 11ZM12 16V22"),
        "play" => br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M6 4Q6 2 8 3L21 11Q22 12 21 13L8 21Q6 22 6 20Z"/></svg>"#,
        "pause" => br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="5" y="3" rx="1.3" width="5" height="18"/><rect x="14" y="3" rx="1.3" width="5" height="18"/></svg>"#,
        "mini" => path!("M8 20H4Q2 20 2 18V6Q2 4 4 4H20Q22 4 22 6V9M12 12H22V20H12ZM6 8L10 12M6 12H10V8"),
        "exit-mini" => path!("M8 20H4Q2 20 2 18V6Q2 4 4 4H20Q22 4 22 6V9M12 12H22V20H12ZM10 12L6 8M6 12V8H10"),
        "fill-window" => path!("M4 4H20Q22 4 22 6V18Q22 20 20 20H4Q2 20 2 18V6Q2 4 4 4ZM2 8H22M11 16L17 11M13 11H17V15"),
        "exit-fill-window" => path!("M4 4H20Q22 4 22 6V18Q22 20 20 20H4Q2 20 2 18V6Q2 4 4 4ZM2 8H22M17 11L11 16M11 12V16H15"),
        "full" => path!("M3 9V3H9M15 3H21V9M21 15V21H15M9 21H3V15"),
        "restore" => path!("M3 9H9V3M15 3V9H21M21 15H15V21M9 21V15H3"),
        "speaker" => path!("M2 9H6L12 4V20L6 15H2ZM16 9Q19 12 16 15M19 5Q25 12 19 19"),
        "muted" => path!("M2 9H6L12 4V20L6 15H2ZM16 9L22 15M16 15L22 9"),
        "back" => path!("M15 4L7 12L15 20"),
        // 导航和搜索
        "\u{e700}" => path!("M3 5H21M3 12H21M3 19H21"),
        "\u{e721}" => path!("M17 10A7 7 0 1 1 3 10A7 7 0 1 1 17 10M15 15L21 21"),
        "\u{e10f}" => path!("M2 11L12 2L22 11M5 9V21H10V15H14V21H19V9"),
        "\u{e74c}" => path!("M3 3H10V10H3ZM14 3H21V10H14ZM3 14H10V21H3ZM14 14H21V21H14Z"),
        "\u{eb51}" => path!("M12 21L4 13C-3 5 7 0 12 7C17 0 27 5 20 13Z"),
        "\u{e121}" => path!("M3 10A9 9 0 1 1 4 16M2 5V10H7M12 7V12L16 14"),
        "\u{ea6c}" => {
            path!("M3 9Q5 3 12 3Q18 3 21 9M21 4V9H16M21 15Q19 21 12 21Q6 21 3 15M3 20V15H8")
        }
        "\u{e115}" | "\u{e713}" => path!(
            "M3 7H7M13 7H21M3 17H11M17 17H21M13 7A3 3 0 1 1 7 7A3 3 0 1 1 13 7M17 17A3 3 0 1 1 11 17A3 3 0 1 1 17 17"
        ),
        "\u{e72b}" => path!("M10 4L2 12L10 20M2 12H22"),
        "\u{e711}" | "\u{e8bb}" => path!("M5 5L19 19M5 19L19 5"),
        "\u{e72c}" => path!("M21 10A9 9 0 1 0 20 16M21 4V10H15"),
        // 关注、历史、编辑和同步
        "\u{e74d}" => path!("M3 6H21M9 6V3H15V6M5 6L6 21H18L19 6M10 10V17M14 10V17"),
        "\u{e710}" => path!("M3 12H21M12 3V21"),
        "\u{e70d}" => path!("M4 8L12 16L20 8"),
        "\u{e70e}" => path!("M4 16L12 8L20 16"),
        "\u{e71c}" => path!("M2 4H22L14 13V19L10 21V13Z"),
        "\u{e71a}" => path!("M5 5H19V19H5Z"),
        "\u{e8b1}" => path!("M3 5H4M3 12H4M3 19H4M9 5H21M9 12H21M9 19H21"),
        "\u{e783}" => path!("M22 12A10 10 0 1 1 2 12A10 10 0 1 1 22 12M12 11V17M12 7V7.5"),
        "\u{e836}" => path!("M22 12A10 10 0 1 1 2 12A10 10 0 1 1 22 12M7 12H17M12 7V17"),
        "\u{ea18}" => path!("M22 12A10 10 0 1 1 2 12A10 10 0 1 1 22 12M5 5L19 19"),
        "\u{e8c8}" => path!("M8 8H21V21H8ZM16 5V3H3V16H5"),
        "\u{ed14}" => {
            path!("M3 3H10V10H3ZM14 3H21V10H14ZM3 14H10V21H3ZM14 14H17V17H21V21M14 20V21")
        }
        "\u{f71d}" => path!("M8 3H3V21H8M9 12H22M16 6L22 12L16 18"),
        "\u{e712}" => path!("M4 12H5M11.5 12H12.5M19 12H20"),
        _ => path!("M5 5H19V19H5ZM8 12H16"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_icons_have_visible_strokes() {
        let renderer = gpui::SvgRenderer::new(std::sync::Arc::new(()));
        for code in [
            "\u{e700}",
            "\u{e721}",
            "\u{e10f}",
            "\u{e74c}",
            "\u{eb51}",
            "\u{e121}",
            "\u{ea6c}",
            "\u{e115}",
            "\u{e72b}",
            "\u{e711}",
            "\u{e72c}",
            "\u{e74d}",
            "\u{e710}",
            "\u{e70d}",
            "\u{e70e}",
            "\u{e71c}",
            "\u{e71a}",
            "\u{e8b1}",
            "\u{e783}",
            "\u{e836}",
            "\u{ea18}",
            "\u{e8c8}",
            "\u{ed14}",
            "\u{f71d}",
            "\u{e712}",
            "star",
            "star-on",
            "link",
            "sidebar",
            "chat",
            "danmaku",
            "danmaku-off",
            "check",
            "settings",
            "external",
            "pin",
            "play",
            "pause",
            "mini",
            "exit-mini",
            "fill-window",
            "exit-fill-window",
            "full",
            "restore",
            "speaker",
            "muted",
            "back",
        ] {
            let _ = glyph(code, 16.);
            let data = icon(code);
            assert_ne!(data, icon(""), "缺少图标 {code:?}");
            let image = renderer.render_single_frame(data, 1.).unwrap();
            let (pixels, _) = image.as_bytes(0).unwrap().as_chunks::<4>();
            assert!(pixels.iter().any(|p| p[3] > 0));
        }
    }
}
