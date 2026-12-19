use crate::{INVALID, NetError, Reject};
use reqwest::{
    Url,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, Visitor},
};
use std::{
    fmt,
    fs::File,
    io::Read,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MAX_SOURCE: u64 = 32 * 1024;
const MAX_URL: usize = 8192;

/// 单条 HTTP(S)-FLV 或 HLS 候选流。仅用户主动复制当前线路时提供地址，请求头始终留在网络模块内。
#[derive(Clone, PartialEq, Eq)]
pub struct LiveStream {
    pub(crate) url: Url,
    hls: bool,
    pub(crate) headers: HeaderMap,
    public_cdn: &'static [&'static str],
    expires_at: Option<SystemTime>,
    line_id: String,
    quality_id: String,
}

impl fmt::Debug for LiveStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LiveStream([redacted])")
    }
}

impl LiveStream {
    pub fn parse(url: &str) -> Result<Self, NetError> {
        let url = address(url, None).map_err(|_| INVALID)?;
        Ok(Self {
            hls: is_playlist(&url),
            url,
            headers: HeaderMap::new(),
            public_cdn: &[],
            expires_at: None,
            line_id: String::new(),
            quality_id: String::new(),
        })
    }

    /// 文档第 7 节的 UTF-8 JSON，expires_at 可选，单位为 Unix 秒。
    pub fn from_file(path: &Path) -> Result<Self, NetError> {
        let file = File::open(path).map_err(|_| INVALID)?;
        if !file
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= MAX_SOURCE)
        {
            return Err(INVALID);
        }
        let mut input = Vec::new();
        file.take(MAX_SOURCE + 1)
            .read_to_end(&mut input)
            .map_err(|_| INVALID)?;
        Self::from_json(&input)
    }

    /// 从内存解析站点提供的播放源，复用本地文件的大小、协议和请求头校验。
    pub fn from_json(input: &[u8]) -> Result<Self, NetError> {
        if input.len() > MAX_SOURCE as usize {
            return Err(INVALID);
        }
        let file: SourceFile =
            serde_json::from_slice(input.strip_prefix(b"\xef\xbb\xbf").unwrap_or(input))
                .map_err(|_| INVALID)?;
        if [&file.line_id, &file.quality_id]
            .iter()
            .any(|s| s.len() > 128 || s.chars().any(char::is_control))
        {
            return Err(INVALID);
        }
        let url = address(&file.url, None).map_err(|_| INVALID)?;
        let hls = match file.protocol.as_deref() {
            Some("hls") => true,
            Some("http-flv") => false,
            None => is_playlist(&url),
            _ => return Err(INVALID),
        };
        Ok(Self {
            url,
            hls,
            headers: file.headers,
            public_cdn: &[],
            expires_at: file
                .expires_at
                .map(|sec| {
                    UNIX_EPOCH
                        .checked_add(Duration::from_secs(sec))
                        .ok_or(INVALID)
                })
                .transpose()?,
            line_id: file.line_id,
            quality_id: file.quality_id,
        })
    }

    /// 显式协议优先，仅在未指定时依据 URL 的路径扩展名识别清单。
    pub fn is_hls(&self) -> bool {
        self.hls
    }

    /// 仅由站点代码为公开的 HTTPS FLV 选择固定 CDN 域。普通 URL 和 JSON
    /// 都不能开启。跨域后不再发送源请求头，包括再次跳回原域的情况。
    pub fn with_public_cdn(mut self, domains: &'static [&'static str]) -> Result<Self, NetError> {
        if self.hls
            || self.url.scheme() != "https"
            || self.url.port().is_some()
            || !self.url.path().ends_with(".flv")
            || self
                .headers
                .keys()
                .any(|key| !matches!(key.as_str(), "user-agent" | "referer"))
            || domains.is_empty()
            || domains.iter().any(|domain| {
                !domain.contains('.')
                    || domain.split('.').any(|label| {
                        label.is_empty()
                            || !label
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                    })
            })
        {
            return Err(INVALID);
        }
        self.public_cdn = domains;
        Ok(self)
    }

    pub(crate) fn redirect(&self, current: &Url, location: &str) -> Result<Url, Reject> {
        let next = address(location, Some(current))?;
        if next.origin() != current.origin() {
            if self.public_cdn.is_empty() {
                return Err(Reject::Origin);
            }
            // 跨域只接受服务器明确返回的绝对地址，不拼接上游查询串。
            absolute(location)?;
            if next.scheme() != "https" {
                return Err(Reject::Protocol);
            }
            if next.port().is_some() {
                return Err(Reject::Port);
            }
            let host = next
                .domain()
                .filter(|h| !h.split('.').any(str::is_empty))
                .ok_or(Reject::Domain)?;
            if !self.public_cdn.iter().any(|suffix| {
                host.strip_suffix(suffix)
                    .is_some_and(|prefix| prefix.len() > 1 && prefix.ends_with('.'))
            }) {
                return Err(Reject::Domain);
            }
        }
        // 显式站点模式每一跳都必须是 FLV，包括已进入边缘节点后的相对跳转。
        // 普通 URL 仍可在原站内重定向至没有扩展名的路径。
        if !self.public_cdn.is_empty() && !next.path().ends_with(".flv") {
            return Err(Reject::Path);
        }
        Ok(next)
    }

    /// 仅供用户显式复制当前播放线路。向写入器短暂借出地址，禁止将签名串用于日志或公开分享。
    pub fn copy_link_for_user(&self, write: impl FnOnce(&str) -> bool) -> bool {
        !self.expired() && write(self.url.as_str())
    }

    pub fn expired(&self) -> bool {
        self.expires_at
            .is_some_and(|expiry| SystemTime::now() >= expiry)
    }

    /// 站点提供的标识，仅用于选择候选流，不应作为日志内容。
    pub fn line_id(&self) -> &str {
        &self.line_id
    }
    pub fn quality_id(&self) -> &str {
        &self.quality_id
    }
}

fn is_playlist(url: &Url) -> bool {
    url.path()
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("m3u8"))
}

fn absolute(value: &str) -> Result<(), Reject> {
    let (scheme, rest) = value.split_once("://").ok_or(Reject::Format)?;
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        || rest
            .split(['/', '?'])
            .next()
            .is_none_or(|host| host.is_empty() || host.contains('@'))
    {
        return Err(Reject::Format);
    }
    Ok(())
}

fn address(value: &str, base: Option<&Url>) -> Result<Url, Reject> {
    if value.is_empty()
        || value.len() > MAX_URL
        || value.contains(['#', '\\'])
        || value.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(Reject::Format);
    }
    if base.is_none() {
        absolute(value)?;
    }
    let url = Url::options()
        .base_url(base)
        .parse(value)
        .map_err(|_| Reject::Format)?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Reject::Protocol);
    }
    if url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.as_str().len() > MAX_URL
    {
        return Err(Reject::Format);
    }
    if url.port() == Some(0) {
        return Err(Reject::Port);
    }
    Ok(url)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceFile {
    url: String,
    #[serde(default, deserialize_with = "headers")]
    headers: HeaderMap,
    protocol: Option<String>,
    #[serde(default)]
    line_id: String,
    #[serde(default)]
    quality_id: String,
    expires_at: Option<u64>,
}

// 直接消费 JSON 条目，避免先转 HashMap 时同名字段被覆盖。
fn headers<'de, D: Deserializer<'de>>(deserializer: D) -> Result<HeaderMap, D::Error> {
    struct Headers;
    impl<'de> Visitor<'de> for Headers {
        type Value = HeaderMap;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("HTTP headers")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<HeaderMap, A::Error> {
            let mut result = HeaderMap::new();
            while let Some((key, text)) = map.next_entry::<String, String>()? {
                let invalid = || A::Error::custom("invalid header");
                let key = HeaderName::from_bytes(key.as_bytes()).map_err(|_| invalid())?;
                if !matches!(
                    key.as_str(),
                    "user-agent" | "referer" | "origin" | "cookie" | "authorization"
                ) || result.contains_key(&key)
                    || text.is_empty()
                    || text.len() > 4096
                    || text.chars().any(char::is_control)
                {
                    return Err(invalid());
                }
                let mut value = HeaderValue::from_str(&text).map_err(|_| invalid())?;
                value.set_sensitive(true);
                result.insert(key, value);
            }
            Ok(result)
        }
    }
    deserializer.deserialize_map(Headers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Stream;
    use std::sync::Arc;

    #[test]
    fn playlist_protocol_is_path_based_or_explicit() {
        assert!(
            LiveStream::parse("https://site.invalid/v.M3U8?x=a.flv")
                .unwrap()
                .is_hls()
        );
        assert!(
            !LiveStream::parse("https://site.invalid/v.flv?x=a.m3u8")
                .unwrap()
                .is_hls()
        );
        let file =
            LiveStream::from_json(br#"{"url":"https://site.invalid/live","protocol":"hls"}"#)
                .unwrap();
        assert!(file.is_hls());
        assert!(file.with_public_cdn(&["site.invalid"]).is_err());
        assert!(
            !LiveStream::from_json(
                br#"{"url":"http://site.invalid/a.m3u8","protocol":"http-flv"}"#
            )
            .unwrap()
            .is_hls()
        );
    }

    #[test]
    fn explicit_copy_keeps_query_private_from_logs_and_excludes_headers() {
        let source=LiveStream::from_json(br#"{"url":"https://fixture.invalid/test.flv?sig=EXAMPLE","headers":{"Referer":"https://fixture.invalid/not-for-export"}}"#).unwrap();
        let mut buffer = String::new();
        assert!(source.copy_link_for_user(|value| {
            buffer.push_str(value);
            true
        }));
        assert_eq!(buffer, "https://fixture.invalid/test.flv?sig=EXAMPLE");
        assert!(!format!("{source:?}").contains("EXAMPLE"));
        assert!(!source.copy_link_for_user(|_| false));
    }

    #[test]
    fn source_file_and_expiry() {
        let path = std::env::temp_dir().join(format!("simple_live_{}.json", std::process::id()));
        let mut file = File::create_new(&path).unwrap();
        let input = br#"{"url":"http://127.0.0.1:18765/headers.flv?sig=TEST_ONLY",
            "headers":{"User-Agent":"SimpleLiveDesktopFixture/1", "Referer":"https://fixture.invalid/"},
            "protocol":"http-flv", "line_id":"local-1", "quality_id":"1080p60", "expires_at":1}"#;
        std::io::Write::write_all(&mut file, input).unwrap();
        drop(file);
        let result = LiveStream::from_file(&path);
        std::fs::remove_file(path).unwrap();
        let stream = result.unwrap();
        assert!(stream.expired());
        assert!(!stream.copy_link_for_user(|_| panic!("过期线路不得交给剪贴板")));
        assert_eq!(stream.line_id(), "local-1");
        assert_eq!(stream.quality_id(), "1080p60");
        assert_eq!(format!("{stream:#?}"), "LiveStream([redacted])");
        let error = Stream::open(&stream, Arc::default()).err().unwrap();
        assert_eq!(error.kind(), "expired");
        assert_eq!(error.code(), None);
        assert_eq!(error.to_string(), "expired");
    }

    #[test]
    fn reject_untrusted_url_and_headers() {
        for url in [
            "",
            "file:///path",
            "concat:http://example.invalid",
            "http:/host",
            "http:///host",
            "http://user:pass@host/",
            "https://@host",
            "http://a#b",
            "https://host:0",
            "http://host \r\nabc",
            "https://host\\file",
        ] {
            assert_eq!(LiveStream::parse(url), Err(INVALID));
        }
        let base = LiveStream::parse("https://127.0.0.1").unwrap();
        for url in [
            "http://127.0.0.1/",
            "//example.invalid",
            "//127.0.0.1:444",
            "file:///x",
            "https://user@127.0.0.1",
            "x\nz",
        ] {
            assert!(base.redirect(&base.url, url).is_err());
        }
        assert!(base.redirect(&base.url, "/next").is_ok());
        assert!(LiveStream::from_json(&vec![b'x'; MAX_SOURCE as usize + 1]).is_err());
        for field in [
            r#""headers":{"Host":"x"}"#,
            r#""headers":{"X-Foo":"x"}"#,
            r#""headers":{"Cookie":"a","cookie":"b"}"#,
            r#""headers":{"Cookie":"a","Cookie":"b"}"#,
            r#""headers":{"Authorization":"a\r\nb"}"#,
            r#""headers":{"Origin":"a\u0000b"}"#,
            r#""expires_at":-1"#,
            r#""protocol":"file""#,
            r#""url":"https://host""#,
            r#""foo":1"#,
        ] {
            let input = format!(r#"{{"url":"http://127.0.0.1",{field}}}"#);
            assert_eq!(LiveStream::from_json(input.as_bytes()), Err(INVALID));
        }
    }
}
