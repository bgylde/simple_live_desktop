//! 桌面端独立短生命周期 WebView 登录助手。
//! 主进程通过 `--internal-web-login <site> <web|qr>` 启动本程序子进程，
//! 复用系统原生 WebView2 / WKWebView / WebKitGTK，采集必备 Cookie（含 HttpOnly）
//! 后通过匿名管道 stdout 回传并立即销毁临时目录与进程。
use simple_live_sites::{AccountError, SiteId, WebLoginSpec};
use std::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroizing;

#[cfg(windows)]
mod douyin;

pub const INTERNAL_FLAG: &str = "--internal-web-login";
const MAX_COOKIE_BYTES: usize = 16 * 1024;

// WebView2 退出后可能仍短暂占用文件。由父进程持有本次登录专用的临时目录，
// 这样即使取消时直接终止了登录子进程，也能清理该会话。
#[cfg(windows)]
struct LoginTempDir(tempfile::TempDir);

#[cfg(windows)]
impl Drop for LoginTempDir {
    fn drop(&mut self) {
        for _ in 0..10 {
            match std::fs::remove_dir_all(self.0.path()) {
                Ok(()) => return,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
            }
        }
        // TempDir 在此后再尝试一次。
    }
}

/// 仅检查导航目标是否为当前平台白名单内的 HTTPS 域名。
pub fn is_allowed_navigation(spec: &WebLoginSpec, raw_url: &str) -> bool {
    if raw_url.is_empty() || raw_url.len() > 4096 {
        return false;
    }
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        let Ok(parsed) = url::Url::parse(raw_url) else {
            return false;
        };
        parsed.scheme() == "https"
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.host_str().is_some_and(|h| spec.allows_host(h))
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = spec;
        false
    }
}

/// 由主进程在后台线程调用：启动隔离的登录子进程并等待 Cookie 或取消。
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub fn launch(
    site: SiteId,
    qr_mode: bool,
    cancel: &AtomicBool,
) -> Result<Zeroizing<Vec<u8>>, AccountError> {
    use std::{
        io::Read,
        process::{Command, Stdio},
        thread,
        time::Duration,
    };

    if cancel.load(Ordering::Acquire) {
        return Err(AccountError::Cancelled);
    }
    let exe = std::env::current_exe().map_err(|_| AccountError::Network)?;
    let mode = if qr_mode { "qr" } else { "web" };
    let mut command = Command::new(exe);
    #[cfg(windows)]
    let _session = {
        let dir = tempfile::Builder::new()
            .prefix("simple-live-web-")
            .tempdir()
            .map_err(|_| AccountError::Unsupported)?;
        command.env("TMP", dir.path()).env("TEMP", dir.path());
        LoginTempDir(dir)
    };
    let mut child = command
        .args([INTERNAL_FLAG, site.as_str(), mode])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| AccountError::Unsupported)?;

    // Windows 的匿名管道容量可能小于登录结果。立即读取，避免写入与等待退出互锁。
    let stdout = child.stdout.take().expect("piped child stdout");
    let reader = thread::spawn(move || {
        let mut buf = Zeroizing::new(Vec::new());
        stdout
            .take((MAX_COOKIE_BYTES + 1) as u64)
            .read_to_end(&mut buf)
            .map_err(|_| AccountError::Malformed)?;
        if buf.is_empty() || buf.len() > MAX_COOKIE_BYTES {
            return Err(AccountError::Malformed);
        }
        Ok(buf)
    });
    let status = loop {
        if cancel.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(AccountError::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(AccountError::Network);
            }
        }
    };

    match status.code() {
        Some(0) => reader.join().map_err(|_| AccountError::Network)?,
        Some(2) => Err(AccountError::Cancelled),
        _ => Err(AccountError::Network),
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn launch(
    _site: SiteId,
    _qr_mode: bool,
    _cancel: &AtomicBool,
) -> Result<Zeroizing<Vec<u8>>, AccountError> {
    Err(AccountError::Unsupported)
}

/// 子进程入口：打开独立临时会话 WebView 窗口完成登录并写入 stdout。
/// 退出码：0 成功，2 用户取消，1 参数或环境错误。
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub fn run_subprocess(site_arg: &str, mode_arg: &str) -> i32 {
    use std::{
        collections::BTreeMap,
        io::Write,
        time::{Duration, Instant},
    };
    use tao::{
        dpi::LogicalSize,
        event::{Event, WindowEvent},
        event_loop::{ControlFlow, EventLoop},
        window::WindowBuilder,
    };
    use wry::{NewWindowResponse, WebContext, WebViewBuilder};

    let Some(site) = SiteId::parse(site_arg) else {
        return 1;
    };
    let qr_mode = match mode_arg {
        "qr" => true,
        "web" => false,
        _ => return 1,
    };
    let spec = site.web_login_spec();
    let Ok(temp_dir) = tempfile::Builder::new()
        .prefix("simple-live-login-")
        .tempdir()
    else {
        return 1;
    };
    let mut web_context = WebContext::new(Some(temp_dir.path().to_path_buf()));
    let event_loop = EventLoop::new();
    let title = format!(
        "Simple Live · {}（{}）",
        site.display_name(),
        if qr_mode {
            "扫码登录"
        } else {
            "网页登录"
        }
    );
    let builder = WindowBuilder::new()
        .with_title(title)
        .with_inner_size(LogicalSize::new(960.0, 700.0))
        .with_min_inner_size(LogicalSize::new(480.0, 420.0));
    #[cfg(windows)]
    let compact = site == SiteId::Douyin && qr_mode;
    #[cfg(windows)]
    let builder = if compact {
        douyin::window_builder(builder)
    } else {
        builder
    };
    let Ok(window) = builder.build(&event_loop) else {
        return 1;
    };

    let start_url = if qr_mode {
        spec.qr_login_url
    } else {
        spec.login_url
    };
    let nav_spec = spec;
    let mut builder = WebViewBuilder::new_with_web_context(&mut web_context);
    if let Some(ua) = spec.user_agent {
        builder = builder.with_user_agent(ua);
    }
    let builder = builder
        .with_url(start_url)
        .with_navigation_handler(move |target| is_allowed_navigation(&nav_spec, &target))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny);

    #[cfg(windows)]
    let mut panel = compact.then(|| douyin::Panel::create(&window)).flatten();
    #[cfg(windows)]
    let webview_res = if panel.is_some() {
        builder
            .with_bounds(douyin::loading_bounds())
            .with_focused(false)
            .build_as_child(&window)
    } else {
        if compact {
            window.set_resizable(true);
            window.set_inner_size(LogicalSize::new(960., 700.));
        }
        builder.build(&window)
    };
    #[cfg(target_os = "macos")]
    let webview_res = builder.build(&window);
    #[cfg(target_os = "linux")]
    let webview_res = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        match window.default_vbox() {
            Some(vbox) => builder.build_gtk(vbox),
            None => return 1,
        }
    };
    let Ok(webview) = webview_res else {
        return 1;
    };

    let collect_cookies = |wv: &wry::WebView| -> Zeroizing<String> {
        let mut map: BTreeMap<String, Zeroizing<String>> = BTreeMap::new();
        for url in spec.cookie_urls {
            if let Ok(list) = wv.cookies_for_url(url) {
                for c in list {
                    let name = c.name().trim();
                    let val = c.value().trim();
                    if !name.is_empty() && !val.is_empty() && !map.contains_key(name) {
                        map.insert(name.to_owned(), Zeroizing::new(val.to_owned()));
                    }
                }
            }
        }
        let mut header = Zeroizing::new(String::new());
        for (k, v) in map {
            if !header.is_empty() {
                header.push_str("; ");
            }
            header.push_str(&k);
            header.push('=');
            header.push_str(v.as_str());
        }
        header
    };

    let mut ready_at: Option<Instant> = None;
    let mut next_poll = Instant::now() + Duration::from_millis(500);

    // 使用 run_return 以便 drop temp_dir 清理临时会话目录。
    use tao::platform::run_return::EventLoopExtRunReturn;
    let mut event_loop = event_loop;
    let mut exit_code = 2;
    let mut finished = false;
    let mut webview_opt = Some(webview);

    event_loop.run_return(|event, _, control_flow| {
        if finished {
            *control_flow = ControlFlow::Exit;
            return;
        }
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                exit_code = 2;
                finished = true;
                *control_flow = ControlFlow::Exit;
            }
            #[cfg(windows)]
            Event::WindowEvent {
                event: WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. },
                ..
            } => {
                if let (Some(p), Some(wv)) = (&mut panel, &webview_opt) {
                    p.resize(&window, wv);
                }
            }
            Event::MainEventsCleared => {
                let now = Instant::now();
                #[cfg(windows)]
                if let (Some(p), Some(wv)) = (&mut panel, &webview_opt)
                    && !p.update(&window, wv, now)
                {
                    finished = true;
                    *control_flow = ControlFlow::Exit;
                    return;
                }
                if let Some(deadline) = ready_at {
                    if now >= deadline {
                        if let Some(wv) = webview_opt.as_ref() {
                            let cookies = collect_cookies(wv);
                            if spec.has_required_cookies(&cookies)
                                && cookies.len() <= MAX_COOKIE_BYTES
                            {
                                let mut out = std::io::stdout().lock();
                                let ok = out.write_all(cookies.as_bytes()).is_ok()
                                    && out.flush().is_ok();
                                exit_code = if ok { 0 } else { 1 };
                                finished = true;
                                *control_flow = ControlFlow::Exit;
                                return;
                            }
                        }
                        ready_at = None;
                        next_poll = now + Duration::from_millis(500);
                    } else {
                        *control_flow = ControlFlow::WaitUntil(deadline);
                        return;
                    }
                } else if now >= next_poll {
                    if let Some(wv) = webview_opt.as_ref() {
                        let cookies = collect_cookies(wv);
                        if spec.has_required_cookies(&cookies) {
                            // 等待 400ms 让同源辅助 Cookie 落盘后再最终读取一次。
                            let deadline = now + Duration::from_millis(400);
                            ready_at = Some(deadline);
                            *control_flow = ControlFlow::WaitUntil(deadline);
                            return;
                        }
                    }
                    next_poll = now + Duration::from_millis(500);
                }
                *control_flow = ControlFlow::WaitUntil(next_poll);
            }
            _ => {
                *control_flow = ControlFlow::WaitUntil(ready_at.unwrap_or(next_poll));
            }
        }
    });

    drop(webview_opt.take());
    drop(web_context);
    drop(temp_dir);
    exit_code
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn run_subprocess(_site_arg: &str, _mode_arg: &str) -> i32 {
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_guard_allows_only_official_https_hosts() {
        for site in SiteId::ALL {
            let spec = site.web_login_spec();
            assert!(is_allowed_navigation(&spec, spec.login_url));
            assert!(!is_allowed_navigation(&spec, "http://www.bilibili.com/"));
            assert!(!is_allowed_navigation(&spec, "file:///etc/passwd"));
            assert!(!is_allowed_navigation(&spec, "javascript:alert(1)"));
            assert!(!is_allowed_navigation(&spec, "https://evil.example/"));
            assert!(!is_allowed_navigation(
                &spec,
                "https://user:pass@passport.bilibili.com/"
            ));
        }
    }

    #[test]
    fn launch_honors_pre_cancelled_token() {
        let cancel = AtomicBool::new(true);
        assert_eq!(
            launch(SiteId::Bilibili, false, &cancel).unwrap_err(),
            AccountError::Cancelled
        );
    }
}
