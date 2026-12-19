//! 显式提交的分享文案。解析不联网，不读取剪贴板，不把文案、查询参数或片段传给站点。
use crate::{SiteError, SiteResult, fields::positive, http};
use reqwest::{Url, header};
use std::{fmt, sync::atomic::AtomicBool};

const MAX_INPUT: usize = 8192;
const MAX_REQUESTS: usize = 3;

#[derive(Clone)]
enum Target {
    Room(String),
    Short(Url),
}

/// 仅保留站点和房号，或由已知短链域与短码重建的 HTTPS 地址。
#[derive(Clone)]
pub struct Share {
    site: &'static str,
    target: Target,
}

impl fmt::Debug for Share {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Share([redacted])")
    }
}

impl Share {
    pub fn site(&self) -> &'static str {
        self.site
    }

    pub fn room_id(&self) -> Option<&str> {
        match &self.target {
            Target::Room(id) => Some(id),
            Target::Short(_) => None,
        }
    }

    /// 短链需在后台线程调用。整个链条共用一个截止时刻，不请求最终房间页面。
    pub fn resolve(self, cancel: &AtomicBool) -> SiteResult<String> {
        http::check(cancel)?;
        let first = match self.target {
            Target::Room(id) => return Ok(id),
            Target::Short(url) => url,
        };
        http::wait(cancel, async {
            let client = http::client()?;
            tokio::time::timeout(http::DEADLINE, async {
                let mut chain = Chain::new(self.site, first);
                loop {
                    http::check(cancel)?;
                    let response = client
                        .get(chain.url.clone())
                        .send()
                        .await
                        .map_err(http::network)?;
                    http::check(cancel)?;
                    // 仅检查状态和 Location。丢弃正文，不解析中间页面或执行脚本。
                    if let Some(id) = chain.step(response.status().as_u16(), response.headers())? {
                        return Ok(id);
                    }
                }
            })
            .await
            .map_err(|_| SiteError::Timeout)?
        })
    }
}

fn separator(c: char) -> bool {
    c.is_whitespace() || "【】《》（）「」『』“”‘’：，。；！？、<>\"".contains(c)
}

/// 提取唯一的直播间链接。分享文案里的裸域名和路径补 HTTPS 后仍须通过同一白名单。
/// 普通关键词和裸房号返回 None，混合多个链接或带非法地址的文案不会落入搜索。
pub fn parse(text: &str) -> SiteResult<Option<Share>> {
    if text.len() > MAX_INPUT {
        return Err(SiteError::InvalidInput);
    }
    let mut found = None;
    for word in text.split(separator).filter(|s| !s.is_empty()) {
        let word = word.trim_end_matches([')', ']', '}', '\'', ',', '.', ';', '!']);
        let (prefix, explicit) = if let Some((before, after)) = word.split_once("://") {
            if after.contains("://") {
                return Err(SiteError::InvalidInput);
            }
            (before, true)
        } else {
            if word.starts_with("//") {
                return Err(SiteError::InvalidInput);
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
            return Err(SiteError::InvalidInput);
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

fn link(raw: &str, user_input: bool) -> SiteResult<Share> {
    let invalid = SiteError::InvalidInput;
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
                return Err(SiteError::VerificationRequired);
            }
            let site = if host == "b23.tv" {
                "bilibili"
            } else {
                "douyin"
            };
            let url = Url::parse(&format!("https://{host}/{path}")).map_err(|_| invalid)?;
            return Ok(Share {
                site,
                target: Target::Short(url),
            });
        }
        _ => return Err(invalid),
    };
    if matches!(site, "bilibili" | "douyin") || id.bytes().all(|b| b.is_ascii_digit()) {
        positive(id)?;
    }
    Ok(Share {
        site,
        target: Target::Room(id.to_owned()),
    })
}

struct Chain {
    site: &'static str,
    url: Url,
    previous: Vec<Url>,
}

impl Chain {
    fn new(site: &'static str, url: Url) -> Self {
        Self {
            site,
            url,
            previous: Vec::new(),
        }
    }

    fn step(&mut self, status: u16, headers: &header::HeaderMap) -> SiteResult<Option<String>> {
        match status {
            301 | 302 | 303 | 307 | 308 => {}
            412 => return Err(SiteError::VerificationRequired),
            _ => {
                // 短链只认重定向。返回页面时停止，不推断页面内容或尝试其它入口。
                http::status(status)?;
                return Err(SiteError::Forbidden);
            }
        }
        let mut locations = headers.get_all(header::LOCATION).iter();
        let raw = locations
            .next()
            .and_then(|v| v.to_str().ok())
            .ok_or(SiteError::Malformed)?;
        if raw.len() > MAX_INPUT || locations.next().is_some() {
            return Err(SiteError::Malformed);
        }
        // 不接受协议相对地址，绝不把响应头当成分享文案扫描。
        let relative;
        let location = if raw.starts_with('/') && !raw.starts_with("//") {
            relative = format!("{}{}", self.url.origin().ascii_serialization(), raw);
            relative.as_str()
        } else {
            raw
        };
        let next = link(location, false).map_err(|e| match e {
            SiteError::InvalidInput => SiteError::Forbidden,
            _ => e,
        })?;
        if next.site != self.site {
            return Err(SiteError::Forbidden);
        }
        match next.target {
            Target::Room(id) => Ok(Some(id)),
            Target::Short(url) => {
                if self.previous.len() + 1 >= MAX_REQUESTS
                    || self.url == url
                    || self.previous.contains(&url)
                {
                    return Err(SiteError::Malformed);
                }
                self.previous.push(std::mem::replace(&mut self.url, url));
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
mod tests;
