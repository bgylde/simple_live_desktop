use crate::cli::Theme;
use gpui::{Rgba, Window, WindowAppearance, rgb};

#[derive(Clone, Copy)]
pub struct Palette {
    pub text: Rgba,
    pub dim: Rgba,
    pub background: Rgba,
    pub surface: Rgba,
    pub line: Rgba,
    pub accent: Rgba,
    pub selected: Rgba,
    pub hover: Rgba,
    pub dark: bool,
    pub high_contrast: bool,
    pub opaque: bool,
}

impl From<Palette> for simple_live_fluent::text_field::FieldStyle {
    fn from(p: Palette) -> Self {
        Self {
            text: p.text,
            dim: p.dim,
            surface: p.surface,
            line: p.line,
            accent: p.accent,
            selected: p.selected,
            high_contrast: p.high_contrast,
        }
    }
}

impl Palette {
    pub(crate) fn from_system(
        theme: Theme,
        window: &Window,
        contrast: Option<[u32; 3]>,
        opaque: impl FnOnce() -> bool,
    ) -> Self {
        let dark = match theme {
            Theme::System => matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
            Theme::Dark | Theme::Contrast => true,
            Theme::Light => false,
        };
        if let Some([bg, fg, highlight]) = contrast
            .or_else(|| matches!(theme, Theme::Contrast).then_some([0x000000, 0xffffff, 0xffde56]))
        {
            return Self {
                dark,
                text: rgb(fg),
                dim: rgb(fg),
                background: rgb(bg),
                surface: rgb(bg),
                line: rgb(fg),
                accent: rgb(highlight),
                selected: rgb(bg),
                hover: rgb(bg),
                opaque: true,
                high_contrast: true,
            };
        }
        let choose = |light, night| rgb(if dark { night } else { light });
        Self {
            dark,
            high_contrast: false,
            opaque: opaque(),
            text: choose(0x1a1a1a, 0xffffff),
            dim: choose(0x606060, 0xc7c7c7),
            background: choose(0xf3f3f3, 0x202020),
            surface: choose(0xffffff, 0x323232),
            line: choose(0xe5e5e5, 0x454545),
            accent: simple_live_fluent::accent(dark),
            selected: choose(0xeaeaea, 0x3a3a3a),
            hover: choose(0xf5f5f5, 0x383838),
        }
    }
}
