//! 只消费房间响应里的完整访客推送 URL。没有 URL 时不拼接参数、不请求外部签名。
use super::{SiteError, SiteResult, Value, check_access, number, positive};
use std::{fmt, sync::Arc};

/// 访客握手材料仅供本次播放使用。避免在日志、持久化数据或普通房间信息中暴露查询串。
#[derive(Clone)]
pub struct DouyinChat(Arc<str>);

impl fmt::Debug for DouyinChat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DouyinChat([redacted])")
    }
}

impl DouyinChat {
    /// 仅接受已知推送主机。保持地址字节不变，禁止重定向和自带身份凭据。
    pub fn new(room: &str, raw: &str) -> SiteResult<Self> {
        positive(room)?;
        if room.starts_with('0') {
            return Err(SiteError::InvalidInput);
        }
        if raw.len() > 8192
            || !raw
                .bytes()
                .all(|b| b.is_ascii_graphic() && !matches!(b, b'#' | b'\\'))
        {
            return Err(SiteError::Forbidden);
        }
        let (host, query) = raw
            .strip_prefix("wss://")
            .and_then(|s| s.split_once("/webcast/im/push/v2/?"))
            .ok_or(SiteError::Forbidden)?;
        if !matches!(
            host,
            "webcast3-ws-web-lq.douyin.com"
                | "webcast5-ws-web-lf.douyin.com"
                | "webcast100-ws-web-lq.douyin.com"
                | "webcast100-ws-web-hl.douyin.com"
                | "webcast100-ws-web-lf.douyin.com"
        ) {
            return Err(SiteError::Forbidden);
        }
        let mut bound = false;
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=').ok_or(SiteError::Forbidden)?;
            if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return Err(SiteError::Forbidden);
            }
            match key.to_ascii_lowercase().as_str() {
                "cookie"
                | "authorization"
                | "sessionid"
                | "sessionid_ss"
                | "access_token"
                | "refresh_token"
                | "sid_guard"
                | "passport_csrf_token"
                | "password"
                | "ttwid" => return Err(SiteError::Forbidden),
                "room_id" => {
                    if bound || key != "room_id" || value != room {
                        return Err(SiteError::InvalidInput);
                    }
                    bound = true;
                }
                _ => {}
            }
        }
        if !bound {
            return Err(SiteError::InvalidInput);
        }
        Ok(Self(raw.into()))
    }

    /// 供只读 WSS 连接器直接握手。不要输出或持久化返回值。
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub(super) fn from_room(info: &Value) -> Option<Self> {
        let room = &info["room"];
        if number(&room["status"]) != Some(2) {
            return None;
        }
        // web_rid 是稳定的房间主页编号。推送地址必须绑定本场直播的内部 ID。
        let id = room["id_str"].as_str()?;
        let expected = positive(id).ok()?;
        if !room["id"].is_null() && number(&room["id"]) != Some(expected) {
            return None;
        }
        let mut endpoint = None;
        // 只查当前 roomInfo 的明确连接字段。不能扫描整页、任意文本、用户签名或相关推荐。
        for scope in [info, room, &info["im_info"], &room["im_info"]] {
            check_access(scope).ok()?;
            if !scope["room_id"].is_null() && number(&scope["room_id"]) != Some(expected) {
                return None;
            }
            for key in [
                "im_push_url",
                "websocket_url",
                "webSocketUrl",
                "ws_url",
                "push_url",
            ] {
                let Some(raw) = scope[key].as_str().filter(|s| s.starts_with("wss://")) else {
                    continue;
                };
                if endpoint.is_some_and(|first| first != raw) {
                    return None;
                }
                endpoint = Some(raw);
            }
        }
        Self::new(id, endpoint?).ok()
    }
}
