//! 仅在用户明确选择保存并自动登录后允许启动恢复。扫码帧不经文件和通用网络图片缓存。
use super::*;
use actions::Action;
use gpui::{Div, FontWeight, RenderImage, div, img};
use qrcode::{Color, QrCode};
use simple_live_sites::account::{AccountError, LoginPoll, QrLogin, Session};
use std::time::Duration;

pub(super) const RESUME: &str = "bilibili_resume_login";

pub(super) fn startup_allowed(args: &Args) -> bool {
    !args.offline && args.data.is_none() && args.room.is_none()
}

#[derive(Default)]
pub(super) struct Account {
    can_resume: bool,
    pending: Pending,
    pub session: Option<Session>,
    pub(super) demo: bool,
    qr: Option<Arc<RenderImage>>,
    state: String,
    scanning: bool,
    confirm_forget: bool,
    cursor: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Scan,
    Cancel,
    Restore,
    Save,
    SignOut,
    Forget,
    ConfirmForget,
}

impl Command {
    fn label(self) -> &'static str {
        match self {
            Self::Scan => "扫码登录",
            Self::Cancel => "取消",
            Self::Restore => "恢复登录",
            Self::Save => "保存登录",
            Self::SignOut => "退出账号",
            Self::Forget => "清除保存的登录",
            Self::ConfirmForget => "确认清除已保存的登录",
        }
    }
}

fn matrix(url: &str) -> Result<Arc<RenderImage>, AccountError> {
    let code = QrCode::new(url).map_err(|_| AccountError::Malformed)?;
    let size = code.width() + 8;
    let step = (420 / size).max(1);
    let side = (size * step) as u32;
    let pixels = image::RgbaImage::from_fn(side, side, |x, y| {
        let i = x as usize / step;
        let j = y as usize / step;
        let ink = (4..size - 4).contains(&i)
            && (4..size - 4).contains(&j)
            && code[(i - 4, j - 4)] == Color::Dark;
        let v = if ink { 0 } else { 255 };
        image::Rgba([v, v, v, 255])
    });
    Ok(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
}

impl Account {
    pub(super) fn new(default_profile: bool) -> Self {
        Self {
            can_resume: default_profile,
            ..Self::default()
        }
    }

    // 渲染、手柄和键盘共用当前可执行的操作。确认时默认选中取消，
    // 旧按钮的重复点击也不能直接提交清除。
    fn commands(&self) -> &'static [Command] {
        use Command::*;
        if self.pending.busy() {
            if self.scanning { &[Cancel] } else { &[] }
        } else if self.confirm_forget {
            &[Cancel, ConfirmForget]
        } else if self.session.is_some() {
            &[Save, SignOut, Forget]
        } else {
            &[Scan, Restore, Forget]
        }
    }

    pub(super) fn selected(&self) -> Option<Command> {
        self.commands().get(self.cursor).copied()
    }

    pub(super) fn can_cancel(&self) -> bool {
        self.commands().contains(&Command::Cancel)
    }

    // 演示卡只允许显示本地确认和取消。包括确认清除在内的真实操作一律拒绝。
    fn allows(&self, offline: bool, op: Command) -> bool {
        let enabled = if offline {
            self.demo && matches!(op, Command::Forget | Command::Cancel)
        } else {
            !self.demo
        };
        enabled && self.commands().contains(&op)
    }

    pub(super) fn move_button(&mut self, forward: bool) {
        self.cursor = if forward {
            (self.cursor + 1).min(self.commands().len().saturating_sub(1))
        } else {
            self.cursor.saturating_sub(1)
        };
    }

    pub(super) fn leave_row(&mut self) {
        self.cursor = 0;
        self.confirm_forget = false;
    }

    pub(super) fn clear(&mut self, cx: &mut App) {
        self.pending.cancel();
        self.scanning = false;
        self.leave_row();
        if let Some(qr) = self.qr.take() {
            cx.drop_image(qr, None);
        }
        self.state.clear();
    }

    pub(super) fn replace_session(&mut self, session: Session, cx: &mut App) {
        self.clear(cx);
        if let Some(previous) = self.session.replace(session) {
            previous.revoke();
        }
        self.state = "已通过局域网同步登录（仅本次会话有效，可在设置中保存）".into();
    }

    fn finish(&mut self, result: Result<Option<Session>, AccountError>, op: Command, cx: &mut App) {
        self.clear(cx);
        self.state = match result {
            Ok(Some(account)) => {
                self.session = Some(account);
                "已登录，凭据仅用于官方账号验证和获取播放线路".into()
            }
            Ok(None) => match op {
                #[cfg(target_os = "macos")]
                Command::Save => "已保存到 macOS 钥匙串",
                #[cfg(windows)]
                Command::Save => "已保存到 Windows 凭据管理器",
                #[cfg(target_os = "linux")]
                Command::Save => "已保存到系统密钥环",
                Command::ConfirmForget => "已清除保存的登录信息",
                _ => "没有保存的登录信息",
            }
            .into(),
            Err(err) => err.to_string(),
        }
    }
}

impl Home {
    pub(super) fn restore_account(&mut self, cx: &mut Context<Self>) {
        if self.offline || !self.account.can_resume || self.account.demo {
            return;
        }
        // 只恢复用户主动保存的系统凭据。验证异步执行，不阻塞首页载入，
        // 不打断已经开始的播放，也不重建进房前已有的会话。
        self.run_login(Command::Restore, cx);
    }

    pub(super) fn hide_account(&self) -> bool {
        self.offline && !self.account.demo
    }

    pub(super) fn login(&mut self, op: Command, cx: &mut Context<Self>) {
        if self.page != Page::Settings || !self.account.allows(self.offline, op) {
            return;
        }
        self.select_setting(Some(settings::Row::Account));
        self.reveal_account();
        self.run_login(op, cx);
    }

    fn run_login(&mut self, op: Command, cx: &mut Context<Self>) {
        if matches!(op, Command::SignOut | Command::ConfirmForget) && self.account.can_resume {
            self.save_setting(RESUME, "0", cx);
        }
        let account = &mut self.account;
        account.clear(cx);
        match op {
            Command::Cancel => return,
            Command::SignOut => {
                if let Some(s) = account.session.take() {
                    s.revoke();
                }
                self.resolving.cancel();
                self.notice = None;
                account.state = "已退出本次会话，已保存的登录信息可单独清除".into();
                return;
            }
            Command::Forget => {
                account.confirm_forget = true;
                return;
            }
            _ => {}
        }
        account.state = "正在处理…".into();
        account.scanning = op == Command::Scan;
        let token = account.pending.begin();
        let session = account.session.clone();
        cx.spawn(async move |this, cx| {
            let stop = token.clone();
            let result = if op == Command::Scan {
                let start = cx
                    .background_executor()
                    .spawn(async move {
                        let login = QrLogin::create(&stop)?;
                        Ok::<_, AccountError>((matrix(login.qr_url())?, login))
                    })
                    .await;
                match start {
                    Ok((frame, login)) => {
                        if token.load(Ordering::Acquire) {
                            return;
                        }
                        if this
                            .update(cx, |h, cx| {
                                h.account.qr = Some(frame);
                                h.account.state = "请使用哔哩哔哩客户端扫码并确认".into();
                                h.reveal_account();
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                        loop {
                            cx.background_executor().timer(Duration::from_secs(3)).await;
                            if token.load(Ordering::Acquire) {
                                return;
                            }
                            let query = login.clone();
                            let cancel = token.clone();
                            let poll = cx
                                .background_executor()
                                .spawn(async move { query.poll(&cancel) })
                                .await;
                            if token.load(Ordering::Acquire) {
                                return;
                            }
                            match poll {
                                Ok(LoginPoll::Waiting) => {}
                                Ok(LoginPoll::Scanned) => {
                                    let _ = this.update(cx, |h, cx| {
                                        h.account.state = "已扫码，请在手机上确认".into();
                                        cx.notify();
                                    });
                                }
                                Ok(LoginPoll::Expired) => break Err(AccountError::Expired),
                                Ok(LoginPoll::Confirmed(session)) => break Ok(Some(session)),
                                Err(e) => break Err(e),
                            }
                        }
                    }
                    Err(e) => Err(e),
                }
            } else {
                cx.background_executor()
                    .spawn(async move {
                        match op {
                            Command::Save => session
                                .ok_or(AccountError::Expired)?
                                .save(&stop)
                                .map(|_| None),
                            Command::ConfirmForget => Session::forget(&stop).map(|_| None),
                            Command::Restore => Session::restore(&stop),
                            _ => Err(AccountError::Cancelled),
                        }
                    })
                    .await
            };
            if !token.load(Ordering::Acquire) {
                let _ = this.update(cx, |h, cx| {
                    if !h.account.pending.finish(&token) {
                        return;
                    }
                    if h.account.can_resume && op == Command::Save && result.is_ok() {
                        h.save_setting(RESUME, "1", cx);
                    }
                    // 用户拒绝访问、删除了系统凭据或登录失效后，避免每次启动重复弹窗。
                    #[cfg(not(windows))]
                    if h.account.can_resume
                        && op == Command::Restore
                        && matches!(
                            &result,
                            Ok(None) | Err(AccountError::Storage | AccountError::Expired)
                        )
                    {
                        h.save_setting(RESUME, "0", cx);
                    }
                    h.account.finish(result, op, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn account_view(&self, focused: bool, cx: &Context<Self>) -> Div {
        let a = &self.account;
        let p = self.palette;
        let mut commands = div().flex().flex_wrap().gap(px(8.));
        for &op in a.commands() {
            let label = if a.scanning && op == Command::Cancel {
                "取消扫码"
            } else if op == Command::Save && a.can_resume {
                "保存并自动登录"
            } else {
                op.label()
            };
            commands = commands.child(
                self.button(label, label, Action::Account(op), cx)
                    .bg(p.selected)
                    .text_color(p.accent)
                    .border_2()
                    .border_color(gpui::rgba(0))
                    .when(focused && a.selected() == Some(op), |el| {
                        el.border_color(p.accent).aria_active_descendant()
                    })
                    .child(label),
            );
        }
        let identity = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(img(self.icons[0].clone()).size(px(36.)))
            .child(
                div()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(
                        a.session.as_ref().map_or_else(
                            || {
                                if a.demo {
                                    "哔哩哔哩 · 离线演示"
                                } else {
                                    "哔哩哔哩"
                                }
                                .to_owned()
                            },
                            |s| format!("哔哩哔哩 · {}", s.name()),
                        ),
                    ))
                    .when(a.session.is_none(), |el| {
                        el.child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.dim)
                                .child("登录后可享受高清直播"),
                        )
                    }),
            );
        div()
            .p(px(10.))
            .mb(px(8.))
            .rounded(px(4.))
            .bg(p.surface)
            .border_1()
            .border_color(if focused { p.accent } else { p.line })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap(px(8.))
                    .child(identity)
                    .child(commands),
            )
            .when(cfg!(target_os = "macos") && !a.demo, |el| {
                el.child(div().text_size(px(12.)).text_color(p.dim).child(
                    "扫码后默认仅本次登录。保存、恢复或清除登录时，系统可能请求访问钥匙串。",
                ))
            })
            .when(cfg!(target_os = "linux") && !a.demo, |el| {
                el.child(div().text_size(px(12.)).text_color(p.dim).child(
                    "扫码后默认仅本次登录。保存或恢复登录需解锁系统密钥环（Secret Service）。",
                ))
            })
            .when(!a.state.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.dim)
                        .child(a.state.clone()),
                )
            })
            .when_some(a.qr.clone(), |el, qr| {
                el.child(img(qr).size(px(210.)).mt(px(8.)))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Account, Command::*};

    #[test]
    fn startup_login_is_scoped_to_the_normal_profile() {
        use super::{Args, startup_allowed};
        assert!(startup_allowed(&Args::default()));
        for args in [
            Args {
                offline: true,
                ..Default::default()
            },
            Args {
                data: Some("isolated".into()),
                ..Default::default()
            },
            Args {
                room: Some("123".into()),
                ..Default::default()
            },
        ] {
            assert!(!startup_allowed(&args));
        }
    }

    #[test]
    fn offline_demo_can_only_show_and_cancel_confirmation() {
        let mut account = Account::default();
        assert!(!account.allows(true, Forget));
        account.demo = true;
        for confirming in [false, true] {
            account.confirm_forget = confirming;
            for op in [Scan, Restore, SignOut, Save, ConfirmForget, Forget, Cancel] {
                assert_eq!(
                    account.allows(true, op),
                    op == if confirming { Cancel } else { Forget }
                );
                assert!(!account.allows(false, op));
            }
        }
    }

    #[test]
    fn account_buttons_stop_at_edges_and_clear_needs_a_separate_choice() {
        let mut account = Account::default();
        assert_eq!(account.selected(), Some(Scan));
        account.move_button(false);
        assert_eq!(account.selected(), Some(Scan));
        account.move_button(true);
        assert_eq!(account.selected(), Some(Restore));
        account.move_button(true);
        account.move_button(true);
        assert_eq!(account.selected(), Some(Forget));
        assert!(!account.commands().contains(&ConfirmForget));

        account.leave_row();
        account.confirm_forget = true;
        assert!(account.can_cancel());
        assert!(!account.commands().contains(&Forget));
        assert_eq!(account.selected(), Some(Cancel));
        account.move_button(true);
        assert_eq!(account.selected(), Some(ConfirmForget));
        account.leave_row();
        assert_eq!(account.selected(), Some(Scan));
        assert!(!account.can_cancel());
        assert!(!account.commands().contains(&ConfirmForget));
    }

    #[test]
    fn pending_credentials_cannot_be_retriggered_and_only_scan_can_cancel() {
        let mut account = Account::default();
        let _token = account.pending.begin();
        account.move_button(true);
        assert_eq!(account.selected(), None);
        assert!(!account.can_cancel());
        account.scanning = true;
        account.move_button(true);
        assert_eq!(account.commands(), &[Cancel]);
        assert_eq!(account.selected(), Some(Cancel));
        account.leave_row();
        assert!(account.can_cancel());
    }

    #[test]
    fn local_qr_can_be_encoded() {
        assert!(super::matrix("https://example.invalid/no-login").is_ok());
    }
}
