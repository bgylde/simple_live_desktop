//! 斗鱼网页取流接口的浏览器请求头和账号 Cookie。
//! 请求头不会改变 rustls 的 TLS 指纹或协商能力。
use crate::{SiteError, SiteResult, account::AccountSession, http};
use reqwest::{
    Client,
    header::{self, HeaderMap, HeaderValue},
    redirect, retry,
};

pub(super) const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
     AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

fn valid_device_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 36 && value.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn build(cookie: Option<HeaderValue>) -> SiteResult<Client> {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::ACCEPT,
        HeaderValue::from_static("application/json, text/plain, */*"),
    );
    headers.insert(
        header::ACCEPT_LANGUAGE,
        HeaderValue::from_static("zh-CN,zh;q=0.9"),
    );
    if let Some(mut value) = cookie {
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

pub(super) fn playback_client(
    session: Option<&AccountSession>,
) -> SiteResult<(Client, Option<String>)> {
    // 设备标识和请求头必须取自同一次会话读取。
    match session {
        Some(session) => {
            let cred = session.credential_snapshot()?;
            let cookie = HeaderValue::from_str(&cred.header).map_err(|_| SiteError::Malformed)?;
            let device = ["dy_did", "acf_did", "m_did"].into_iter().find_map(|key| {
                let value = cred.get(key)?;
                valid_device_id(value.as_str()).then(|| value.as_str().to_owned())
            });
            Ok((build(Some(cookie))?, device))
        }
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

        use crate::{AccountHub, AccountProfile, SiteId, account::normalize_cookie};
        let site = SiteId::Douyu;
        for (raw, device, key) in [
            (
                "acf_uid=42; acf_auth=x; acf_did=desktop",
                "desktop",
                "acf_auth=x",
            ),
            (
                "m_uid=42; acf_jwt_token=a.b.c; m_did=phone",
                "phone",
                "acf_jwt_token=a.b.c",
            ),
            (
                "m_uid=42; acf_jwt_token=a.b.c; m_did=phone; dy_did=web; dy_did=web",
                "web",
                "acf_jwt_token=a.b.c",
            ),
        ] {
            let hub = AccountHub::new();
            let session = AccountSession::new(
                site,
                AccountProfile {
                    site,
                    user_id: "42".into(),
                    display_name: "测试".into(),
                    visitor_only: false,
                    verified_at: 1,
                },
                normalize_cookie(site, raw).unwrap(),
            );
            hub.set_authenticated(session.clone());
            hub.set_authenticated(hub.session(site).unwrap());
            let (client, did) = playback_client(Some(&session)).unwrap();
            assert!(did.as_deref() == Some(device));
            let signed_in = request_headers(client);
            assert!(signed_in.contains(key));
            hub.sign_out(site);
            assert!(matches!(
                playback_client(Some(&session)),
                Err(SiteError::Expired)
            ));
        }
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
