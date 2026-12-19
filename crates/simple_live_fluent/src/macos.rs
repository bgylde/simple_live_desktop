use gpui::{Rgba, rgb};

pub fn reduced_motion() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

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
