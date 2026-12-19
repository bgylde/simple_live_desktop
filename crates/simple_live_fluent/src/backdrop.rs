//! 与 UWP BaseFramePage 的根背景对应。系统拥有材质和 DPI 缩放，GPUI 绘制前景。
//! 不读取桌面像素，不创建额外的交换链，也不对视频或窗口执行逐帧模糊。
#[cfg(windows)]
use gpui::WindowBackgroundAppearance;
use gpui::{Rgba, Window, WindowAppearance, WindowId};
#[cfg(windows)]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::time::{Duration, Instant};
#[cfg(windows)]
use windows::{
    UI::ViewManagement::UISettings,
    Win32::{
        Foundation::HWND,
        Graphics::Dwm::{
            DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TABBEDWINDOW, DWMSBT_TRANSIENTWINDOW,
            DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE,
            DwmGetWindowAttribute, DwmIsCompositionEnabled, DwmSetWindowAttribute,
        },
        System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
        UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{
                GWL_EXSTYLE, GetSystemMetrics, GetWindowLongW, SM_REMOTECONTROL, SM_REMOTESESSION,
                SPI_GETHIGHCONTRAST, SystemParametersInfoW, WS_EX_NOREDIRECTIONBITMAP,
                WS_EX_TOOLWINDOW,
            },
        },
    },
};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Material {
    #[cfg_attr(windows, default)]
    Mica,
    Alt,
    #[cfg_attr(not(windows), default)]
    Solid,
    /// 仅供独立的 GPUI PopUp 临时窗口使用，不参与主窗口的设置轮换。
    Acrylic,
}

impl Material {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Mica => "mica",
            Self::Alt => "alt",
            Self::Solid => "solid",
            Self::Acrylic => "acrylic",
        }
    }

    /// 读取主窗口设置，拒绝用配置给整个主窗口施加 Acrylic。
    pub fn from_key(key: &str) -> Self {
        match key {
            "mica" => Self::Mica,
            "alt" => Self::Alt,
            "solid" => Self::Solid,
            _ => Self::default(),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Mica => "Mica",
            Self::Alt => "Mica Alt",
            Self::Solid => "实色",
            Self::Acrylic => "Acrylic",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Mica => Self::Alt,
            Self::Alt => Self::Solid,
            Self::Solid | Self::Acrylic => Self::Mica,
        }
    }

    #[cfg(windows)]
    const fn dwm(self) -> i32 {
        match self {
            Self::Mica => DWMSBT_MAINWINDOW.0,
            Self::Alt => DWMSBT_TABBEDWINDOW.0,
            Self::Solid => DWMSBT_NONE.0,
            Self::Acrylic => DWMSBT_TRANSIENTWINDOW.0,
        }
    }
}

/// 实际应用到当前窗口的配置。DWM 仍可在窗口失活时自行显示系统回退色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct State {
    pub material: Material,
    pub fallback: Option<&'static str>,
    pub dpi: u32,
}

impl State {
    /// 仅用于场景根背景。导航、工具栏等交叠区域应保留材质透出。
    pub fn background(self, fallback: Rgba) -> Rgba {
        if self.material == Material::Solid {
            Rgba { a: 1., ..fallback }
        } else {
            gpui::rgba(0)
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Request {
    id: WindowId,
    material: Material,
    dark: bool,
    contrast: bool,
    system: WindowAppearance,
    active: bool,
    scale: f32,
}

struct Cached {
    request: Request,
    state: State,
    checked: Instant,
}

/// 每个顶层窗口持有一份，不保存 HWND，不注册全局钩子或轮询定时器。
#[derive(Default)]
pub struct Backdrop {
    last: Option<Cached>,
}

impl Backdrop {
    pub fn new() -> Self {
        Self::default()
    }

    /// 在 GPUI render 开始时调用。主题、激活状态及 DPI 变化立刻重新评估。
    /// 其余系统策略只随下一次自然绘制检查，静止画面不产生额外刷新。
    pub fn apply(
        &mut self,
        window: &Window,
        material: Material,
        dark: bool,
        high_contrast: bool,
    ) -> State {
        let request = Request {
            id: window.window_handle().window_id(),
            material,
            dark,
            contrast: high_contrast,
            system: window.appearance(),
            active: window.is_window_active(),
            scale: window.scale_factor(),
        };
        let old = self.last.as_ref().filter(|c| c.request.id == request.id);
        if let Some(cache) = old
            && cache.request == request
            && cache.checked.elapsed() < Duration::from_secs(2)
        {
            return cache.state;
        }
        let state = configure(window, request, old);
        self.last = Some(Cached {
            request,
            state,
            checked: Instant::now(),
        });
        state
    }
}

#[cfg(not(windows))]
fn configure(_: &Window, request: Request, _: Option<&Cached>) -> State {
    solid_background(request.material, request.scale)
}

#[cfg(not(windows))]
fn solid_background(requested: Material, scale: f32) -> State {
    // 跨平台导入的 DWM 材质仅在 Windows 生效。沿用设置日志的 96 DPI 逻辑基准。
    #[cfg(target_os = "macos")]
    const FALLBACK: &str = "macOS 使用实色背景";
    #[cfg(target_os = "linux")]
    const FALLBACK: &str = "Linux 使用实色背景";
    State {
        material: Material::Solid,
        fallback: (requested != Material::Solid).then_some(FALLBACK),
        dpi: (scale * 96.).round() as u32,
    }
}

#[cfg(windows)]
fn handle(window: &Window) -> Option<HWND> {
    let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    Some(HWND(raw.hwnd.get() as *mut _))
}

#[cfg(windows)]
fn read_attribute(hwnd: HWND, attr: DWMWINDOWATTRIBUTE) -> Option<i32> {
    let mut value = 0i32;
    // SAFETY: 仅访问当前借用的 GPUI 窗口，两个属性都是四字节的枚举或 BOOL。
    unsafe {
        DwmGetWindowAttribute(hwnd, attr, (&raw mut value).cast(), size_of::<i32>() as u32).ok()?;
    }
    Some(value)
}

#[cfg(windows)]
fn write_attribute(hwnd: HWND, attr: DWMWINDOWATTRIBUTE, value: i32) -> bool {
    // SAFETY: value 是 DWM 要求的四字节值，只在同步调用期间借用。
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attr,
            (&raw const value).cast(),
            size_of::<i32>() as u32,
        )
        .is_ok()
    }
}

#[cfg(windows)]
fn system_contrast() -> Option<bool> {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: 缓冲区按 SPI_GETHIGHCONTRAST 要求初始化，不解引用系统返回的指针。
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            Some((&raw mut contrast).cast()),
            Default::default(),
        )
        .ok()?;
    }
    Some(contrast.dwFlags.contains(HCF_HIGHCONTRASTON))
}

#[cfg(windows)]
fn restriction(hwnd: HWND, request: Request) -> Option<&'static str> {
    if request.material == Material::Solid {
        return None;
    }
    match system_contrast() {
        Some(false) if !request.contrast => {}
        Some(_) => return Some("高对比度模式"),
        None => return Some("无法确认高对比度设置"),
    }
    // SAFETY: 只读当前窗口的扩展样式和系统会话标志，不修改系统设置。
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if request.material == Material::Acrylic && style & WS_EX_TOOLWINDOW.0 == 0 {
            return Some("Acrylic 仅适用于临时浮层");
        }
        if style & WS_EX_NOREDIRECTIONBITMAP.0 == 0
            || !DwmIsCompositionEnabled().is_ok_and(|enabled| enabled.as_bool())
        {
            return Some("窗口合成不可用");
        }
        if GetSystemMetrics(SM_REMOTESESSION) != 0 || GetSystemMetrics(SM_REMOTECONTROL) != 0 {
            return Some("远程会话");
        }
        let mut status = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut status).is_err() {
            return Some("无法确认电源状态");
        }
        if status.SystemStatusFlag != 0 {
            return Some("节能模式");
        }
    }
    match UISettings::new().and_then(|s| s.AdvancedEffectsEnabled()) {
        Ok(true) => None,
        Ok(false) => Some("系统已关闭透明效果"),
        Err(_) => Some("无法确认系统透明效果"),
    }
}

#[cfg(windows)]
fn configure(window: &Window, request: Request, previous: Option<&Cached>) -> State {
    let Some(hwnd) = handle(window) else {
        window.set_background_appearance(WindowBackgroundAppearance::Opaque);
        return State {
            material: Material::Solid,
            fallback: Some("无法取得本机窗口"),
            dpi: (request.scale * 96.).round() as u32,
        };
    };
    // SAFETY: HWND 来自当前 GPUI 窗口，未跨线程或跨帧保存。
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if previous.is_none_or(|c| {
        c.request.dark != request.dark
            || c.request.system != request.system
            || c.request.contrast != request.contrast
    }) {
        let dark = i32::from(request.dark && !request.contrast);
        write_attribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, dark);
    }
    let mut fallback = restriction(hwnd, request);
    let mut gpui_material = previous.map(|c| c.state.material);
    let mut native = read_attribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE);
    if request.material != Material::Solid && native.is_none() {
        fallback.get_or_insert("系统不支持背景材质");
    }
    let mut material = if fallback.is_some() {
        Material::Solid
    } else {
        request.material
    };

    // GPUI 的 Mica/Alt 同时设置 DWM 和 D3D11 透明清屏，但不返回 HRESULT。
    // Acrylic 也需要预乘透明交换链，随后显式改为临时窗口材质。
    if material != Material::Solid {
        if gpui_material != Some(material) {
            window.set_background_appearance(match material {
                Material::Alt => WindowBackgroundAppearance::MicaAltBackdrop,
                _ => WindowBackgroundAppearance::MicaBackdrop,
            });
            gpui_material = Some(material);
            native = read_attribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE);
        }
        if native != Some(material.dwm())
            && (!write_attribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, material.dwm())
                || read_attribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE) != Some(material.dwm()))
        {
            fallback = Some("系统不支持所选材质");
            material = Material::Solid;
        }
    }
    if material == Material::Solid {
        // GPUI 的 Opaque 只重置旧版 AccentPolicy，切回实色还需清除之前的系统材质。
        if gpui_material != Some(Material::Solid) {
            window.set_background_appearance(WindowBackgroundAppearance::Opaque);
        }
        if native.is_some_and(|v| v != DWMSBT_NONE.0) {
            write_attribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE.0);
        }
    }
    State {
        material,
        fallback,
        dpi,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn imported_dwm_materials_keep_a_solid_window_at_fractional_scale() {
        assert_eq!(Material::default(), Material::Solid);
        assert_eq!(solid_background(Material::Solid, 1.).fallback, None);
        for material in [Material::Mica, Material::Alt, Material::Acrylic] {
            let state = solid_background(material, 1.25);
            assert_eq!(state.material, Material::Solid);
            assert_eq!(state.dpi, 120);
            assert!(state.fallback.is_some());
        }
    }

    #[cfg(windows)]
    #[test]
    fn window_preferences_exclude_popup_material() {
        let mut current = Material::default();
        for (key, kind) in [("mica", 2), ("alt", 4), ("solid", 1)] {
            assert_eq!(Material::from_key(key), current);
            assert_eq!(current.key(), key);
            assert_eq!(current.dwm(), kind);
            current = current.next();
        }
        assert_eq!(current, Material::Mica);
        assert_eq!(Material::from_key("acrylic"), Material::Mica);
        assert_eq!(Material::Acrylic.dwm(), 3);
    }

    #[test]
    fn fallback_makes_even_a_translucent_root_fully_opaque() {
        let mut state = State {
            material: Material::Solid,
            fallback: Some("测试"),
            dpi: 144,
        };
        let color = gpui::rgba(0x10203020);
        assert_eq!(state.background(color), gpui::rgb(0x102030));
        for material in [Material::Mica, Material::Alt, Material::Acrylic] {
            state.material = material;
            state.fallback = None;
            assert_eq!(state.background(color), gpui::rgba(0));
        }
    }
}
