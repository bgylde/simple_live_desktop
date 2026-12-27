//! Windows 抖音扫码。官方页面始终在原始 WebView2 中显示，窗口只裁剪可见区域。
use std::{
    cell::Cell,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};
use tao::{
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    platform::windows::WindowExtWindows,
    window::{Window, WindowBuilder},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Gdi::*,
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};
use wry::{Rect, WebView, WebViewExtWindows};

const PROBE: &str = include_str!("../assets/douyin_qr.js");
const START: (f64, f64) = (400., 418.);
const REFRESH: usize = 101;
const EXPAND: usize = 102;
const CANCEL: usize = 103;

// 窗口只存在于独立登录进程的主线程。消息处理中不调用 WebView2，避免重入。
thread_local! { static ACTION: Cell<usize> = const { Cell::new(0) }; }

unsafe extern "system" fn on_message(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if msg == WM_COMMAND && matches!(wp.0, REFRESH | EXPAND | CANCEL) {
        ACTION.with(|action| action.set(wp.0));
        return LRESULT(0);
    }
    // SAFETY: 本窗口的子类回调，原样传递 Win32 参数。
    unsafe {
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(on_message), id);
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Region {
    Waiting,
    Full,
    Qr([i32; 4]),
}

fn parse_region(s: &str) -> Region {
    if s == "[0]" {
        return Region::Full;
    }
    let Some(data) = s
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .filter(|v| v.len() < 40)
    else {
        return Region::Waiting;
    };
    let mut numbers = data.split(',').map(|v| {
        v.trim()
            .parse::<i32>()
            .ok()
            .filter(|n| (0..=10000).contains(n))
    });
    let [Some(l), Some(t), Some(r), Some(b)] = std::array::from_fn(|_| numbers.next().flatten())
    else {
        return Region::Waiting;
    };
    if numbers.next().is_some() || r <= l || b <= t {
        return Region::Waiting;
    }
    Region::Qr([l, t, r, b])
}

pub fn window_builder(builder: WindowBuilder) -> WindowBuilder {
    builder
        .with_inner_size(LogicalSize::<f64>::from(START))
        .with_min_inner_size(LogicalSize::<f64>::from(START))
        .with_background_color((240, 240, 240, 255))
        .with_resizable(false)
}

pub fn loading_bounds() -> Rect {
    Rect {
        position: wry::dpi::LogicalPosition::new(-1500., 0.).into(),
        size: wry::dpi::LogicalSize::new(1280., 960.).into(),
    }
}

pub struct Panel {
    controls: [HWND; 6],
    font: HFONT,
    dpi: f64,
    next: Instant,
    deadline: Instant,
    pending: Option<Receiver<Region>>,
    region: Region,
}

impl Panel {
    pub fn create(window: &Window) -> Option<Self> {
        let parent = HWND(window.hwnd() as _);
        let mut controls = [HWND::default(); 6];
        let labels = [
            (0, w!("请使用抖音 App 扫码并在手机上确认")),
            (0, w!("正在加载抖音官方二维码…")),
            (0, w!("抖音创作者中心  ·  creator.douyin.com")),
            (REFRESH, w!("刷新二维码")),
            (EXPAND, w!("展开完整页面")),
            (CANCEL, w!("取消")),
        ];
        // SAFETY: 控件和父窗口同线程，字符串为静态 UTF-16，父窗口持有子窗口。
        unsafe {
            if !SetWindowSubclass(parent, Some(on_message), 1, 0).as_bool() {
                return None;
            }
            for (i, (id, title)) in labels.into_iter().enumerate() {
                let (class, style) = if id == 0 {
                    (w!("STATIC"), WINDOW_STYLE(0x201)) // SS_CENTER | SS_CENTERIMAGE
                } else {
                    (w!("BUTTON"), WS_TABSTOP)
                };
                controls[i] = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    class,
                    title,
                    WS_CHILD | WS_VISIBLE | style,
                    0,
                    0,
                    0,
                    0,
                    Some(parent),
                    Some(HMENU(id as _)),
                    None,
                    None,
                )
                .ok()?;
            }
        }
        let now = Instant::now();
        let mut panel = Self {
            controls,
            font: HFONT::default(),
            dpi: 0.,
            next: now,
            deadline: now + Duration::from_secs(35),
            pending: None,
            region: Region::Waiting,
        };
        panel.layout(window);
        Some(panel)
    }

    fn layout(&mut self, window: &Window) {
        let scale = window.scale_factor();
        let px = |v: f64| (v * scale).round() as i32;
        let mid = window.inner_size().width as i32 / 2;
        let rects = [
            (-190., 16., 380., 38.),
            (-176., 70., 352., 236.),
            (-191., 312., 382., 30.),
            (-173., 358., 107., 38.),
            (-56., 358., 133., 38.),
            (87., 358., 86., 38.),
        ];
        // SAFETY: 每个字体只在本线程使用，先替换控件字体再释放旧字体。
        unsafe {
            let font = CreateFontW(
                -px(15.),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                DEFAULT_QUALITY,
                0,
                w!("Microsoft YaHei UI"),
            );
            for (&hwnd, (x, y, w, h)) in self.controls.iter().zip(rects) {
                let _ = MoveWindow(hwnd, mid + px(x), px(y), px(w), px(h), true);
                SendMessageW(
                    hwnd,
                    WM_SETFONT,
                    Some(WPARAM(font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font.into());
            }
            self.font = font;
        }
        self.dpi = scale;
    }

    fn apply(&self, window: &Window, view: &WebView, bounds: [i32; 4]) -> bool {
        let [l, t, r, b] = bounds;
        let size = loading_bounds()
            .size
            .to_physical::<i32>(window.scale_factor());
        let x = |n: i32| (size.width as f64 * n as f64 / 10000.).round() as i32;
        let y = |n: i32| (size.height as f64 * n as f64 / 10000.).round() as i32;
        let (left, top, right, bottom) = (x(l), y(t), x(r), y(b));
        let (w, h) = (right - left, bottom - top);
        let dpi = window.scale_factor();
        if (w - h).abs() > (6. * dpi) as i32 || w < (120. * dpi) as i32 || h > (254. * dpi) as i32 {
            return false;
        }
        let ox = (window.inner_size().width as i32 - left - right) / 2;
        let oy = (187. * dpi).round() as i32 - (top + bottom) / 2;
        // SAFETY: SetWindowRgn 成功后区域所有权归系统。裁剪真实子窗口，保留刷新与遮罩。
        unsafe {
            let clip = CreateRectRgn(left, top, right, bottom);
            if clip.is_invalid() {
                return false;
            }
            if SetWindowRgn(view.hwnd(), Some(clip), true) == 0 {
                let _ = DeleteObject(clip.into());
                return false;
            }
            let _ = ShowWindow(self.controls[1], SW_HIDE);
        }
        view.set_bounds(Rect {
            position: PhysicalPosition::new(ox, oy).into(),
            ..loading_bounds()
        })
        .is_ok()
    }

    fn expand(&mut self, window: &Window, view: &WebView) {
        self.region = Region::Full;
        self.pending = None;
        // SAFETY: 恢复同一 WebView 的完整客户区，保留已有扫码进度。
        unsafe {
            for hwnd in self.controls {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            let _ = SetWindowRgn(view.hwnd(), None, true);
        }
        window.set_title("Simple Live · 抖音（官方登录页面）");
        window.set_resizable(true);
        window.set_min_inner_size(Some(LogicalSize::new(480., 420.)));
        let scale = window.scale_factor();
        let mut size = LogicalSize::new(1100., 700.).to_physical::<u32>(scale);
        if let Some(monitor) = window.current_monitor() {
            let screen = monitor.size();
            size.width = size.width.min(screen.width * 9 / 10);
            size.height = size.height.min(screen.height * 9 / 10);
            let pos = monitor.position();
            window.set_outer_position(PhysicalPosition::new(
                pos.x + ((screen.width - size.width) / 2) as i32,
                pos.y + ((screen.height - size.height) / 3) as i32,
            ));
        }
        window.set_inner_size(size);
        self.resize(window, view);
        let _ = view.focus();
    }

    pub fn resize(&mut self, window: &Window, view: &WebView) {
        if self.region == Region::Full {
            let PhysicalSize { width, height } = window.inner_size();
            let _ = view.set_bounds(Rect {
                size: PhysicalSize::new(width, height).into(),
                ..Default::default()
            });
        } else if self.dpi != window.scale_factor() {
            self.layout(window);
            if let Region::Qr(r) = self.region
                && !self.apply(window, view, r)
            {
                self.expand(window, view);
            }
        }
    }

    pub fn update(&mut self, window: &Window, view: &WebView, now: Instant) -> bool {
        if self.region == Region::Full {
            return true;
        }
        match ACTION.with(Cell::take) {
            CANCEL => return false,
            EXPAND => {
                self.expand(window, view);
                return true;
            }
            REFRESH => {
                self.pending = None;
                self.region = Region::Waiting;
                self.deadline = now + Duration::from_secs(35);
                self.next = now + Duration::from_secs(1);
                let _ = view.set_bounds(loading_bounds());
                // SAFETY: 加载占位控件属于本窗口。
                unsafe {
                    let _ = ShowWindow(self.controls[1], SW_SHOW);
                }
                if view.reload().is_err() {
                    self.expand(window, view);
                }
                return true;
            }
            _ => {}
        }
        if let Some(rx) = &self.pending
            && let Ok(region) = rx.try_recv()
        {
            self.pending = None;
            match region {
                Region::Full => {
                    self.expand(window, view);
                    return true;
                }
                Region::Qr(r) => {
                    if region != self.region && !self.apply(window, view, r) {
                        self.expand(window, view);
                        return true;
                    }
                    self.region = region;
                    self.deadline = now + Duration::from_secs(4);
                }
                Region::Waiting => {}
            }
        }
        if now >= self.deadline {
            self.expand(window, view);
            return true;
        }
        if now >= self.next && self.pending.is_none() {
            let (tx, rx) = mpsc::channel();
            if view
                .evaluate_script_with_callback(PROBE, move |s| {
                    let _ = tx.send(parse_region(&s));
                })
                .is_err()
            {
                self.expand(window, view);
            } else {
                self.pending = Some(rx);
                self.next = now + Duration::from_millis(900);
            }
        }
        true
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        // SAFETY: 事件循环已停止，销毁控件后再释放字体。
        unsafe {
            for hwnd in self.controls {
                let _ = DestroyWindow(hwnd);
            }
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font.into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_bounded_rectangles_or_the_full_page_signal() {
        assert_eq!(parse_region("[0]"), Region::Full);
        assert_eq!(
            parse_region("[100, 230, 300, 490]"),
            Region::Qr([100, 230, 300, 490])
        );
        for s in [
            "[]",
            "null",
            "[1,2,3]",
            "[-1,0,1,1]",
            "[0,0,10001,10]",
            "[1,2,1,2]",
            "[1,2,3,4,5]",
        ] {
            assert_eq!(parse_region(s), Region::Waiting);
        }
    }
}
