//! 在当前 GPUI 窗口内切换小窗，保留同一播放会话和 Metal 画面。
use super::*;
use anyhow::Context as _;
use gpui::FutureExt as _;
use objc2::{
    MainThreadMarker,
    rc::Retained,
    runtime::{NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{
    NSFloatingWindowLevel, NSView, NSWindow, NSWindowDidExitFullScreenNotification, NSWindowLevel,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSNotification, NSNotificationCenter};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

const MINIMUM: CGSize = CGSize::new(256., 144.);

fn placement(visible: CGRect, aspect: f64) -> CGRect {
    let margin = 24.;
    let max_w = (visible.size.width - 2. * margin).clamp(MINIMUM.width, 448.);
    let max_h = (visible.size.height - 2. * margin).clamp(MINIMUM.height, 456.);
    let width = max_w.min(max_h * aspect).max(MINIMUM.width).round();
    let height = (width / aspect).clamp(MINIMUM.height, max_h).round();
    let x = (visible.size.width - width - margin).max(0.);
    let y = (visible.size.height - height).clamp(0., margin);
    CGRect::new(
        CGPoint::new(visible.origin.x + x, visible.origin.y + y),
        CGSize::new(width, height),
    )
}

fn native_window(w: &Window) -> Result<Retained<NSWindow>> {
    ensure!(
        MainThreadMarker::new().is_some(),
        "需要在主线程操作播放窗口"
    );
    let handle = HasWindowHandle::window_handle(w).map_err(|e| anyhow!("{e}"))?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        anyhow::bail!("播放窗口不是 AppKit 窗口");
    };
    // SAFETY: GPUI 在本次主线程调用期间持有原生视图。只取对应窗口的强引用，
    // 不保存裸指针或跨事件使用借用，多个播放器也不会相互改变窗口层级。
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    view.window().context("未找到播放窗口")
}

// NSWindow 的全屏标记和尺寸会在动画中途改变。收到退出通知后，系统按钮才会恢复原位。
// 只观察发起切换的窗口。取消、超时或关闭播放器都会注销观察者。
struct ExitObserver(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl ExitObserver {
    fn register(window: &NSWindow) -> (Self, async_channel::Receiver<()>) {
        let (tx, rx) = async_channel::bounded(1);
        let block = block2::RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| {
            let _ = tx.try_send(());
        });
        // SAFETY: 通知对象是当前 NSWindow，使用通知发送线程，回调只持有线程安全的发送端。
        let token = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(NSWindowDidExitFullScreenNotification),
                Some(window),
                None,
                &block,
            )
        };
        (Self(token), rx)
    }
}

impl Drop for ExitObserver {
    fn drop(&mut self) {
        // SAFETY: 此令牌由上方同一个通知中心返回，随观察任务结束且只注销一次。
        unsafe { NSNotificationCenter::defaultCenter().removeObserver((*self.0).as_ref()) };
    }
}

struct Geometry {
    frame: CGRect,
    minimum: CGSize,
    level: NSWindowLevel,
}

impl Geometry {
    fn apply(self, window: Retained<NSWindow>, cx: &App) {
        // setFrame 会同步回调 GPUI 的 resize，和 GPUI 自身一样在当前事件结束后执行。
        cx.foreground_executor()
            .spawn(async move {
                if window.isVisible() {
                    window.setContentMinSize(self.minimum);
                    window.setLevel(self.level);
                    window.setFrame_display(self.frame, true);
                }
            })
            .detach();
    }
}

pub(super) struct MiniWindow {
    window: Retained<NSWindow>,
    previous: Geometry,
    pub(super) hovered: bool,
    #[cfg(feature = "ui-checks")]
    pub(super) test_pointer: Option<CGPoint>,
    _tracking: gpui::Task<()>,
}

impl MiniWindow {
    pub(super) fn contains_pointer(&self) -> bool {
        let Some(view) = self.window.contentView() else {
            return false;
        };
        let point = self.window.mouseLocationOutsideOfEventStream();
        #[cfg(feature = "ui-checks")]
        let point = self.test_pointer.unwrap_or(point);
        let local = view.convertPoint_fromView(point, None);
        self.window.isVisible()
            && !self.window.isMiniaturized()
            && view.mouse_inRect(local, view.visibleRect())
    }
}

impl Player {
    pub(super) fn exit_mini(&mut self, w: &Window, cx: &App) {
        self.pending_mini = None;
        if let Some(mini) = self.mini.take() {
            mini.previous.apply(mini.window, cx);
            self.hide_titlebar(false, w);
        }
    }

    pub(super) fn toggle_mini(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.show_info = false;
        if self.mini.is_some() || self.pending_mini.is_some() {
            self.exit_mini(w, cx);
        } else if w.is_fullscreen() {
            let Ok(window) = native_window(w) else {
                return;
            };
            let (observer, exited) = ExitObserver::register(&window);
            w.toggle_fullscreen();
            self.pending_mini = Some(cx.spawn_in(w, async move |this, cx| {
                let finished = exited
                    .recv()
                    .with_timeout(Duration::from_secs(5), cx.background_executor())
                    .await;
                drop(observer);
                let _ = this.update_in(cx, |player, w, cx| {
                    if matches!(finished, Ok(Ok(()))) && !w.is_fullscreen() {
                        player.enter_mini(w, cx);
                    }
                    player.pending_mini = None;
                    cx.notify();
                });
            }));
        } else {
            self.enter_mini(w, cx);
        }
    }

    fn enter_mini(&mut self, w: &Window, cx: &mut Context<Self>) {
        let window = match native_window(w) {
            Ok(window) => window,
            Err(err) => {
                eprintln!("无法进入小窗模式，{err}");
                return;
            }
        };
        let previous = Geometry {
            frame: window.frame(),
            minimum: window.contentMinSize(),
            level: window.level(),
        };
        let visible = window.screen().map_or(previous.frame, |s| s.visibleFrame());
        let aspect = self
            .picture
            .as_ref()
            .map_or(16. / 9., |p| f64::from(p.aspect));
        self.hide_titlebar(true, w);
        Geometry {
            frame: placement(visible, aspect),
            minimum: MINIMUM,
            level: NSFloatingWindowLevel,
        }
        .apply(window.clone(), cx);
        // 播放时每次画面刷新都会命中测试。暂停或播放结束后仍要响应鼠标移入移出。
        // 仅在进出边界时更新 UI，退出小窗后 Task 随状态一起释放。
        let tracking = cx.spawn_in(w, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                if this
                    .update_in(cx, |player, _, cx| {
                        if let Some(mini) = &player.mini
                            && mini.hovered != mini.contains_pointer()
                        {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        self.mini = Some(MiniWindow {
            window,
            previous,
            hovered: false,
            _tracking: tracking,
            #[cfg(feature = "ui-checks")]
            test_pointer: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_window_uses_visible_area_of_video_display() {
        let screen = CGRect::new(CGPoint::new(-1440., 75.), CGSize::new(1440., 800.));
        assert_eq!(
            placement(screen, 16. / 9.),
            CGRect::new(CGPoint::new(-472., 99.), CGSize::new(448., 252.))
        );
        let portrait = placement(screen, 9. / 16.);
        assert_eq!(portrait.size.height, 456.);
        assert!((portrait.size.width - portrait.size.height * 9. / 16.).abs() <= 0.5);
    }

    #[test]
    fn very_wide_video_keeps_controls_accessible() {
        let visible = CGRect::new(CGPoint::new(0., 0.), CGSize::new(408., 275.));
        let frame = placement(visible, 4.);
        assert_eq!(frame.size, CGSize::new(360., MINIMUM.height));
        assert_eq!(frame.origin, CGPoint::new(24., 24.));
    }
}
