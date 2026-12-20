//! 解析四站分享文本和重定向地址。这里只校验格式，短链解析与单场直播号转换留给站点层。
//! 结果不保留原始文案或地址参数，不提供默认的调试输出。

pub const MAX_INPUT: usize = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    InvalidInput,
    VerificationRequired,
}

pub struct Share {
    pub site: &'static str,
    pub target: Target,
}

pub enum Target {
    Room(String),
    /// 抖音单场直播号，必须联网取得稳定的 web_rid 才能作为关注标识。
    Reflow(String),
    /// 已去除查询和片段的 HTTPS 短链。
    Short(String),
}

pub fn positive_id(input: &str) -> Option<u64> {
    if input.len() > 20 || !input.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    input.parse().ok().filter(|&id| id != 0)
}

/// 只解析 HTTPS 绝对地址，不把响应头当成分享文案，也不接受 HTTP 降级。
pub fn redirect(raw: &str) -> Result<Share, ParseError> {
    link(raw, false)
}

/// 结构化房号字段必须是完整的一条链接，不能从文案或多条地址中截取房号。
pub fn room_link(raw: &str) -> Result<Share, ParseError> {
    if raw.len() > MAX_INPUT || raw.chars().any(separator) || raw.matches("://").count() > 1 {
        return Err(ParseError::InvalidInput);
    }
    if raw.contains("://") {
        link(raw, true)
    } else {
        link(&format!("https://{raw}"), true)
    }
}

fn separator(c: char) -> bool {
    c.is_whitespace() || "【】《》（）「」『』“”‘’：，。；！？、<>\"".contains(c)
}

/// 提取唯一的直播间链接。分享文案里的裸域名和路径补 HTTPS 后仍须通过同一白名单。
/// 普通关键词和裸房号返回 None，混合多个链接或带非法地址的文案不会落入搜索。
pub fn parse(text: &str) -> Result<Option<Share>, ParseError> {
    if text.len() > MAX_INPUT {
        return Err(ParseError::InvalidInput);
    }
    let mut found = None;
    for word in text.split(separator).filter(|s| !s.is_empty()) {
        let word = word.trim_end_matches([')', ']', '}', '\'', ',', '.', ';', '!']);
        let (prefix, explicit) = if let Some((before, after)) = word.split_once("://") {
            if after.contains("://") {
                return Err(ParseError::InvalidInput);
            }
            (before, true)
        } else {
            if word.starts_with("//") {
                return Err(ParseError::InvalidInput);
            }
            let Some((authority, _)) = word.split_once(['/', '\\', '?', '#']) else {
                continue;
            };
            if !authority.contains('.') {
                continue;
            }
            (authority, false)
        };
        // 分享标题可紧接地址。不能从另一个地址、凭证或参数中截取合法的后缀。
        let start = prefix
            .char_indices()
            .rev()
            .find(|&(_, c)| "([{'".contains(c) || ('\u{3400}'..='\u{9fff}').contains(&c))
            .map_or(0, |(i, c)| i + c.len_utf8());
        if found.is_some() || word[..start].contains(['/', '\\', '@', '?', '#', ':', '=', '.']) {
            return Err(ParseError::InvalidInput);
        }
        let raw = &word[start..];
        found = Some(if explicit {
            link(raw, true)?
        } else {
            link(&format!("https://{raw}"), true)?
        });
    }
    Ok(found)
}

fn token(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && id.bytes().any(|b| b.is_ascii_alphanumeric())
}

fn link(raw: &str, user_input: bool) -> Result<Share, ParseError> {
    let invalid = ParseError::InvalidInput;
    if raw.len() > MAX_INPUT
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(invalid);
    }
    // 在 URL 规范化之前校验完整原始主机和路径。用户名、空 @、转义的分隔符、
    // 非默认端口、点路径和形似站点的后缀都不能被解析成有效的房号。
    let clean = raw.split(['?', '#']).next().ok_or(invalid)?;
    let (scheme, rest) = clean.split_once("://").ok_or(invalid)?;
    let port = if scheme.eq_ignore_ascii_case("https") {
        ":443"
    } else if user_input && scheme.eq_ignore_ascii_case("http") {
        ":80"
    } else {
        return Err(invalid);
    };
    let (authority, path) = rest.split_once('/').ok_or(invalid)?;
    let host = authority
        .strip_suffix(port)
        .unwrap_or(authority)
        .to_ascii_lowercase();
    let id = path.strip_suffix('/').unwrap_or(path);
    let (site, id) = match host.as_str() {
        "live.bilibili.com" => ("bilibili", id.strip_prefix("blanc/").unwrap_or(id)),
        "douyu.com" | "www.douyu.com" | "m.douyu.com" if token(id) => ("douyu", id),
        "huya.com" | "www.huya.com" | "m.huya.com"
            if (1..=40).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric()) =>
        {
            ("huya", id)
        }
        "live.douyin.com" => ("douyin", id),
        "webcast.amemv.com" => {
            let id = ["douyin/webcast/reflow/", "webcast/reflow/", "reflow/"]
                .into_iter()
                .find_map(|prefix| id.strip_prefix(prefix))
                .ok_or(invalid)?;
            ("douyin", id)
        }
        "b23.tv" | "v.douyin.com" if token(id) => {
            if matches!(
                id.to_ascii_lowercase().as_str(),
                "login" | "verify" | "captcha" | "challenge" | "passport"
            ) {
                return Err(ParseError::VerificationRequired);
            }
            let site = if host == "b23.tv" {
                "bilibili"
            } else {
                "douyin"
            };
            let url = format!("https://{host}/{path}");
            return Ok(Share {
                site,
                target: Target::Short(url),
            });
        }
        _ => return Err(invalid),
    };
    if matches!(site, "bilibili" | "douyin") || id.bytes().all(|b| b.is_ascii_digit()) {
        positive_id(id).ok_or(invalid)?;
    }
    Ok(Share {
        site,
        target: if host == "webcast.amemv.com" {
            Target::Reflow(id.to_owned())
        } else {
            Target::Room(id.to_owned())
        },
    })
}
