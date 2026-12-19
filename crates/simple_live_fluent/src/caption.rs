//! Windows 自绘标题栏和 macOS、Linux 工具栏。
#[cfg(windows)]
use super::{button_base, glyph};
use gpui::{AnyElement, Div, Image, ImageFormat, Rgba, SharedString, Window, div, prelude::*, px};
#[cfg(windows)]
use gpui::{WindowControlArea, img, rgb, rgba};
use std::sync::{Arc, OnceLock};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::resize_handles;

#[cfg(not(target_os = "linux"))]
pub fn resize_handles(_: &Window) -> impl Iterator<Item = Div> {
    std::iter::empty()
}

/// 系统窗口列表中的标题。应用内的工具栏仍可只显示当前页面名。
pub fn window_title(page: impl std::fmt::Display) -> String {
    format!("{page}  ·  {}", crate::APP_NAME)
}

#[cfg(windows)]
pub const HEIGHT: f32 = 32.;
#[cfg(not(windows))]
pub const HEIGHT: f32 = 46.;
#[cfg(target_os = "macos")]
pub const WINDOW_BUTTONS_WIDTH: f32 = 88.;

/// 窗口按钮始终交给 AppKit。系统按钮左上角与下方工具栏共用一套尺寸。
#[cfg(target_os = "macos")]
pub fn titlebar(title: &'static str) -> gpui::TitlebarOptions {
    gpui::TitlebarOptions {
        title: Some(title.into()),
        appears_transparent: true,
        traffic_light_position: Some(gpui::point(px(16.), px((HEIGHT - 14.) / 2.))),
    }
}

/// 优先使用系统装饰，尊重桌面环境的标题栏和窗口按钮布局。
#[cfg(target_os = "linux")]
pub fn titlebar(title: &'static str) -> gpui::TitlebarOptions {
    gpui::TitlebarOptions {
        title: Some(title.into()),
        ..Default::default()
    }
}

#[cfg(not(windows))]
pub fn toolbar(
    window: &Window,
    text: Rgba,
    dim: Rgba,
    title: impl Into<SharedString>,
    leading: Option<AnyElement>,
    trailing: Option<AnyElement>,
) -> Div {
    #[cfg(target_os = "macos")]
    let inset = if window.is_fullscreen() {
        10.
    } else {
        WINDOW_BUTTONS_WIDTH
    };
    #[cfg(target_os = "linux")]
    let inset = 10.;
    let foreground = if window.is_window_active() { text } else { dim };
    let drag = || {
        let area = div();
        #[cfg(target_os = "linux")]
        let area = area.on_mouse_down(gpui::MouseButton::Right, |e, w, cx| {
            if !w.is_fullscreen() && w.window_controls().window_menu {
                w.show_window_menu(e.position);
                cx.stop_propagation();
            }
        });
        area.h_full()
            .on_mouse_down(gpui::MouseButton::Left, |e, w, cx| {
                if !w.is_fullscreen() {
                    if e.click_count == 2 {
                        #[cfg(target_os = "macos")]
                        w.titlebar_double_click();
                        #[cfg(target_os = "linux")]
                        if w.is_resizable() && w.window_controls().maximize {
                            w.zoom_window();
                        }
                    } else if e.click_count == 1 {
                        w.start_window_move();
                    }
                }
                cx.stop_propagation();
            })
    };
    let bar = div()
        .w_full()
        .h(px(HEIGHT))
        .flex_none()
        .flex()
        .items_center()
        .font_family(crate::UI_FONT)
        .text_size(px(14.))
        .text_color(foreground)
        .child(drag().flex_none().w(px(inset)))
        .when_some(leading, |bar, element| bar.child(element))
        .child(
            drag()
                .flex_1()
                .flex()
                .items_center()
                .min_w_0()
                .px(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title.into()),
                ),
        )
        .when_some(trailing, |bar, element| bar.child(element));
    #[cfg(target_os = "linux")]
    let bar = bar.children(linux::window_buttons(window, foreground));
    bar.child(drag().flex_none().w(px(14.)))
}

pub struct Caption {
    title: SharedString,
    #[cfg(windows)]
    logo: Arc<Image>,
}

/// 标题栏和播放器共享一份小尺寸图标，避免每个播放窗口解码完整母版。
pub fn app_icon() -> Arc<Image> {
    static LOGO: OnceLock<Arc<Image>> = OnceLock::new();
    LOGO.get_or_init(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("simple_live_desktop.png").to_vec(),
        ))
    })
    .clone()
}

impl Caption {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self::with_logo(title, app_icon())
    }

    pub fn with_logo(title: impl Into<SharedString>, logo: Arc<Image>) -> Self {
        #[cfg(not(windows))]
        let _ = logo;
        Self {
            title: title.into(),
            #[cfg(windows)]
            logo,
        }
    }

    #[cfg(not(windows))]
    pub fn heading(&self) -> SharedString {
        self.title.clone()
    }

    #[cfg(windows)]
    pub fn draw(
        &self,
        window: &Window,
        text: Rgba,
        dim: Rgba,
        dark: bool,
        contrast: bool,
        back: Option<AnyElement>,
    ) -> Div {
        let zoomed = window.is_maximized();
        let hover = if dark {
            rgba(0xffffff15)
        } else {
            rgba(0x0000000f)
        };
        let pressed = if dark {
            rgba(0xffffff0a)
        } else {
            rgba(0x00000009)
        };
        let part = |area, name, icon| {
            let close = matches!(area, WindowControlArea::Close) && !contrast;
            button_base(name, name)
                .hover(move |s| {
                    if contrast {
                        s.border_1().border_color(text)
                    } else if close {
                        s.bg(rgb(0xc42b1c)).text_color(rgb(0xffffff))
                    } else {
                        s.bg(hover)
                    }
                })
                .active(move |s| {
                    if close {
                        s.bg(rgb(0xa8261a)).text_color(rgb(0xffffff))
                    } else {
                        s.bg(pressed)
                    }
                })
                .window_control_area(area)
                .cursor_default()
                .rounded_none()
                .w(px(46.))
                .h_full()
                .px_0()
                .child(glyph(icon, 10.))
        };
        div()
            .w_full()
            .h(px(HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .font_family(crate::UI_FONT)
            .text_size(px(12.))
            .text_color(if window.is_window_active() || contrast {
                text
            } else {
                dim
            })
            .when_some(back, |bar, b| {
                bar.child(div().ml(px(8.)).flex_none().child(b))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .px(px(12.))
                    .gap(px(12.))
                    .child(img(self.logo.clone()).size(px(20.)).flex_none())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(self.title.clone()),
                    ),
            )
            .child(part(WindowControlArea::Min, "最小化", "\u{e921}"))
            .child(if zoomed {
                part(WindowControlArea::Max, "向下还原", "\u{e923}")
            } else {
                part(WindowControlArea::Max, "最大化", "\u{e922}")
            })
            .child(part(WindowControlArea::Close, "关闭", "\u{e8bb}"))
    }
}
