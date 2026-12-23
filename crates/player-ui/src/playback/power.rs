//! 可见且正在播放的窗口持有显示器电源断言，暂停、隐藏或结束时释放。
//!
//! macOS 的空闲锁屏由显示器休眠触发。`NSActivityOptions::UserInitiated`
//! 本身只阻止系统空闲睡眠，不阻止显示器休眠，因此需要加上
//! `NSActivityOptions::IdleDisplaySleepDisabled`。
use gpui::ActivityGuard;
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_foundation::{NSActivityOptions, NSObjectProtocol, NSProcessInfo, NSString};

struct Activity(Retained<ProtocolObject<dyn NSObjectProtocol>>);

// SAFETY: NSProcessInfo 返回的活动令牌是线程安全的，GPUI 的 AppleActivity 也跨线程持有。
unsafe impl Send for Activity {}

impl Drop for Activity {
    fn drop(&mut self) {
        // SAFETY: self.0 来自 beginActivityWithOptions_reason，且只在 Drop 中结束一次。
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

#[derive(Default)]
pub(super) struct KeepAwake {
    activity: Option<ActivityGuard>,
}

impl KeepAwake {
    pub fn update(&mut self, wanted: bool) {
        if wanted == self.activity.is_some() {
            return;
        }
        if wanted {
            let options =
                NSActivityOptions::UserInitiated | NSActivityOptions::IdleDisplaySleepDisabled;
            let reason =
                NSString::from_str(&format!("{} 正在播放视频", simple_live_fluent::APP_NAME));
            let activity = Activity(
                NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, &reason),
            );
            self.activity = Some(ActivityGuard::new(move || drop(activity)));
        } else {
            self.activity = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_activity_is_idempotent_and_released() {
        let mut awake = KeepAwake::default();
        awake.update(false);
        assert!(awake.activity.is_none());
        awake.update(true);
        assert!(awake.activity.is_some());
        awake.update(true);
        assert!(awake.activity.is_some());
        awake.update(false);
        assert!(awake.activity.is_none());
    }
}
