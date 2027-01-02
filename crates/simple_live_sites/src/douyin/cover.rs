//! 目录接口有时仅提供带时效参数的封面。保留完整请求，不让地址进入房间快照或缓存键。
use crate::fields::image;
use reqwest::{Client, StatusCode, Url};
use serde_json::Value;
use std::{
    hash::{BuildHasher, RandomState},
    sync::{Arc, OnceLock},
};
use zeroize::Zeroizing;

#[derive(PartialEq, Eq)]
struct Request {
    address: Zeroizing<String>,
    key: String,
}

/// 仅可供目录图片加载器使用。不实现 Debug / Display / Serialize，不公开地址。
#[derive(Clone, PartialEq, Eq)]
pub struct DirectoryCover(Arc<Request>);

impl DirectoryCover {
    fn parse(raw: &str) -> Option<Self> {
        if raw.len() > 2048
            || raw.contains(['#', '\\'])
            || raw.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return None;
        }
        let authority = raw.strip_prefix("https://")?.split('/').next()?;
        let url = Url::parse(raw).ok()?;
        let host = url.domain()?;
        if raw != url.as_str()
            || authority != host
            || !super::IMAGE_HOST_SUFFIXES
                .iter()
                .any(|suffix| host.ends_with(suffix))
            || host.split('.').any(|label| {
                label.is_empty()
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
            || url.query()?.is_empty()
            || ![".webp", ".jpg", ".jpeg", ".png", ".avif", ".image"]
                .iter()
                .any(|&ext| url.path().ends_with(ext))
        {
            return None;
        }
        for (index, (name, value)) in url.query_pairs().enumerate() {
            if index >= 24
                || name.is_empty()
                || name.chars().chain(value.chars()).any(char::is_control)
                || matches!(
                    name.to_ascii_lowercase().as_str(),
                    "cookie"
                        | "authorization"
                        | "access_token"
                        | "token"
                        | "session"
                        | "sessionid"
                        | "sessionid_ss"
                        | "sid_guard"
                        | "redirect"
                        | "redirect_uri"
                )
            {
                return None;
            }
        }
        // 进程内随机散列仅供两层图片缓存合并相同请求。更换签名可避开旧地址的失败冷却。
        static HASH: OnceLock<RandomState> = OnceLock::new();
        let id = HASH.get_or_init(RandomState::new).hash_one(raw);
        Some(Self(Arc::new(Request {
            address: Zeroizing::new(raw.to_owned()),
            key: format!("directory-{id:016x}"),
        })))
    }

    pub fn cache_key(&self) -> &str {
        &self.0.key
    }

    /// 移动端只取得图片数据，不导出带时效的请求地址。
    pub fn read_image(&self, cancel: &std::sync::atomic::AtomicBool) -> crate::SiteResult<Vec<u8>> {
        crate::http::wait(cancel, async {
            let client = crate::http::client()?;
            self.download(&client, 3 * 1024 * 1024)
                .await
                .map(|bytes| bytes.to_vec())
                .ok_or(crate::SiteError::Network)
        })
    }

    /// 使用桌面端仅限 HTTPS、禁用重定向和重试的图片客户端。不将响应或网络错误传出。
    pub async fn download(&self, client: &Client, limit: usize) -> Option<Arc<[u8]>> {
        let limit = limit.min(3 * 1024 * 1024);
        let address = self.0.address.as_str();
        let mut response = client.get(address).send().await.ok()?;
        let size = response.content_length().unwrap_or(0);
        if response.status() != StatusCode::OK
            || response.url().as_str() != address
            || size > limit as u64
        {
            return None;
        }
        let mut bytes = Vec::with_capacity(size as usize);
        while let Some(chunk) = response.chunk().await.ok()? {
            if chunk.len() > limit - bytes.len() {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        Some(bytes.into())
    }
}

pub(super) fn select(value: &Value, listing: bool) -> (String, Option<DirectoryCover>) {
    let mut temporary = None;
    if let Some(items) = value["url_list"].as_array() {
        for item in items.iter().take(8) {
            let Some(raw) = item.as_str() else { continue };
            if raw.contains('?') {
                if listing && temporary.is_none() {
                    temporary = DirectoryCover::parse(raw);
                }
            } else if let Some(url) = image(item, ".douyinpic.com") {
                return (url, None);
            }
        }
    }
    (String::new(), temporary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SAMPLE: &str =
        "https://fixture.douyinpic.com/cover.webp?x-expires=4102444800&x-signature=test%2Fabc%3D";

    #[test]
    fn preserves_exact_request_only_for_directory_and_prefers_static() {
        let value = json!({"url_list":[SAMPLE]});
        let (saved, request) = select(&value, true);
        assert!(saved.is_empty());
        let request = request.unwrap();
        assert!(request.0.address.as_str() == SAMPLE);
        let key = request.cache_key();
        assert!(
            !key.contains(['/', '?', '=']) && !key.contains("test") && !key.contains("signature")
        );
        assert!(key == DirectoryCover::parse(SAMPLE).unwrap().cache_key());
        assert!(
            key != DirectoryCover::parse(&SAMPLE.replace("test", "other"))
                .unwrap()
                .cache_key()
        );
        let (saved, request) = select(&value, false);
        assert!(saved.is_empty() && request.is_none());

        let plain = "https://fixture.douyinpic.com/plain.webp";
        let (saved, request) = select(&json!({"url_list":[SAMPLE,plain]}), true);
        assert_eq!(saved, plain);
        assert!(request.is_none());
    }

    #[test]
    fn rejects_other_hosts_credentials_modified_addresses_and_non_images() {
        for raw in [
            "http://fixture.douyinpic.com/i.webp?q=1",
            "https://fixture.douyinpic.com.evil.example/i.webp?q=1",
            "https://fixture..douyinpic.com/i.webp?q=1",
            "https://@fixture.douyinpic.com/i.webp?q=1",
            "https://x@fixture.douyinpic.com/i.webp?q=1",
            "https://fixture.douyinpic.com:9443/i.webp?q=1",
            "https://fixture.douyinpic.com/../i.webp?q=1",
            "https://fixture.douyinpic.com/i.webp?q=1#x",
            "https://fixture.douyinpic.com/i.webp?sessionid=fixture",
            "https://fixture.douyinpic.com/i.webp?na%0ame=x",
            "https://fixture.douyinpic.com/x.exe?q=.webp",
        ] {
            let (saved, request) = select(&json!({"url_list":[raw]}), true);
            assert!(saved.is_empty() && request.is_none());
        }
        assert!(DirectoryCover::parse(&format!("{SAMPLE}{}", "x".repeat(2048))).is_none());
        assert!(DirectoryCover::parse(&format!("{SAMPLE}{}", "&x=1".repeat(24))).is_none());
    }

    #[test]
    fn accepts_byteimg_avif_and_tplv_image_signed_covers() {
        assert!(
            DirectoryCover::parse(
                "https://p11-sign.douyinpic.com/demo~tplv-obj.image?x-expires=1&x-signature=2"
            )
            .is_some()
        );
        assert!(
            DirectoryCover::parse(
                "https://p3.byteimg.com/img/live-cover.avif?x-expires=1&x-signature=2"
            )
            .is_some()
        );
        assert!(DirectoryCover::parse("https://evil.example/a.avif?x=1").is_none());
    }
}
