//! 每次启动只在主窗口检查一次。弹窗等到用户回到前台目录后再显示。
use crate::{APP_NAME, Home};
use gpui::{Context, PromptButton, PromptLevel, Window};
use release::{Check, Release};
use std::time::Duration;

mod release;

const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Default)]
pub(super) struct Updates {
    checking: bool,
    status: Option<String>,
    prompt: Option<Release>,
    manual_page: Option<String>,
}

impl Updates {
    pub fn checking(&self) -> bool {
        self.checking
    }

    pub fn status(&self) -> Option<&str> {
        self.status.as_deref()
    }

    pub fn has_prompt(&self) -> bool {
        self.prompt.is_some()
    }

    pub fn manual_page(&self) -> Option<&str> {
        self.manual_page.as_deref()
    }

    fn begin(&mut self, manual: bool, automatic: bool, offline: bool) -> bool {
        // 启动延迟内用户若已经手动检查，不再发起第二次请求。
        if offline || self.checking || (!manual && (!automatic || self.status.is_some())) {
            return false;
        }
        self.checking = true;
        self.prompt = None;
        self.manual_page = None;
        self.status = Some("正在检查新版本…".into());
        true
    }

    fn finish(&mut self, result: Option<Check>, current: &str) {
        self.checking = false;
        self.status = Some(match result {
            Some(Check::Published(release)) if release.newer_than(current) => {
                let status = format!("发现新版本 {}", release.version);
                self.prompt = Some(release);
                status
            }
            Some(Check::Published(_)) | Some(Check::UpToDate) => "未发现更新".into(),
            Some(Check::Manual { page }) => {
                self.manual_page = Some(page);
                "无法确认更新，请到发布页手动核对".into()
            }
            None => "检查失败，请手动核对官方发布页".into(),
        });
    }
}

impl Home {
    pub(super) fn schedule_update_check(&self, cx: &mut Context<Self>) {
        if self.offline || !self.prefs.auto_update_check {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |home, cx| home.check_for_updates(false, cx));
        })
        .detach();
    }

    pub(super) fn check_for_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.room_only
            || !self
                .updates
                .begin(manual, self.prefs.auto_update_check, self.offline)
        {
            return;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { release::check() })
                .await;
            let _ = this.update(cx, |home, cx| {
                if manual || home.prefs.auto_update_check {
                    home.updates.finish(result, CURRENT);
                } else {
                    home.updates = Updates::default();
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn show_update_if_ready(&mut self, window: &Window, cx: &mut Context<Self>) {
        // 仅在普通页面绘制时调用，避开播放、后台窗口和其他确认操作。
        if !self.updates.has_prompt()
            || !window.is_window_active()
            || !window.is_visible()
            || window.has_active_prompt()
            || self.importing
            || self.editing_list
            || self.exchange.busy
            || self.exchange.previewing()
            || self.form.editing()
            || self.options.is_some()
            || self.remote.field.is_some()
        {
            return;
        }
        let Some(release) = self.updates.prompt.take() else {
            return;
        };
        cx.defer_in(window, move |_, w, cx| {
            let title = format!("发现 {APP_NAME} 新版本 {}", release.version);
            let detail = if release.notes.is_empty() {
                format!("当前版本 {CURRENT}\n点击「更新」前往 GitHub 发布页下载。")
            } else {
                format!(
                    "当前版本 {CURRENT}\n\n{}\n\n点击「更新」前往 GitHub 发布页下载。",
                    release.notes
                )
            };
            let dialog = w.prompt(
                PromptLevel::Info,
                &title,
                Some(&detail),
                &[PromptButton::cancel("稍后"), PromptButton::new("更新")],
                cx,
            );
            cx.spawn(async move |this, cx| {
                if matches!(dialog.await, Ok(1)) {
                    let _ = this.update(cx, |_, cx| cx.open_url(&release.page));
                }
            })
            .detach();
        });
    }
}

#[cfg(test)]
mod tests;
