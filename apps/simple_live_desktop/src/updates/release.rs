//! 只获取公开版本信息。浏览器目标由本地仓库地址和已验证的版本标签构造。
use reqwest::{Client, StatusCode, redirect};
use semver::Version;
use serde_json::Value;
use std::time::Duration;

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const MAX_BYTES: usize = 256 * 1024;

#[derive(Debug)]
pub(super) struct Release {
    pub version: Version,
    // jsDelivr 可能会去掉标签的 v 前缀，也不保证标签已经发布。
    github_tag: Option<String>,
}

impl Release {
    pub fn page(&self) -> String {
        match &self.github_tag {
            Some(tag) => format!("{REPOSITORY}/releases/tag/{tag}"),
            None => format!("{REPOSITORY}/releases/latest"),
        }
    }

    pub fn mirrored(&self) -> bool {
        self.github_tag.is_none()
    }

    pub fn newer_than(&self, current: &str) -> bool {
        Version::parse(current).is_ok_and(|v| self.version.cmp_precedence(&v).is_gt())
    }
}

fn stable(tag: &str) -> Option<Version> {
    let version = Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()?;
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

pub(super) fn github(data: &Value) -> Option<Release> {
    if data["draft"].as_bool()? || data["prerelease"].as_bool()? {
        return None;
    }
    let tag = data["tag_name"].as_str()?;
    Some(Release {
        version: stable(tag)?,
        github_tag: Some(tag.into()),
    })
}

fn jsdelivr(data: &Value) -> Option<Release> {
    let version = data["versions"]
        .as_array()?
        .iter()
        .filter_map(|entry| stable(entry["version"].as_str()?))
        .max()?;
    Some(Release {
        version,
        github_tag: None,
    })
}

fn client() -> Option<Client> {
    Client::builder()
        .https_only(true)
        .redirect(redirect::Policy::none())
        .user_agent(format!(
            "Simple-Live/{} ({REPOSITORY})",
            env!("CARGO_PKG_VERSION")
        ))
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(6))
        .build()
        .ok()
}

async fn json(client: &Client, url: &str) -> Option<Value> {
    let mut response = client
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await
        .ok()?;
    if response.status() != StatusCode::OK
        || response
            .content_length()
            .is_some_and(|n| n > MAX_BYTES as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > MAX_BYTES {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).ok()
}

async fn latest(client: &Client, primary: &str, mirror: &str) -> Option<Release> {
    if let Some(data) = json(client, primary).await
        && let Some(release) = github(&data)
    {
        return Some(release);
    }
    jsdelivr(&json(client, mirror).await?)
}

fn endpoints() -> Option<(String, String)> {
    let repo = REPOSITORY.strip_prefix("https://github.com/")?;
    Some((
        format!("https://api.github.com/repos/{repo}/releases/latest"),
        format!("https://data.jsdelivr.com/v1/packages/gh/{repo}"),
    ))
}

pub(super) fn check() -> Option<Release> {
    let (primary, mirror) = endpoints()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let result = runtime.block_on(async { latest(&client()?, &primary, &mirror).await });
    runtime.shutdown_background();
    result
}

#[cfg(test)]
mod tests;
