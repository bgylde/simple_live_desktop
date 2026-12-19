//! 只接受哔哩哔哩公开头像。根据校验过的分片、文件名重建地址，不转发任意 URL。
use std::{fmt, sync::Arc};

#[derive(Clone, Eq, Hash, PartialEq)]
pub struct NoticeAvatar(Arc<str>);

impl fmt::Debug for NoticeAvatar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NoticeAvatar(..)")
    }
}

impl NoticeAvatar {
    /// 从 SC 的 user_info.face 提取公开图片。空值、默认占位、带令牌或非头像路径不发起请求。
    pub fn parse(raw: &str) -> Option<Self> {
        if raw.len() > 192 {
            return None;
        }
        let address = raw
            .strip_prefix("https://")
            .or_else(|| raw.strip_prefix("http://"))
            .or_else(|| raw.strip_prefix("//"))?;
        let (host, file) = address.split_once("/bfs/face/")?;
        if !matches!(host, "i0.hdslb.com" | "i1.hdslb.com" | "i2.hdslb.com") {
            return None;
        }
        let file = match file.split_once('@') {
            None => file,
            Some((base, "200w.jpg" | "100w.jpg" | "96w_96h.webp" | "96w_96h_1c_1s.webp")) => base,
            _ => return None,
        };
        let (hash, ext) = file.split_once('.')?;
        if !matches!(hash.len(), 32 | 40 | 64)
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || !matches!(ext, "jpg" | "jpeg" | "png" | "webp" | "gif")
        {
            return None;
        }
        // 与 UWP 一样请求头像缩略图。客户端仍需限制响应大小、解码尺寸，且不能跟随重定向。
        Some(Self(
            format!("https://{host}/bfs/face/{file}@200w.jpg").into(),
        ))
    }

    pub fn url(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "0123456789abcdef0123456789abcdef01234567.jpg";

    #[test]
    fn canonical_public_avatar_only_and_no_debug_identity() {
        for shard in 0..=2 {
            for scheme in ["https://", "http://", "//"] {
                let base = format!("i{shard}.hdslb.com/bfs/face/{FILE}");
                let a = NoticeAvatar::parse(&format!("{scheme}{base}")).unwrap();
                assert!(a.url() == format!("https://{base}@200w.jpg"));
                assert_eq!(NoticeAvatar::parse(a.url()).as_ref(), Some(&a));
                assert_eq!(format!("{a:?}"), "NoticeAvatar(..)");
            }
        }
    }

    #[test]
    fn no_other_authority_path_credentials_or_query() {
        for authority in [
            "i3.hdslb.com",
            "i1.hdslb.com.attacker.test",
            "i1.hdslb.com:443",
            "test@i0.hdslb.com",
            "127.0.0.1",
            "i1.hdslb.com@127.0.0.1",
            "i1.hdslb.com.",
            "i1.hdslb.com\\other",
            "i1.hdslb.com\n",
            "i1%2ehdslb.com",
        ] {
            assert!(NoticeAvatar::parse(&format!("https://{authority}/bfs/face/{FILE}")).is_none());
        }
        for suffix in [
            "?secret=token",
            "#fragment",
            "?",
            ".svg",
            "@other",
            "@200w.jpg?a=1",
            "\n",
            "/../x",
        ] {
            assert!(
                NoticeAvatar::parse(&format!("https://i0.hdslb.com/bfs/face/{FILE}{suffix}"))
                    .is_none()
            );
        }
        for path in ["bfs/live", "bfs/face/..", "bfs/face/%2f", "other/bfs/face"] {
            assert!(NoticeAvatar::parse(&format!("https://i2.hdslb.com/{path}/{FILE}")).is_none());
        }
    }
}
