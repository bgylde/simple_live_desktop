//! 抖音公开房间的一次性访客上下文。仅允许一个 ttwid，来自本次响应或用户显式配置。
use super::{WEB, check_access, embedded, http, number, positive};
use crate::{SiteError, SiteResult};
use reqwest::{
    Client,
    header::{self, HeaderMap, HeaderValue},
};
use serde_json::Value;
use std::{fmt, sync::atomic::AtomicBool};

const FETCH: &str = "https://live.douyin.com/webcast/im/fetch/";

#[derive(Clone)]
pub struct DouyinGuest {
    room: u64,
    visitor: u64,
    cookie: HeaderValue,
    client: Client,
}

impl fmt::Debug for DouyinGuest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DouyinGuest([redacted])")
    }
}

fn session_cookie(headers: &HeaderMap) -> Option<HeaderValue> {
    let mut values = headers.get_all(header::SET_COOKIE).iter().filter_map(|v| {
        v.to_str()
            .ok()?
            .split(';')
            .next()?
            .trim()
            .strip_prefix("ttwid=")
    });
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    visitor_cookie(value)
}

pub(super) fn visitor_cookie(value: &str) -> Option<HeaderValue> {
    if value.is_empty()
        || value.len() > 1024
        || !value
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"\";,\\ ".contains(&b))
    {
        return None;
    }
    let raw = zeroize::Zeroizing::new(format!("ttwid={value}"));
    let mut cookie = HeaderValue::from_str(&raw).ok()?;
    cookie.set_sensitive(true);
    Some(cookie)
}

pub(super) fn page(
    id: &str,
    cancel: &AtomicBool,
    visitor: Option<&HeaderValue>,
) -> SiteResult<(String, Option<HeaderValue>)> {
    positive(id)?;
    http::wait(cancel, async {
        let mut request = http::browser_client()?
            .get(format!("{WEB}{id}"))
            .header(header::REFERER, WEB)
            .header(header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9");
        if let Some(cookie) = visitor {
            request = request.header(header::COOKIE, cookie.clone());
        }
        let response = request.send().await.map_err(http::network)?;
        let cookie = visitor
            .cloned()
            .or_else(|| session_cookie(response.headers()));
        let bytes = http::read_body(response, cancel).await?;
        Ok((
            String::from_utf8(bytes).map_err(|_| SiteError::Malformed)?,
            cookie,
        ))
    })
}

impl DouyinGuest {
    pub(super) fn from_page(
        doc: &str,
        info: &Value,
        cookie: HeaderValue,
        allow_logged_in: bool,
    ) -> Option<Self> {
        let room = &info["room"];
        let id = positive(room["id_str"].as_str()?).ok()?;
        if number(&room["status"]) != Some(2)
            || (!room["id"].is_null() && number(&room["id"]) != Some(id))
        {
            return None;
        }
        for scope in [info, room, &info["im_info"], &room["im_info"]] {
            check_access(scope).ok()?;
            if !scope["room_id"].is_null() && number(&scope["room_id"]) != Some(id) {
                return None;
            }
            // 如果页面提供了推送配置但未通过校验，不以另一种连接方式覆盖它。
            if [
                "im_push_url",
                "websocket_url",
                "webSocketUrl",
                "ws_url",
                "push_url",
            ]
            .iter()
            .any(|key| scope[*key].as_str().is_some_and(|s| !s.is_empty()))
            {
                return None;
            }
        }
        let user = embedded(doc, "userStore").ok()?;
        let odin = &user["odin"];
        let is_logged_in =
            number(&odin["is_login"]).is_some_and(|v| v != 0) || odin["is_login"] == true;
        if is_logged_in && !allow_logged_in {
            return None;
        }
        let visitor = positive(odin["user_unique_id"].as_str()?).ok()?;
        Some(Self {
            room: id,
            visitor,
            cookie,
            client: http::client().ok()?,
        })
    }

    /// 只接受上一次响应中的游标。调用方取消 future 即可中止当前读操作。
    pub async fn fetch(&self, cursor: &str, extension: &str) -> SiteResult<Vec<u8>> {
        if [cursor, extension]
            .iter()
            .any(|s| s.len() > 4096 || s.chars().any(char::is_control))
        {
            return Err(SiteError::InvalidInput);
        }
        // 字段与 rust-srec 的公开 IM 握手及原房间协议对照。不携带用户账号及其他 Cookie。
        let response = self
            .client
            .get(FETCH)
            .header(header::REFERER, WEB)
            .header(header::COOKIE, self.cookie.clone())
            .header(
                header::ACCEPT,
                "application/protobuffer, application/octet-stream, */*",
            )
            .header(header::ACCEPT_ENCODING, "gzip")
            .query(&[
                ("aid", "6383"),
                ("app_name", "douyin_web"),
                ("live_id", "1"),
                ("device_platform", "web"),
                ("language", "zh-CN"),
                ("browser_language", "zh-CN"),
                ("browser_platform", "Win32"),
                ("browser_name", "simple_live_desktop"),
                ("browser_version", "0.1"),
                ("room_id", self.room.to_string().as_str()),
                ("resp_content_type", "protobuf"),
                ("did_rule", "3"),
                ("fetch_rule", "1"),
                ("endpoint", "live_pc"),
                ("support_wrds", "1"),
                ("user_unique_id", self.visitor.to_string().as_str()),
                ("im_path", "/webcast/im/fetch/"),
                ("cursor", cursor),
                ("internal_ext", extension),
                ("last_rtt", "0"),
                ("version_code", "180800"),
            ])
            .send()
            .await
            .map_err(http::network)?;
        http::status(response.status().as_u16())?;
        let mime = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').next());
        if !matches!(
            mime,
            Some("application/protobuffer" | "application/protobuf" | "application/octet-stream")
        ) {
            return Err(SiteError::Forbidden);
        }
        http::read_body(response, &AtomicBool::new(false)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_is_scoped_redacted_and_bound_to_live_room() {
        let mut headers = HeaderMap::new();
        headers.append(
            header::SET_COOKIE,
            HeaderValue::from_static("sessionid=test; Path=/"),
        );
        assert!(session_cookie(&headers).is_none());
        headers.append(
            header::SET_COOKIE,
            HeaderValue::from_static("ttwid=public-test; Path=/; Secure"),
        );
        let cookie = session_cookie(&headers).unwrap();
        assert!(cookie.is_sensitive());
        assert_eq!(cookie, "ttwid=public-test");
        let doc = r#"self.__pace_f.push([1,"2:{\"userStore\":{\"odin\":{\"is_login\":0,\"user_unique_id\":\"41\"}}}"])"#;
        let mut info = serde_json::json!({"room":{"status":2,"id_str":"67"}});
        let read = |v: &Value| DouyinGuest::from_page(doc, v, cookie.clone(), false);
        assert_eq!(
            format!("{:?}", read(&info).unwrap()),
            "DouyinGuest([redacted])"
        );
        // 登录态页面只有在 allow_logged_in == true 时才建立抓取会话。
        let logged_doc = r#"self.__pace_f.push([1,"2:{\"userStore\":{\"odin\":{\"is_login\":1,\"user_unique_id\":\"41\"}}}"])"#;
        let clean_info = serde_json::json!({"room":{"status":2,"id_str":"67"}});
        assert!(DouyinGuest::from_page(logged_doc, &clean_info, cookie.clone(), false).is_none());
        assert!(DouyinGuest::from_page(logged_doc, &clean_info, cookie.clone(), true).is_some());
        info["im_info"] = serde_json::json!({"room_id":"89"});
        assert!(read(&info).is_none());
        info["im_info"] = serde_json::json!({"need_sign":true});
        assert!(read(&info).is_none());
        info["im_info"] = serde_json::json!({"ws_url":"wss://invalid.example"});
        assert!(read(&info).is_none());
        headers.append(header::SET_COOKIE, HeaderValue::from_static("ttwid=other"));
        assert!(session_cookie(&headers).is_none());
    }
}
