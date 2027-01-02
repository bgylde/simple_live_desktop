//! 虎牙公开房间的 Web FLV 参数模板。参照 AllLive.Core/Huya.cs 的
//! BuildAntiCode 和 Rotl64。只用当前房间响应里的频道号、模板与有效期。
//! 已完成的地址原样使用，不修改权限、过期时间或登录态。
use crate::{SiteError, SiteResult};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::Url;
use std::collections::BTreeMap;

pub(super) fn expand(
    url: &mut Url,
    stream: &str,
    channel: Option<u64>,
    millis: u64,
) -> SiteResult<()> {
    let mut fields = BTreeMap::new();
    for (key, value) in url.query_pairs().take(33) {
        if fields.len() == 32 || fields.insert(key, value).is_some() {
            return Err(SiteError::Malformed);
        }
    }
    let Some(fm) = fields.get("fm") else {
        return Ok(());
    };
    if fields.contains_key("seqid") {
        return Ok(());
    }
    let t = fields.get("t").map(AsRef::as_ref).unwrap_or("0");
    if t.is_empty() || t.len() > 8 || !t.bytes().all(|b| b.is_ascii_digit()) {
        return Err(SiteError::Unsupported);
    }
    let channel = channel.filter(|n| *n > 0).ok_or(SiteError::Malformed)?;
    let param = |k: &str| {
        fields
            .get(k)
            .filter(|s| !s.is_empty())
            .ok_or(SiteError::Malformed)
    };
    let ctype = param("ctype")?;
    let expiry = param("wsTime")?;
    let fs = param("fs")?;
    let decoded = STANDARD
        .decode(fm.replace(' ', "+"))
        .map_err(|_| SiteError::Malformed)?;
    let prefix = std::str::from_utf8(&decoded)
        .ok()
        .and_then(|s| s.strip_suffix("_$0_$1_$2_$3"))
        .filter(|p| {
            !p.is_empty() && p.len() <= 128 && p.is_ascii() && !p.chars().any(char::is_control)
        })
        .ok_or(SiteError::Unsupported)?;
    let seq = millis.checked_add(channel).ok_or(SiteError::Malformed)?;
    let rotated = (channel & !0xffff_ffff) | u64::from((channel as u32).rotate_left(8));
    let tag = md5::compute(format!("{seq}|{ctype}|{t}"));
    let value = md5::compute(format!("{prefix}_{rotated}_{stream}_{tag:x}_{expiry}"));
    let mut result = url.clone();
    result.set_query(None);
    {
        let mut pairs = result.query_pairs_mut();
        pairs
            .append_pair("wsSecret", &format!("{value:x}"))
            .append_pair("wsTime", expiry)
            .append_pair("seqid", &seq.to_string())
            .append_pair("ctype", ctype)
            .append_pair("ver", "1")
            .append_pair("fs", fs)
            .append_pair("fm", &fm.replace(' ', "+"))
            .append_pair("t", t)
            .append_pair("u", &rotated.to_string())
            .append_pair("codec", "264");
        // 透传 txyp / sphdcdn / sv 等扩展参数，跳过已重算与 ratio 字段。
        for (key, value) in &fields {
            if matches!(
                key.as_ref(),
                "wsSecret"
                    | "wsTime"
                    | "seqid"
                    | "ctype"
                    | "ver"
                    | "fs"
                    | "fm"
                    | "t"
                    | "u"
                    | "codec"
                    | "ratio"
            ) {
                continue;
            }
            if key.len() <= 32
                && value.len() <= 256
                && key.bytes().all(|b| b.is_ascii_graphic())
                && !value.chars().any(char::is_control)
            {
                pairs.append_pair(key, value);
            }
        }
    }
    *url = result;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(template: &str) -> Url {
        let mut url = Url::parse(
            "https://fixture.invalid/video.flv?wsSecret=dummy&wsTime=f4865700&ctype=web&fs=test",
        )
        .unwrap();
        url.query_pairs_mut()
            .append_pair("fm", &STANDARD.encode(template));
        url
    }

    #[test]
    fn public_web_template_binds_channel_stream_and_time() {
        let mut url = fixture("fixture_$0_$1_$2_$3");
        expand(&mut url, "demo", Some(0x101020304), 100).unwrap();
        let fields: BTreeMap<_, _> = url.query_pairs().collect();
        assert_eq!(fields["wsTime"], "f4865700");
        assert_eq!(fields["u"], 0x102030401_u64.to_string());
        assert_eq!(fields["seqid"], (0x101020304_u64 + 100).to_string());
        assert_eq!(fields["codec"], "264");
        assert_eq!(fields["wsSecret"], "2e89d37d7ffdced954b12061b2f61b37");
        let original = url.clone();
        expand(&mut url, "demo", Some(3), 999).unwrap();
        assert_eq!(url, original);
    }

    #[test]
    fn public_web_template_preserves_extra_params_and_platform_type() {
        let mut url = Url::parse(
            "https://fixture.invalid/video.flv?wsSecret=dummy&wsTime=f4865700&ctype=huya_live&fs=bgct&txyp=1&t=102&ratio=2000",
        )
        .unwrap();
        url.query_pairs_mut()
            .append_pair("fm", &STANDARD.encode("fixture_$0_$1_$2_$3"));
        expand(&mut url, "demo", Some(0x101020304), 100).unwrap();
        let fields: BTreeMap<_, _> = url.query_pairs().collect();
        assert_eq!(fields["t"], "102");
        assert_eq!(fields["txyp"], "1");
        assert!(!fields.contains_key("ratio"));
        assert_eq!(fields["codec"], "264");
    }

    #[test]
    fn rejects_unrecognized_templates_duplicates_and_overflow() {
        let mut url = fixture("fixture_$0_$1_$2");
        assert_eq!(
            expand(&mut url, "demo", Some(1), 100),
            Err(SiteError::Unsupported)
        );
        let mut url = fixture("fixture_$0_$1_$2_$3");
        assert_eq!(
            expand(&mut url, "demo", Some(u64::MAX), 100),
            Err(SiteError::Malformed)
        );
        url.query_pairs_mut().append_pair("wsTime", "0");
        assert_eq!(
            expand(&mut url, "demo", Some(1), 100),
            Err(SiteError::Malformed)
        );
    }
}
