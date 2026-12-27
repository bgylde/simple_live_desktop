//! Fluent controls shared by the GPUI shell and the video overlay.
#![cfg(any(windows, target_os = "macos", target_os = "linux"))]

pub mod backdrop;
pub mod caption;
mod icons;
#[cfg(target_os = "macos")]
mod macos;
pub mod number_box;
pub mod text_field;

/// 仅用于界面。包名、数据目录和系统凭据沿用各自的稳定标识。
pub const APP_NAME: &str = "Simple Live";

use gpui::{
    Animation, AnimationExt, Context, Div, ElementId, Render, Rgba, Role, Stateful, Window, div,
    prelude::*, px, rgb,
};
#[cfg(not(windows))]
pub use icons::{Icon, glyph};
#[cfg(target_os = "macos")]
pub use macos::{accent, reduced_motion};
#[cfg(windows)]
use std::sync::OnceLock;
#[cfg(windows)]
use windows::UI::ViewManagement::{UIColorType, UISettings};

#[cfg(windows)]
pub const UI_FONT: &str = "Microsoft YaHei UI";
/// 使用 GPUI 平台字体和系统安装的中文回退字体。
#[cfg(not(windows))]
pub const UI_FONT: &str = ".SystemUIFont";

#[cfg(target_os = "linux")]
pub fn reduced_motion() -> bool {
    // GPUI 的 Linux 后端未提供系统动画偏好，沿用 GPUI 默认值。
    false
}

#[cfg(target_os = "linux")]
pub fn accent(dark: bool) -> Rgba {
    rgb(if dark { 0x60cdff } else { 0x005fb8 })
}

/// 只在建窗和激活时读取，供 GPUI 动画与列表手势共用。
#[cfg(windows)]
pub fn reduced_motion() -> bool {
    UISettings::new()
        .and_then(|s| s.AnimationsEnabled())
        .is_ok_and(|enabled| !enabled)
}

/// Resolve both system accent resources once, outside the frame loop.
#[cfg(windows)]
pub fn accent(dark: bool) -> Rgba {
    static COLORS: OnceLock<[Rgba; 2]> = OnceLock::new();
    COLORS.get_or_init(|| {
        let settings = UISettings::new().ok();
        let color = |kind, fallback| {
            settings
                .as_ref()
                .and_then(|s| s.GetColorValue(kind).ok())
                .map(|c| rgb(u32::from_be_bytes([0, c.R, c.G, c.B])))
                .unwrap_or_else(|| rgb(fallback))
        };
        [
            color(UIColorType::AccentDark1, 0x005fb8),
            color(UIColorType::AccentLight2, 0x60cdff),
        ]
    })[usize::from(dark)]
}

#[cfg(windows)]
fn has_segoe_fluent_icons() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        use windows::{
            Win32::Graphics::DirectWrite::{
                DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory,
                IDWriteFontCollection,
            },
            core::{BOOL, w},
        };
        // SAFETY: DirectWrite 共享工厂与系统字体集合为只读查询，COM 引用在作用域内释放。
        unsafe {
            let Ok(factory) = DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)
            else {
                return false;
            };
            let mut collection: Option<IDWriteFontCollection> = None;
            if factory
                .GetSystemFontCollection(&mut collection, false)
                .is_err()
            {
                return false;
            }
            let Some(collection) = collection else {
                return false;
            };
            let mut index = 0u32;
            let mut exists = BOOL(0);
            collection
                .FindFamilyName(w!("Segoe Fluent Icons"), &mut index, &mut exists)
                .is_ok()
                && exists.as_bool()
        }
    })
}

#[cfg(windows)]
pub fn glyph(code: &'static str, size: f32) -> Div {
    if has_segoe_fluent_icons() {
        div()
            .flex_none()
            .font_family("Segoe Fluent Icons")
            .text_size(px(size))
            .line_height(px(size + 2.))
            .child(code)
    } else {
        icons::glyph(code, size)
    }
}

pub struct Tip(pub &'static str);
impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        tip_body().child(self.0)
    }
}

/// 虚拟列表复用已经分配的标签，仅在悬停时创建提示视图。
pub struct LabelTip(pub gpui::SharedString);

impl Render for LabelTip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let width = (f32::from(window.viewport_size().width) - 24.).clamp(96., 392.);
        tip_body()
            .max_w(px(width))
            .whitespace_normal()
            .line_height(px(18.))
            .line_clamp(6)
            .child(self.0.clone())
    }
}

/// 悬停提示和需要动态更新文字的播放器提示共用此容器。
pub fn tip_body() -> Div {
    div()
        .bg(rgb(0x252525))
        .rounded(px(4.))
        .px(px(10.))
        .py(px(6.))
        .text_size(px(12.))
        .font_family(UI_FONT)
        .text_color(rgb(0xffffff))
}

pub fn button(
    id: impl Into<ElementId>,
    name: &'static str,
    hover: Rgba,
    pressed: Rgba,
) -> Stateful<Div> {
    button_base(id, name)
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(pressed))
}

// GPUI 每种交互态只允许注册一次。标题栏需同时设置背景、文字和边框。
fn button_base(id: impl Into<ElementId>, name: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(name)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .rounded(px(4.))
        .h(px(32.))
        .px(px(10.))
        .gap(px(6.))
}

/// The same indeterminate Fluent progress ring is used for list and connection waits.
pub fn progress_ring(id: &'static str, accent: Rgba, size: f32) -> impl IntoElement {
    let center = size * 7. / 16.;
    let radius = size * 13. / 32.;
    div().relative().size(px(size)).with_animation(
        id,
        Animation::new(std::time::Duration::from_secs(1))
            .repeat()
            .with_steps(16),
        move |mut ring, phase| {
            for i in 0..12 {
                let angle = std::f32::consts::TAU * (phase - i as f32 / 16.);
                ring = ring.child(
                    div()
                        .absolute()
                        .size(px(size / 8.))
                        .rounded_full()
                        .bg(accent)
                        .opacity(1. - i as f32 / 13.)
                        .left(px(center + radius * angle.cos()))
                        .top(px(center + radius * angle.sin())),
                );
            }
            ring
        },
    )
}

pub fn indicator(accent: Rgba) -> Div {
    div()
        .absolute()
        .left_0()
        .w(px(3.))
        .h(px(16.))
        .rounded_full()
        .bg(accent)
}

/// The outer interactive row owns the accessible name, checked state and event handlers.
pub fn toggle(checked: bool, accent: Rgba, foreground: Rgba) -> Div {
    #[cfg(target_os = "macos")]
    {
        let muted = Rgba {
            a: 0.37,
            ..foreground
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .w(px(34.))
            .h(px(20.))
            .px(px(2.))
            .rounded_full()
            .bg(if checked { accent } else { muted })
            .when(checked, |el| el.justify_end())
            .child(
                div()
                    .rounded_full()
                    .size(px(16.))
                    .bg(rgb(0xffffff))
                    .shadow_sm(),
            )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let knob = if checked {
            if accent.r * 0.299 + accent.g * 0.587 + accent.b * 0.114 > 0.58 {
                rgb(0x000000)
            } else {
                rgb(0xffffff)
            }
        } else {
            foreground
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .w(px(40.))
            .h(px(20.))
            .px(px(3.))
            .border_1()
            .border_color(if checked { accent } else { foreground })
            .rounded_full()
            .when(checked, |el| el.justify_end().bg(accent))
            .child(div().rounded_full().size(px(12.)).bg(knob))
    }
}

pub fn combo_face(value: &'static str, foreground: Rgba, surface: Rgba, stroke: Rgba) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .w(px(134.))
        .h(px(if cfg!(target_os = "macos") { 28. } else { 32. }))
        .px(px(11.))
        .bg(surface)
        .border_1()
        .border_color(stroke)
        .rounded(px(if cfg!(target_os = "macos") { 8. } else { 4. }))
        .text_color(foreground)
        .child(value)
        .child(glyph("\u{e70d}", 11.))
}

/// The width excludes the thumb radius at both ends. Input and drawing use the same range.
pub fn slider_rail(width: f32, fraction: f32, stroke: Rgba, accent: Rgba, surface: Rgba) -> Div {
    let filled = width * fraction.clamp(0., 1.);
    let track = |length, color| {
        div()
            .absolute()
            .left(px(8.))
            .top(px(11.))
            .w(px(length))
            .h(px(3.))
            .rounded_full()
            .bg(color)
    };
    div()
        .relative()
        .w(px(width + 16.))
        .h(px(24.))
        .child(track(width, stroke))
        .child(track(filled, accent))
        .child(
            div()
                .absolute()
                .left(px(filled))
                .top(px(4.))
                .size(px(16.))
                .rounded_full()
                .border_2()
                .border_color(surface)
                .bg(accent),
        )
}
