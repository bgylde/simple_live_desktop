//! 只获取公开版本信息。浏览器地址由本地白名单和严格校验的版本标签构造。
use reqwest::{Client, StatusCode, redirect};
use semver::Version;
use serde_json::Value;
use std::time::Duration;

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const ORIGINAL: &str = "xiaoyaocz/simple_live_desktop";
const RENAMED: &str = "xiaoyaocz/simple_live_app";
// 记录于改名前。名称可复用，不能单凭路径或 Location 判定仓库身份。
const REPOSITORY_ID: u64 = 1_503_085_661;
const OWNER_ID: u64 = 16_559_082;
const API: &str = "https://api.github.com/repos";
const MIRROR: &str = "https://data.jsdelivr.com/v1/packages/gh";
const MAX_BYTES: usize = 256 * 1024;
const PAGE_SIZE: usize = 8;

#[derive(Debug)]
pub(super) enum Check {
    Published(Release),
    // 仓库已核实，但未找到对应平台的安装包。镜像标签只能用作人工核对的线索。
    Manual { page: String, tag: Option<Version> },
}

#[derive(Debug)]
pub(super) struct Release {
    pub version: Version,
    pub page: String,
}

impl Release {
    pub fn newer_than(&self, current: &str) -> bool {
        Version::parse(current).is_ok_and(|v| self.version.cmp_precedence(&v).is_gt())
    }
}

fn stable(tag: &str) -> Option<Version> {
    let version = Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()?;
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

fn desktop_asset(asset: &Value, prefix: &str) -> bool {
    if asset["state"] != "uploaded" || asset["size"].as_u64().is_none_or(|n| n == 0) {
        return false;
    }
    let suffix = asset["name"].as_str().and_then(|s| s.strip_prefix(prefix));
    matches!(
        (std::env::consts::OS, std::env::consts::ARCH, suffix),
        (
            "windows",
            "x86_64",
            Some("windows-x64-setup.exe" | "windows-x64.zip")
        ) | ("macos", "aarch64", Some("macos-arm64.dmg"))
            | (
                "linux",
                "x86_64",
                Some("linux-x64.tar.gz" | "linux-x64.deb")
            )
    )
}

fn github(data: &Value, repo: &str) -> Option<Release> {
    if data["draft"].as_bool()? || data["prerelease"].as_bool()? {
        return None;
    }
    let tag = data["tag_name"].as_str()?;
    let version = stable(tag)?;
    let prefix = format!("simple_live_desktop-{version}-");
    data["assets"]
        .as_array()?
        .iter()
        .find(|asset| desktop_asset(asset, &prefix))?;
    Some(Release {
        version,
        page: format!("https://github.com/{repo}/releases/tag/{tag}"),
    })
}

fn jsdelivr(data: &Value) -> Option<Version> {
    data["versions"]
        .as_array()?
        .iter()
        .filter_map(|entry| stable(entry["version"].as_str()?))
        .max()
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

#[derive(Debug)]
enum Failure {
    Moved,
    Unavailable,
}

async fn json(client: &Client, url: &str) -> Result<Value, Failure> {
    let mut response = client
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|_| Failure::Unavailable)?;
    match response.status() {
        StatusCode::OK => {}
        StatusCode::MOVED_PERMANENTLY | StatusCode::PERMANENT_REDIRECT | StatusCode::NOT_FOUND => {
            return Err(Failure::Moved);
        }
        _ => return Err(Failure::Unavailable),
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_BYTES as u64)
    {
        return Err(Failure::Unavailable);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Failure::Unavailable)? {
        if chunk.len() > MAX_BYTES - bytes.len() {
            return Err(Failure::Unavailable);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Failure::Unavailable)
}

async fn verified(client: &Client, api: &str, repository: &str) -> Option<&'static str> {
    let repo = match repository.strip_prefix("https://github.com/")? {
        ORIGINAL => ORIGINAL,
        RENAMED => RENAMED,
        _ => return None,
    };
    let (repo, metadata) = match json(client, &format!("{api}/{repo}")).await {
        Ok(metadata) => (repo, metadata),
        Err(Failure::Moved) if repo == ORIGINAL => (
            RENAMED,
            json(client, &format!("{api}/{RENAMED}")).await.ok()?,
        ),
        Err(_) => return None,
    };
    (metadata["id"] == REPOSITORY_ID
        && metadata["owner"]["id"] == OWNER_ID
        && metadata["full_name"] == repo)
        .then_some(repo)
}

async fn latest(client: &Client, api: &str, mirror: &str, repository: &str) -> Option<Check> {
    let repo = verified(client, api, repository).await?;
    let url = format!("{api}/{repo}/releases?per_page={PAGE_SIZE}");
    if let Ok(Value::Array(rows)) = json(client, &url).await
        && let Some(release) = rows
            .iter()
            .take(PAGE_SIZE)
            .filter_map(|row| github(row, repo))
            .max_by(|a, b| a.version.cmp(&b.version))
    {
        return Some(Check::Published(release));
    }
    let tag = json(client, &format!("{mirror}/{repo}"))
        .await
        .ok()
        .and_then(|data| jsdelivr(&data));
    Some(Check::Manual {
        page: format!("https://github.com/{repo}/releases"),
        tag,
    })
}

pub(super) fn check() -> Option<Check> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let result = runtime.block_on(async { latest(&client()?, API, MIRROR, REPOSITORY).await });
    runtime.shutdown_background();
    result
}

#[cfg(test)]
pub(super) mod tests;
