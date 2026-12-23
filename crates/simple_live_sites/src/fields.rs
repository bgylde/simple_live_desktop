use crate::{SiteError, SiteResult};
use reqwest::Url;
use serde_json::Value;

pub(crate) fn image(value: &Value, suffix: &'static str) -> Option<String> {
    let raw = value.as_str()?;
    if raw.len() > 2048 || raw.chars().any(char::is_control) {
        return None;
    }
    let mut url = if raw.starts_with("//") {
        Url::parse(&format!("https:{raw}")).ok()?
    } else {
        Url::parse(raw).ok()?
    };
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || !url.host_str()?.ends_with(suffix)
    {
        return None;
    }
    url.set_scheme("https").ok()?;
    url.set_fragment(None);
    url.set_query(None);
    Some(url.into())
}

pub(crate) fn required(value: &Value) -> SiteResult<u64> {
    number(value)
        .filter(|&n| n != 0)
        .ok_or(SiteError::Malformed)
}

pub(crate) fn number(value: &Value) -> Option<u64> {
    // 部分虎牙分区把编号写成 123.0，只接受可精确表示的非负整数。
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())
        .or_else(|| {
            let n = value.as_f64()?;
            (n.fract() == 0.0 && (0.0..9_007_199_254_740_992.0).contains(&n)).then_some(n as u64)
        })
}

/// 移动端只展示平台提供的有效开播时刻。旧接口的日期字符串使用北京时间。
pub(crate) fn live_started_at(value: &Value, live: bool) -> Option<i64> {
    if !live {
        return None;
    }
    let seconds = if let Some(timestamp) = number(value) {
        i64::try_from(timestamp).ok()?
    } else {
        let local =
            chrono::NaiveDateTime::parse_from_str(value.as_str()?, "%Y-%m-%d %H:%M:%S").ok()?;
        local.and_utc().timestamp() - 8 * 3600
    };
    (1_262_304_000..4_102_444_800)
        .contains(&seconds)
        .then_some(seconds)
}

pub(crate) fn positive(input: &str) -> SiteResult<u64> {
    simple_live_exchange::share::positive_id(input).ok_or(SiteError::InvalidInput)
}

pub(crate) fn array(value: &Value) -> SiteResult<&[Value]> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or(SiteError::Malformed)
}

pub(crate) fn page_id(page: u32) -> SiteResult<String> {
    if !(1..=10_000).contains(&page) {
        return Err(SiteError::InvalidInput);
    }
    Ok(page.to_string())
}

pub(crate) fn text(value: &Value, limit: usize) -> String {
    let Some(s) = value.as_str() else {
        return String::new();
    };
    // 搜索高亮保留匹配词。界面只显示纯文本，不解析远端样式和脚本。
    let mut tag = false;
    let plain: String = s
        .chars()
        .filter(|c| match c {
            '<' => {
                tag = true;
                false
            }
            '>' if tag => {
                tag = false;
                false
            }
            _ => {
                !tag && !c.is_control()
                    && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            }
        })
        .take(limit)
        .collect();
    plain
        .trim()
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn images_keep_only_https_and_the_expected_host_suffix() {
        assert_eq!(
            image(
                &json!("//img.hdslb.com/fixture.png?example=1#x"),
                ".hdslb.com"
            )
            .as_deref(),
            Some("https://img.hdslb.com/fixture.png")
        );
        for invalid in [
            "http://img.hdslb.com.invalid/a",
            "http://img.hdslb.com:9000/a",
            "https://user@img.hdslb.com/a",
            "file://img.hdslb.com/a",
            "http://127.0.0.1/a",
        ] {
            assert!(image(&json!(invalid), ".hdslb.com").is_none());
        }
    }
}
