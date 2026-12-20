//! 斗鱼网页取流接口的浏览器请求头和账号 Cookie。
//! 请求头不会改变 rustls 的 TLS 指纹或协商能力。
use super::cookie;
use crate::{SiteError, SiteResult, http};
use reqwest::{
    Client,
    header::{self, HeaderMap, HeaderValue},
    redirect, retry,
};

pub(super) const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
     AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

fn build(cookie: Option<&str>) -> SiteResult<Client> {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::ACCEPT,
        HeaderValue::from_static("application/json, text/plain, */*"),
    );
    headers.insert(
        header::ACCEPT_LANGUAGE,
        HeaderValue::from_static("zh-CN,zh;q=0.9"),
    );
    if let Some(cookie) = cookie {
        let mut value = HeaderValue::from_str(cookie).map_err(|_| SiteError::Malformed)?;
        value.set_sensitive(true);
        headers.insert(header::COOKIE, value);
    }
    Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .referer(false)
        .retry(retry::never())
        .http1_only()
        .timeout(http::DEADLINE)
        .user_agent(USER_AGENT)
        .default_headers(headers)
        .build()
        .map_err(http::network)
}

pub(super) fn playback_client() -> SiteResult<(Client, Option<String>)> {
    // 用户可能同时更换凭据，设备标识和请求头必须取自同一次读取。
    match cookie::snapshot() {
        Some(cookie) => Ok((build(Some(&cookie.header))?, cookie.device)),
        None => Ok((build(None)?, None)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::atomic::AtomicBool,
        thread,
    };

    #[test]
    fn playback_requests_use_browser_headers_and_the_saved_cookie() {
        assert!(USER_AGENT.starts_with("Mozilla/5.0 "));
        // RequestBuilder::build 不包含客户端 default_headers；用本地回环只观察请求头。
        let anonymous = request_headers(build(None).unwrap()).to_ascii_lowercase();
        assert!(anonymous.starts_with("get / http/1.1\r\n"));
        assert!(anonymous.contains(&format!(
            "\r\nuser-agent: {}\r\n",
            USER_AGENT.to_ascii_lowercase()
        )));
        assert!(anonymous.contains("\r\naccept: application/json, text/plain, */*\r\n"));
        assert!(!anonymous.contains("\r\ncookie:"));

        let signed_in =
            request_headers(build(Some("acf_uid=42; acf_auth=x")).unwrap()).to_ascii_lowercase();
        assert!(signed_in.contains("\r\ncookie: acf_uid=42; acf_auth=x\r\n"));
    }

    fn request_headers(client: Client) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut bytes = [0; 2048];
            let read = socket.read(&mut bytes).unwrap();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
            String::from_utf8_lossy(&bytes[..read]).into_owned()
        });
        let cancel = AtomicBool::new(false);
        http::wait(&cancel, async {
            let response = client.get(&url).send().await.map_err(http::network)?;
            http::status(response.status().as_u16())?;
            response.bytes().await.map_err(http::network)?;
            Ok(())
        })
        .unwrap();
        server.join().unwrap()
    }
}
