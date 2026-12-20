//! 显式提交的分享文案。解析不联网，不读取剪贴板，不把文案、查询参数或片段传给站点。
use crate::{SiteError, SiteResult, http};
use reqwest::{Url, header};
use simple_live_exchange::share::{self, MAX_INPUT};
use std::{fmt, sync::atomic::AtomicBool};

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

fn parse_error(error: share::ParseError) -> SiteError {
    match error {
        share::ParseError::InvalidInput => SiteError::InvalidInput,
        share::ParseError::VerificationRequired => SiteError::VerificationRequired,
    }
}

fn from_address(parsed: share::Share) -> SiteResult<Share> {
    let target = match parsed.target {
        share::Target::Room(id) | share::Target::Reflow(id) => Target::Room(id),
        share::Target::Short(url) => {
            Target::Short(Url::parse(&url).map_err(|_| SiteError::InvalidInput)?)
        }
    };
    Ok(Share {
        site: parsed.site,
        target,
    })
}

/// 提取唯一的直播间链接。普通关键词和裸房号返回 None。
pub fn parse(text: &str) -> SiteResult<Option<Share>> {
    share::parse(text)
        .map_err(parse_error)?
        .map(from_address)
        .transpose()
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
        let next = share::redirect(location)
            .map_err(parse_error)
            .and_then(from_address)
            .map_err(|e| match e {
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
