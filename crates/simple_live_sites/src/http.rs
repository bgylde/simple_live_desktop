//! 目标站、路径和来源由适配器提供。GET 与站内表单请求共用响应上限及取消逻辑。
use crate::{SiteError, SiteResult};
use reqwest::{Client, Url, header, redirect, retry};
use serde_json::Value;
use std::{
    io::Read,
    pin::pin,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::{runtime::Builder, time::timeout};

pub(super) const USER_AGENT: &str = concat!(
    "simple_live_desktop/",
    env!("CARGO_PKG_VERSION_MAJOR"),
    ".",
    env!("CARGO_PKG_VERSION_MINOR")
);
const MAX_RESPONSE: usize = 2 * 1024 * 1024;
pub(super) const DEADLINE: Duration = Duration::from_secs(8);
const POLL: Duration = Duration::from_millis(20);

/// 适配器已核对初始域名。四站的鉴权在取流接口完成，媒体请求只携带公开请求头，
/// 当前没有需要跨域转交 Cookie 或 Authorization 的媒体主机。
pub(super) fn media_stream(data: &Value) -> SiteResult<player_net::LiveStream> {
    let bytes = serde_json::to_vec(data).map_err(|_| SiteError::Malformed)?;
    let stream = player_net::LiveStream::from_json(&bytes)
        .and_then(|s| s.with_site_redirects(&[]))
        .map_err(|_| SiteError::Malformed)?;
    if stream.expired() {
        return Err(SiteError::Expired);
    }
    Ok(stream)
}

pub(super) fn check(cancel: &AtomicBool) -> SiteResult<()> {
    if cancel.load(Ordering::Acquire) {
        Err(SiteError::Cancelled)
    } else {
        Ok(())
    }
}

pub(super) fn network(error: reqwest::Error) -> SiteError {
    if error.is_timeout() {
        SiteError::Timeout
    } else {
        SiteError::Network
    }
}

pub(super) fn status(code: u16) -> SiteResult<()> {
    Err(match code {
        200 => return Ok(()),
        301..=399 | 401 | 403 | 412 | 444 => SiteError::Forbidden,
        404 => SiteError::NotFound,
        408 | 504 => SiteError::Timeout,
        410 => SiteError::Expired,
        429 => SiteError::RateLimited,
        _ => SiteError::Network,
    })
}

pub(super) const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub(super) fn browser_client() -> SiteResult<Client> {
    Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .referer(false)
        .retry(retry::never())
        .http1_only()
        .timeout(DEADLINE)
        .user_agent(BROWSER_USER_AGENT)
        .build()
        .map_err(network)
}

pub(super) fn bytes_browser_with_cookie(
    endpoint: &str,
    params: &[(&str, &str)],
    referer: &'static str,
    cookie: Option<header::HeaderValue>,
    cancel: &AtomicBool,
) -> SiteResult<Vec<u8>> {
    let url = if params.is_empty() {
        Url::parse(endpoint)
    } else {
        Url::parse_with_params(endpoint, params)
    }
    .map_err(|_| SiteError::InvalidInput)?;
    if url.scheme() != "https" {
        return Err(SiteError::InvalidInput);
    }
    wait(cancel, async {
        let mut req = browser_client()?
            .get(url)
            .header(header::REFERER, referer)
            .header(header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9");
        if let Some(mut cookie) = cookie {
            cookie.set_sensitive(true);
            req = req.header(header::COOKIE, cookie);
        }
        let response = req.send().await.map_err(network)?;
        read_body(response, cancel).await
    })
}

pub(super) fn client() -> SiteResult<Client> {
    Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .referer(false)
        .retry(retry::never())
        .http1_only()
        .timeout(DEADLINE)
        .user_agent(USER_AGENT)
        .build()
        .map_err(network)
}

async fn request(
    url: Url,
    referer: &'static str,
    cookie: Option<header::HeaderValue>,
    cancel: &AtomicBool,
) -> SiteResult<Vec<u8>> {
    let mut req = client()?.get(url).header(header::REFERER, referer);
    if let Some(mut cookie) = cookie {
        cookie.set_sensitive(true);
        req = req.header(header::COOKIE, cookie);
    }
    let response = req.send().await.map_err(network)?;
    read_body(response, cancel).await
}

pub(super) async fn read_body(
    mut response: reqwest::Response,
    cancel: &AtomicBool,
) -> SiteResult<Vec<u8>> {
    check(cancel)?;
    status(response.status().as_u16())?;
    let gzip = match response.headers().get(header::CONTENT_ENCODING) {
        Some(v) if v == "gzip" => true,
        Some(v) if v != "identity" => return Err(SiteError::Malformed),
        _ => false,
    };
    let size = response.content_length().unwrap_or(0);
    if size > MAX_RESPONSE as u64 {
        return Err(SiteError::Malformed);
    }
    let mut body = Vec::with_capacity(size as usize);
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        check(cancel)?;
        if chunk.len() > MAX_RESPONSE - body.len() {
            return Err(SiteError::Malformed);
        }
        body.extend_from_slice(&chunk);
    }
    check(cancel)?;
    if gzip { gunzip(&body) } else { Ok(body) }
}

fn gunzip(body: &[u8]) -> SiteResult<Vec<u8>> {
    let mut output = Vec::new();
    flate2::read::GzDecoder::new(body)
        .take(MAX_RESPONSE as u64 + 1)
        .read_to_end(&mut output)
        .map_err(|_| SiteError::Malformed)?;
    if output.len() > MAX_RESPONSE {
        return Err(SiteError::Malformed);
    }
    Ok(output)
}

pub(super) fn wait<T>(
    cancel: &AtomicBool,
    task: impl Future<Output = SiteResult<T>>,
) -> SiteResult<T> {
    check(cancel)?;
    let runtime = Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .map_err(|_| SiteError::Network)?;
    let result = runtime.block_on(async {
        let mut pending = pin!(task);
        loop {
            check(cancel)?;
            if let Ok(value) = timeout(POLL, &mut pending).await {
                check(cancel)?;
                return value;
            }
        }
    });
    // 取消 DNS 查询时不等待系统解析器退出。
    runtime.shutdown_background();
    result
}

fn run(
    url: Url,
    referer: &'static str,
    cookie: Option<header::HeaderValue>,
    cancel: &AtomicBool,
) -> SiteResult<Vec<u8>> {
    wait(cancel, request(url, referer, cookie, cancel))
}

pub(super) fn get(
    endpoint: &str,
    params: &[(&str, &str)],
    referer: &'static str,
    cancel: &AtomicBool,
) -> SiteResult<Value> {
    get_with_cookie(endpoint, params, referer, None, cancel)
}

pub(super) fn get_with_cookie(
    endpoint: &str,
    params: &[(&str, &str)],
    referer: &'static str,
    cookie: Option<header::HeaderValue>,
    cancel: &AtomicBool,
) -> SiteResult<Value> {
    let bytes = bytes_with_cookie(endpoint, params, referer, cookie, cancel)?;
    serde_json::from_slice(&bytes).map_err(|_| SiteError::Malformed)
}

pub(super) fn bytes(
    endpoint: &str,
    params: &[(&str, &str)],
    referer: &'static str,
    cancel: &AtomicBool,
) -> SiteResult<Vec<u8>> {
    bytes_with_cookie(endpoint, params, referer, None, cancel)
}

pub(super) fn bytes_with_cookie(
    endpoint: &str,
    params: &[(&str, &str)],
    referer: &'static str,
    cookie: Option<header::HeaderValue>,
    cancel: &AtomicBool,
) -> SiteResult<Vec<u8>> {
    let url = if params.is_empty() {
        Url::parse(endpoint)
    } else {
        Url::parse_with_params(endpoint, params)
    }
    .map_err(|_| SiteError::InvalidInput)?;
    if url.scheme() != "https" {
        return Err(SiteError::InvalidInput);
    }
    run(url, referer, cookie, cancel)
}

pub(super) fn html_with_cookie(
    site: &'static str,
    room: &str,
    cookie: Option<header::HeaderValue>,
    cancel: &AtomicBool,
) -> SiteResult<String> {
    let mut url = Url::parse(site).map_err(|_| SiteError::InvalidInput)?;
    if url.scheme() != "https"
        || room.is_empty()
        || !room.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return Err(SiteError::InvalidInput);
    }
    url.set_path(room);
    String::from_utf8(run(url, site, cookie, cancel)?).map_err(|_| SiteError::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
        time::Instant,
    };

    #[test]
    fn bounded_compressed_body_rejects_invalid_and_excess_output() {
        let compressed = |bytes: &[u8]| {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(bytes).unwrap();
            encoder.finish().unwrap()
        };
        assert_eq!(gunzip(&compressed(b"{}")).unwrap(), b"{}");
        assert_eq!(gunzip(b"invalid").unwrap_err(), SiteError::Malformed);
        let too_large = compressed(&vec![0; MAX_RESPONSE + 1]);
        assert!(too_large.len() < MAX_RESPONSE);
        assert_eq!(gunzip(&too_large).unwrap_err(), SiteError::Malformed);
    }

    #[test]
    fn reject_redirects_denials_and_large_bodies() {
        assert_eq!(status(302), Err(SiteError::Forbidden));
        assert_eq!(status(412), Err(SiteError::Forbidden));
        assert_eq!(status(444), Err(SiteError::Forbidden));
        assert_eq!(status(429), Err(SiteError::RateLimited));
        let cancel = AtomicBool::new(false);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut bytes = [0; 1024];
            assert!(socket.read(&mut bytes).unwrap() > 0);
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2097153\r\n\r\n")
                .unwrap();
        });
        assert_eq!(
            run(url, "https://example.invalid/", None, &cancel),
            Err(SiteError::Malformed)
        );
        server.join().unwrap();
    }

    #[test]
    fn cancellation_interrupts_wait_for_response_headers() {
        let cancel = AtomicBool::new(false);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        thread::scope(|scope| {
            let client = scope.spawn(|| run(url, "https://example.invalid/", None, &cancel));
            let (mut socket, _) = listener.accept().unwrap();
            let mut bytes = [0; 1024];
            assert!(socket.read(&mut bytes).unwrap() > 0);
            let start = Instant::now();
            cancel.store(true, Ordering::Release);
            assert_eq!(client.join().unwrap(), Err(SiteError::Cancelled));
            assert!(start.elapsed() < Duration::from_secs(2));
        });
    }
}
