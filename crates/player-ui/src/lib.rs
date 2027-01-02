pub mod cli;
#[cfg(any(
    windows,
    all(feature = "client", any(target_os = "macos", target_os = "linux"))
))]
mod emotes;
#[cfg(all(
    feature = "client",
    any(windows, target_os = "macos", target_os = "linux")
))]
pub use emotes::chat_row_with_emotes;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod palette;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod playback;
#[cfg(all(
    any(windows, target_os = "macos", target_os = "linux"),
    feature = "client"
))]
mod station;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use palette::Palette;
#[cfg(target_os = "linux")]
pub use playback::CloseWindow;
#[cfg(all(target_os = "macos", feature = "client"))]
pub use playback::{FindRoom, GoBack, ShowPreferences};
#[cfg(all(target_os = "macos", feature = "ui-checks"))]
pub use playback::{
    FullScreen, ToggleInfo, ToggleMini, ToggleWindowFill, check_video_layout, set_mini_pointer,
};
#[cfg(all(any(target_os = "macos", target_os = "linux"), feature = "client"))]
pub use playback::{PlayerHost, PreparedStation, opening_surface};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use playback::{headless, run};
#[cfg(all(any(target_os = "macos", target_os = "linux"), feature = "client"))]
pub use station::{FavoritesProvider, Station, SwitchRoomCallback, SwitchRoomItem};
#[cfg(windows)]
mod decoder;
#[cfg(windows)]
mod room;
#[cfg(all(
    any(windows, target_os = "macos", target_os = "linux"),
    test,
    feature = "client"
))]
mod station_probe;

#[cfg(windows)]
pub use decoder::headless;
#[cfg(windows)]
pub use room::{Palette, run};

#[cfg(windows)]
struct GlyphSource(std::sync::Arc<dyn gpui::PlatformTextSystem>);
#[cfg(windows)]
impl gpui::Global for GlyphSource {}

/// 两个宿主共用平台实例的字体表，避免使用另一张字体表解释 GPUI 的 FontId。
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub fn run_application(start: impl FnOnce(&mut gpui::App) + 'static) {
    let platform = gpui_platform::current_platform(false);
    #[cfg(windows)]
    let source = GlyphSource(platform.text_system());
    gpui::Application::with_platform(platform)
        .with_quit_mode(gpui::QuitMode::LastWindowClosed)
        .run(move |cx| {
            #[cfg(windows)]
            cx.set_global(source);
            #[cfg(target_os = "macos")]
            playback::install_menu(cx);
            #[cfg(target_os = "linux")]
            cx.bind_keys([gpui::KeyBinding::new("ctrl-w", CloseWindow, None)]);
            start(cx);
        });
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub fn output(path: &std::path::Path) -> anyhow::Result<std::io::BufWriter<std::fs::File>> {
    use anyhow::Context;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // 即使输出指向源文件的硬链接也不能截断输入。
    let file = std::fs::File::create_new(path).context("无法新建输出，请使用尚不存在的文件名")?;
    Ok(std::io::BufWriter::new(file))
}

#[cfg(all(windows, feature = "client"))]
pub use room::client::{PlayerHost, PreparedStation, Station};
#[cfg(all(windows, feature = "client"))]
pub use room::gamepad::{Button as GamepadButton, watch_gamepad};
#[cfg(all(windows, feature = "client"))]
pub use room::opening_surface;
#[cfg(all(windows, feature = "client"))]
pub use station::{FavoritesProvider, SwitchRoomCallback, SwitchRoomItem};
