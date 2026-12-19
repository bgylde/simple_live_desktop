use super::Room;
use anyhow::{Result, bail};
use gpui::{Context, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{
        COLOR_HIGHLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT, GetSysColor, SYS_COLOR_INDEX,
    },
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        WindowsAndMessaging::*,
    },
};

mod cursor;
pub(super) use cursor::VideoCursor;

pub(super) fn tick_ms() -> u64 {
    // SAFETY: 无参数的系统单调计时器，返回值无借用，与窗口验收脚本共用开机时间基准。
    unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }
}

pub(super) fn handle(window: &Window) -> Result<HWND> {
    let handle =
        HasWindowHandle::window_handle(window).map_err(|e| anyhow::anyhow!("窗口句柄 {e}"))?;
    let RawWindowHandle::Win32(raw) = handle.as_raw() else {
        bail!("需要 Windows 窗口");
    };
    Ok(HWND(raw.hwnd.get() as *mut _))
}

// 进程不修改 Windows 全局设置，命令行可单独强制两种回退。
thread_local! {
    static APPEARANCE: std::cell::Cell<(bool,bool)> = const {std::cell::Cell::new((false,false))};
}

pub(super) fn init_appearance(opaque: bool, reduced: bool) {
    let settings = windows::UI::ViewManagement::UISettings::new().ok();
    let solid = opaque
        || settings
            .as_ref()
            .and_then(|s| s.AdvancedEffectsEnabled().ok())
            == Some(false);
    let quiet =
        reduced || settings.as_ref().and_then(|s| s.AnimationsEnabled().ok()) == Some(false);
    APPEARANCE.set((solid, quiet));
}

pub(super) fn opaque() -> bool {
    APPEARANCE.get().0
}
pub(super) fn reduced_motion() -> bool {
    APPEARANCE.get().1
}

pub struct Placement(WINDOWPLACEMENT);

impl Placement {
    // SetWindowPos 会同步派发 WM_SIZE，不能在 GPUI 已借用 Window 的事件中执行。
    // 与 GPUI 的 resize 一样，在同一前台线程排到本次输入回调之后。
    pub fn schedule(window: &Window, enter: bool, cx: &Context<Room>) -> Result<()> {
        let hwnd = handle(window)?;
        let scale = window.scale_factor();
        cx.spawn(async move |this, cx| {
            let Some(view) = this.upgrade() else {
                return;
            };
            if view.read_with(cx, |room, _| room.closing) {
                return;
            }
            let result = if enter {
                Self::enter(hwnd, scale).map(Some)
            } else {
                let (saved, pinned) =
                    view.update(cx, |room, _| (room.restore.take(), room.ui.pinned));
                saved
                    .map(|p| p.restore(hwnd, pinned))
                    .transpose()
                    .map(|_| None)
            };
            view.update(cx, |room, cx| {
                match result {
                    Ok(saved) => room.restore = saved,
                    Err(e) => {
                        eprintln!("切换小窗失败 {e:#}");
                        room.mode = super::Mode::Normal;
                        room.failure.replace(Some(e));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }

    fn enter(hwnd: HWND, scale: f32) -> Result<Self> {
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        // SAFETY: 在 GPUI 窗口所属线程同步读取布局，栈上的输出在调用期间有效。
        // 保存工作区坐标，使用系统 API 处理最大化前的正常窗口位置。
        unsafe {
            GetWindowPlacement(hwnd, &mut placement)?;
            if IsZoomed(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                (480. * scale) as i32,
                (302. * scale) as i32,
                SWP_NOMOVE | SWP_NOACTIVATE,
            )?;
        }
        Ok(Self(placement))
    }

    fn restore(&self, hwnd: HWND, pinned: bool) -> Result<()> {
        // SAFETY: 只修改当前 GPUI 窗口。布局是同一窗口进入小窗前保存的完整副本。
        unsafe {
            SetWindowPos(
                hwnd,
                Some(if pinned { HWND_TOPMOST } else { HWND_NOTOPMOST }),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )?;
            SetWindowPlacement(hwnd, &self.0)?;
        }
        Ok(())
    }
}

pub(super) fn restore_home(hwnd: HWND, restore: Option<Placement>) -> Result<()> {
    if let Some(placement) = restore {
        return placement.restore(hwnd, false);
    }
    // SAFETY: 调用方在前台线程持有同一窗口的 Room，退出播放只撤销播放器加的置顶。
    unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_NOTOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )?;
    }
    Ok(())
}

pub fn contrast_colors() -> Option<[u32; 3]> {
    let mut hc = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: SPI_GETHIGHCONTRAST 的缓冲区与 cbSize 一致。只读取返回标志，不持有系统指针。
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            Some((&raw mut hc).cast()),
            Default::default(),
        )
        .ok()?;
    }
    hc.dwFlags
        .contains(HCF_HIGHCONTRASTON)
        .then(|| [COLOR_WINDOW, COLOR_WINDOWTEXT, COLOR_HIGHLIGHT].map(color))
}

fn color(index: SYS_COLOR_INDEX) -> u32 {
    // SAFETY: 调用方只传入系统定义的颜色索引，返回值是按值传递的 COLORREF。
    let bgr = unsafe { GetSysColor(index) };
    bgr.swap_bytes() >> 8
}

#[cfg(feature = "dpi-test")]
pub(super) fn simulate_dpi(window: &Window, dpi: u32, cx: &Context<Room>) -> Result<()> {
    use windows::Win32::Foundation::{LPARAM, RECT, WPARAM};
    let hwnd = handle(window)?;
    cx.spawn(async move |this, _| {
        let Some(_view) = this.upgrade() else {
            return;
        };
        let mut rect = RECT::default();
        // SAFETY: 仅向本进程同线程窗口同步发送消息。RECT 在窗口过程返回前始终有效，
        // 且宽度改变以触发 WM_SIZE。测试不使用跨进程指针，不更改系统 DPI。
        unsafe {
            if GetWindowRect(hwnd, &mut rect).is_err() {
                return;
            }
            rect.right += 1;
            println!(
                "simulated_dpi={dpi} native_dpi={}",
                windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd)
            );
            let _ = SendMessageW(
                hwnd,
                WM_DPICHANGED,
                Some(WPARAM((dpi | (dpi << 16)) as usize)),
                Some(LPARAM((&raw const rect) as isize)),
            );
        }
    })
    .detach();
    Ok(())
}

fn topmost(hwnd: HWND) -> Result<bool, i32> {
    use windows::Win32::Foundation::{ERROR_SUCCESS, GetLastError, SetLastError};
    // SAFETY: 只查询本窗口样式。零值也可能是合法样式，须单独检查 Win32 错误。
    unsafe {
        SetLastError(ERROR_SUCCESS);
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let error = GetLastError();
        if style == 0 && error != ERROR_SUCCESS {
            return Err(error.to_hresult().0);
        }
        Ok(style as u32 & WS_EX_TOPMOST.0 != 0)
    }
}

fn pin_outcome(target: bool, set: Result<(), i32>, read: Result<bool, i32>) -> (&'static str, i32) {
    match (set, read) {
        (Err(e), _) => ("set_failed", e),
        (_, Err(e)) => ("read_failed", e),
        (Ok(()), Ok(actual)) if actual != target => ("mismatch", 0),
        _ => ("ok", 0),
    }
}

/// 推迟到事件回调结束后执行，避免 SetWindowPos 发送同步窗口消息时重入 GPUI。
pub(super) fn pin(window: &Window, cx: &Context<Room>) -> Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let hwnd = handle(window).inspect_err(|_| {
        println!("pin_event=no_handle id={id} tick_ms={}", tick_ms());
    })?;
    println!("pin_event=queued id={id} tick_ms={}", tick_ms());
    cx.spawn_in(window, async move |this, cx| {
        let Some(view) = this.upgrade() else {
            println!("pin_event=released id={id} tick_ms={}", tick_ms());
            return;
        };
        let valid = |window: &Window, room: &Room| {
            !room.closing
                && room.mode != super::Mode::Mini
                && handle(window).is_ok_and(|h| h == hwnd)
        };
        if !cx
            .update(|window, cx| valid(window, view.read(cx)))
            .unwrap_or(false)
        {
            println!("pin_event=stale id={id} tick_ms={}", tick_ms());
            return;
        }
        // 小窗/全屏或外部 Z 序变更后，缓存的按钮状态不一定等于当前 HWND 状态。
        let before = match topmost(hwnd) {
            Ok(before) => before,
            Err(code) => {
                println!(
                    "pin_event=query_failed id={id} code={code} tick_ms={}",
                    tick_ms()
                );
                return;
            }
        };
        let pin = !before;
        // SAFETY: view 仍存活，句柄属于当前进程的播放器窗口，只修改 Z 序。
        let set = unsafe {
            SetWindowPos(
                hwnd,
                Some(if pin { HWND_TOPMOST } else { HWND_NOTOPMOST }),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        }
        .map_err(|e| e.code().0);
        let after = topmost(hwnd);
        let (outcome, code) = pin_outcome(pin, set, after);
        let applied = cx
            .update(|window, cx| {
                if !valid(window, view.read(cx)) {
                    return false;
                }
                if let Ok(actual) = after {
                    view.update(cx, |room, cx| {
                        room.ui.pinned = actual;
                        cx.notify();
                    });
                }
                true
            })
            .unwrap_or(false);
        let outcome = if applied { outcome } else { "superseded" };
        println!(
            "pin_event={outcome} id={id} before={} target={} after={} code={code} tick_ms={}",
            before as u8,
            pin as u8,
            after.map(i32::from).unwrap_or(-1),
            tick_ms()
        );
    })
    .detach();
    Ok(())
}

#[test]
fn pin_success_requires_native_success_and_the_requested_style() {
    assert_eq!(pin_outcome(true, Ok(()), Ok(true)), ("ok", 0));
    assert_eq!(pin_outcome(false, Ok(()), Ok(false)), ("ok", 0));
    assert_eq!(pin_outcome(true, Ok(()), Ok(false)), ("mismatch", 0));
    assert_eq!(pin_outcome(true, Err(-1), Ok(true)), ("set_failed", -1));
    assert_eq!(pin_outcome(false, Ok(()), Err(-2)), ("read_failed", -2));
}

#[cfg(feature = "client")]
mod private_clipboard {
    use windows::{
        ApplicationModel::DataTransfer::{Clipboard, ClipboardContentOptions, DataPackage},
        core::{HSTRING, Result},
    };

    // 显式复制播放直链时才构造数据包。禁用系统历史与跨设备同步，不添加网页分享、来源或请求头。
    fn package(text: &str) -> Result<(DataPackage, ClipboardContentOptions)> {
        let options = ClipboardContentOptions::new()?;
        options.SetIsAllowedInHistory(false)?;
        options.SetIsRoamable(false)?;
        let data = DataPackage::new()?;
        data.SetText(&HSTRING::from(text))?;
        Ok((data, options))
    }

    pub(super) fn write(text: &str) -> Result<bool> {
        let (data, options) = package(text)?;
        Clipboard::SetContentWithOptions(&data, &options)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn private_text_has_no_history_or_roaming() {
            use windows::Win32::System::WinRT::{
                RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize,
            };
            // SAFETY: 在全新的测试线程上初始化 WinRT，所有 WinRT 对象先释放，再于同线程配对反初始化。
            std::thread::spawn(|| unsafe {
                RoInitialize(RO_INIT_MULTITHREADED).unwrap();
                {
                    let (data, options) = package("synthetic").unwrap();
                    assert!(!options.IsRoamable().unwrap());
                    assert!(!options.IsAllowedInHistory().unwrap());
                    let view = data.GetView().unwrap();
                    assert!(view.Contains(&HSTRING::from("Text")).unwrap());
                }
                RoUninitialize();
            })
            .join()
            .unwrap();
        }
    }
}

#[cfg(feature = "client")]
pub(super) fn copy_playback_link(text: &str) -> bool {
    // 系统未提供所需选项或剪贴板不可用时返回失败，不降级为普通剪贴板。
    private_clipboard::write(text).unwrap_or(false)
}
