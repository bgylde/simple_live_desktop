//! UWP 的 ShowControl(false) 只在画面内隐藏箭头。GPUI 0.3 的 CursorStyle
//! 没有隐藏项，键入隐藏策略则作用于整个应用。这里不改 ShowCursor 计数。
use super::handle;
use crate::room::Layout;
use gpui::{App, Window};
use windows::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::ScreenToClient,
    UI::WindowsAndMessaging::{
        CWP_SKIPINVISIBLE, ChildWindowFromPointEx, GetCursor, GetCursorPos, GetDesktopWindow,
        GetForegroundWindow, IDC_ARROW, LoadCursorW, SetCursor,
    },
};

#[derive(Default)]
pub(in crate::room) struct VideoCursor {
    idle: Option<Layout>,
    owner: Option<HWND>,
}

#[derive(Debug, PartialEq)]
enum Change {
    Keep,
    Hide,
    Restore,
}

impl VideoCursor {
    fn transition(&mut self, next: Option<Layout>) -> Change {
        // 每次收起只尝试一次。即使指针轻微移动尚未唤回控制层，也让它立即可见。
        if self.idle == next {
            Change::Keep
        } else if std::mem::replace(&mut self.idle, next).is_none() {
            Change::Hide
        } else {
            // 布局或 DPI 变化也要恢复。原指针位置可能已划入其他控件。
            Change::Restore
        }
    }

    pub(in crate::room) fn sync(&mut self, idle: bool, window: &Window, layout: Layout, cx: &App) {
        match self.transition(idle.then_some(layout)) {
            Change::Keep => {}
            Change::Restore => self.restore(cx),
            Change::Hide => {
                if window.is_window_active() && window.is_window_hovered() && cx.is_cursor_visible()
                {
                    self.owner = handle(window).ok().filter(|&hwnd| hide_arrow(hwnd, layout));
                }
            }
        }
    }

    pub(in crate::room) fn restore(&mut self, cx: &App) {
        let Some(hwnd) = self.owner.take() else {
            return;
        };
        // WM_SETCURSOR 通常已恢复当前命中元素的光标。仅在同一窗口仍为空且
        // GPUI 未因键入隐藏时兜底，不能覆盖另一窗口、输入框或分隔条的光标。
        if !cx.is_cursor_visible() || hovered(hwnd).is_none() {
            return;
        }
        // SAFETY: 仅操作当前 UI 线程。IDC_ARROW 由系统共享，无所有权转移。
        unsafe {
            if GetCursor().is_invalid()
                && let Ok(arrow) = LoadCursorW(None, IDC_ARROW)
            {
                SetCursor(Some(arrow));
            }
        }
    }
}

fn hovered(hwnd: HWND) -> Option<POINT> {
    let mut point = POINT::default();
    // WindowFromPoint 可同步派发 WM_NCHITTEST，重入正在绘制的 GPUI 窗口。
    // 按顶层窗口的矩形和 Z 顺序保守判断，被其他窗口覆盖时放弃隐藏。
    // SAFETY: 坐标由栈上可写 POINT 接收，借用系统桌面句柄，不持有窗口引用。
    unsafe {
        GetCursorPos(&mut point).ok()?;
        let desktop = GetDesktopWindow();
        let mut client = point;
        (ScreenToClient(desktop, &mut client).as_bool()
            && ChildWindowFromPointEx(desktop, client, CWP_SKIPINVISIBLE) == hwnd)
            .then_some(point)
    }
}

fn hide_arrow(hwnd: HWND, layout: Layout) -> bool {
    let Some(mut point) = hovered(hwnd) else {
        return false;
    };
    // SAFETY: hwnd 是当前 GPUI 窗口的借用句柄，POINT 在调用期间有效。
    // 只临时撤下当前线程的标准箭头，保留缩放、文字、链接等专用指针。
    unsafe {
        if GetForegroundWindow() != hwnd
            || !ScreenToClient(hwnd, &mut point).as_bool()
            || !over_video(layout, point.x, point.y)
            || ChildWindowFromPointEx(hwnd, point, CWP_SKIPINVISIBLE) != hwnd
            || LoadCursorW(None, IDC_ARROW).ok() != Some(GetCursor())
        {
            return false;
        }
        SetCursor(None);
    }
    true
}

fn over_video(layout: Layout, x: i32, y: i32) -> bool {
    let [left, top, width, height] = layout.area();
    x >= 0
        && y >= 0
        && (x as u32).wrapping_sub(left) < width
        && (y as u32).wrapping_sub(top) < height
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::Mode;

    #[test]
    fn idle_frames_never_rehide_and_a_layout_change_releases_the_cursor() {
        let mut cursor = VideoCursor::default();
        let window = Layout::for_window(1030., 620., 1., 280., Mode::Normal, true);
        let scaled = Layout {
            scale: 1.5,
            ..window
        };
        assert_eq!(cursor.transition(None), Change::Keep);
        assert_eq!(cursor.transition(Some(window)), Change::Hide);
        assert_eq!(cursor.transition(Some(window)), Change::Keep);
        assert_eq!(cursor.transition(Some(scaled)), Change::Restore);
        assert_eq!(cursor.transition(Some(scaled)), Change::Keep);
        assert_eq!(cursor.transition(None), Change::Restore);
        assert_eq!(cursor.transition(Some(scaled)), Change::Hide);
    }

    #[test]
    fn only_the_physical_video_rectangle_hides_the_pointer() {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            for mode in [Mode::Normal, Mode::Fill, Mode::Fullscreen, Mode::Mini] {
                let layout = Layout::for_window(1030., 620., scale, 280., mode, true);
                let top = match mode {
                    Mode::Normal | Mode::Fill | Mode::Mini => 32.,
                    Mode::Fullscreen => 0.,
                };
                let (right, bottom) = match mode {
                    Mode::Normal => (750., 572.),
                    _ => (1030., 620.),
                };
                let pixels = |n: f32| (n * scale).round() as i32;
                let (y, r, b) = (pixels(top), pixels(right), pixels(bottom));
                assert!(over_video(layout, 0, y));
                assert!(over_video(layout, r - 1, b - 1));
                assert!(!over_video(layout, -1, y));
                assert!(!over_video(layout, 16, y - 1));
                assert!(!over_video(layout, r, y));
                assert!(!over_video(layout, 16, b));
            }
        }
    }
}
