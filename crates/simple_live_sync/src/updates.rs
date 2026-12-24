//! 按平台读取 `updates` 分支的更新清单，并核对 GitHub 仓库身份与对应 Release 附件。
use reqwest::{Client, StatusCode, redirect};
use semver::Version;
use serde_json::Value;
use std::time::Duration;

pub const ORIGINAL: &str = "xiaoyaocz/simple_live_desktop";
pub const RENAMED: &str = "xiaoyaocz/simple_live_app";
// 记录于改名前。名称可复用，不能单凭路径或 Location 判定仓库身份。
const REPOSITORY_ID: u64 = 1_503_085_661;
const OWNER_ID: u64 = 16_559_082;
const API: &str = "https://api.github.com/repos";
const RAW: &str = "https://raw.githubusercontent.com";
const JSDELIVR: &str = "https://cdn.jsdelivr.net/gh";
pub const MANIFEST_BRANCH: &str = "updates";
pub const MANIFEST_FILE: &str = "stable.json";
const MAX_BYTES: usize = 256 * 1024;
const MAX_NOTES_CHARS: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: Version,
    pub version_code: Option<u64>,
    pub tag: String,
    pub notes: String,
    pub page: String,
}

impl ReleaseInfo {
    pub fn newer_than(&self, current: &str) -> bool {
        Version::parse(current).is_ok_and(|v| self.version.cmp_precedence(&v).is_gt())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheck {
    UpToDate,
    Available(ReleaseInfo),
    /// 仓库身份已确认，但清单或 Release 附件无法核实。
    Manual {
        page: String,
    },
}

#[derive(Debug, Clone, Copy)]
pub enum Target<'a> {
    Desktop {
        os: &'a str,
        arch: &'a str,
        current: &'a str,
    },
    Android {
        tv: bool,
        version_code: u64,
        abis: &'a [&'a str],
    },
    Ios {
        version_code: u64,
    },
    HarmonyOs {
        version_code: u64,
        abis: &'a [&'a str],
    },
}

struct Candidate {
    version: Version,
    version_code: Option<u64>,
    tag: String,
    notes: String,
    assets: Vec<String>,
}

fn stable_version(text: &str) -> Option<Version> {
    let version = Version::parse(text).ok()?;
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

fn strict_tag(tag: &str, version: &Version) -> bool {
    let expected = version.to_string();
    tag == expected || tag == format!("v{expected}")
}

fn sanitize_notes(raw: Option<&str>) -> String {
    let Some(text) = raw else {
        return String::new();
    };
    let filtered: String = text
        .chars()
        .filter(|ch| *ch == '\n' || !ch.is_control())
        .collect();
    let trimmed = filtered.trim();
    if trimmed.chars().count() <= MAX_NOTES_CHARS {
        return trimmed.to_owned();
    }
    let mut out: String = trimmed.chars().take(MAX_NOTES_CHARS).collect();
    out.push('…');
    out
}

fn platform_spec<'a>(target: Target<'a>) -> Option<(&'static str, Vec<&'a str>)> {
    match target {
        Target::Desktop { os, arch, .. } => match (os, arch) {
            ("windows", "x86_64") => Some(("windows", vec!["x64"])),
            ("macos", "aarch64") => Some(("macos", vec!["arm64"])),
            ("linux", "x86_64") => Some(("linux", vec!["x64"])),
            _ => None,
        },
        Target::Android { tv, abis, .. } => {
            let platform = if tv { "android-tv" } else { "android" };
            let mut candidates = Vec::new();
            for abi in abis {
                if matches!(*abi, "arm64-v8a" | "armeabi-v7a" | "x86_64" | "x86")
                    && !candidates.contains(abi)
                {
                    candidates.push(*abi);
                }
            }
            if !candidates.contains(&"universal") {
                candidates.push("universal");
            }
            Some((platform, candidates))
        }
        Target::Ios { .. } => Some(("ios", vec!["arm64"])),
        Target::HarmonyOs { abis, .. } => {
            let mut candidates = Vec::new();
            for abi in abis {
                if matches!(*abi, "arm64-v8a" | "x86_64") && !candidates.contains(abi) {
                    candidates.push(*abi);
                }
            }
            if !candidates.contains(&"universal") {
                candidates.push("universal");
            }
            Some(("harmonyos", candidates))
        }
    }
}

fn valid_asset_name(platform: &str, arch: &str, version: &Version, name: &str) -> bool {
    match (platform, arch) {
        ("windows", "x64") => {
            let prefix = format!("simple_live_desktop-{version}-");
            matches!(
                name.strip_prefix(&prefix),
                Some("windows-x64-setup.exe" | "windows-x64.zip")
            )
        }
        ("macos", "arm64") => name == format!("simple_live_desktop-{version}-macos-arm64.dmg"),
        ("linux", "x64") => {
            let prefix = format!("simple_live_desktop-{version}-");
            matches!(
                name.strip_prefix(&prefix),
                Some("linux-x64.deb" | "linux-x64.tar.gz")
            )
        }
        ("android", abi) => name == format!("simple_live-{version}-android-{abi}.apk"),
        ("android-tv", abi) => name == format!("simple_live-{version}-android-tv-{abi}.apk"),
        ("ios", "arm64") => {
            name == format!("simple_live-{version}-ios-nosign.ipa")
                || name == format!("simple_live-{version}-ios.ipa")
        }
        ("harmonyos", "universal") => {
            name == format!("simple_live-{version}-harmonyos-universal.hap")
                || name == format!("simple_live-{version}-harmonyos-nosign.hap")
                || name == format!("simple_live-{version}-harmonyos.app")
        }
        ("harmonyos", abi @ ("arm64-v8a" | "x86_64")) => {
            name == format!("simple_live-{version}-harmonyos-{abi}.hap")
                || name == format!("simple_live-{version}-harmonyos-nosign.hap")
                || name == format!("simple_live-{version}-harmonyos.app")
        }
        _ => false,
    }
}

fn parse_manifest(data: &Value, target: Target<'_>) -> Option<Candidate> {
    if data["schema"].as_u64() != Some(1) {
        return None;
    }
    let (platform, arches) = platform_spec(target)?;
    let record = data["platforms"].get(platform)?;
    let version = stable_version(record["version"].as_str()?)?;
    let tag = record["tag"].as_str()?;
    if !strict_tag(tag, &version) {
        return None;
    }
    let version_code = match target {
        Target::Desktop { .. } => None,
        Target::Android { .. } | Target::Ios { .. } | Target::HarmonyOs { .. } => {
            let code = record["versionCode"].as_u64()?;
            if code < 1 {
                return None;
            }
            Some(code)
        }
    };
    let assets_map = record["assets"].as_object()?;
    let (arch, rows) = arches.into_iter().find_map(|arch| {
        let rows = assets_map.get(arch)?.as_array()?;
        (!rows.is_empty()).then_some((arch, rows))
    })?;
    let mut assets = Vec::with_capacity(rows.len());
    for entry in rows {
        let name = entry.as_str()?;
        if !valid_asset_name(platform, arch, &version, name) {
            return None;
        }
        if !assets.iter().any(|existing| existing == name) {
            assets.push(name.to_owned());
        }
    }
    Some(Candidate {
        version,
        version_code,
        tag: tag.to_owned(),
        notes: sanitize_notes(record["notes"].as_str()),
        assets,
    })
}

fn verify_release(data: &Value, candidate: &Candidate, repo: &str) -> Option<ReleaseInfo> {
    if data["draft"].as_bool()? || data["prerelease"].as_bool()? {
        return None;
    }
    if data["tag_name"].as_str()? != candidate.tag {
        return None;
    }
    let uploaded = data["assets"].as_array()?;
    let all_present = candidate.assets.iter().all(|expected| {
        uploaded.iter().any(|asset| {
            asset["name"].as_str() == Some(expected.as_str())
                && asset["state"] == "uploaded"
                && asset["size"].as_u64().is_some_and(|size| size > 0)
        })
    });
    if !all_present {
        return None;
    }
    Some(ReleaseInfo {
        version: candidate.version.clone(),
        version_code: candidate.version_code,
        tag: candidate.tag.clone(),
        notes: candidate.notes.clone(),
        page: format!("https://github.com/{repo}/releases/tag/{}", candidate.tag),
    })
}

fn is_newer(candidate: &Candidate, target: Target<'_>) -> Option<bool> {
    match target {
        Target::Desktop { current, .. } => {
            let current = Version::parse(current).ok()?;
            Some(candidate.version.cmp_precedence(&current).is_gt())
        }
        Target::Android { version_code, .. }
        | Target::Ios { version_code }
        | Target::HarmonyOs { version_code, .. } => Some(candidate.version_code? > version_code),
    }
}

fn client(user_agent: String) -> Option<Client> {
    Client::builder()
        .https_only(true)
        .redirect(redirect::Policy::none())
        .user_agent(user_agent)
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

async fn fetch_json(client: &Client, url: &str) -> Result<Value, Failure> {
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

async fn verified_repo(client: &Client, api: &str, repository: &str) -> Option<&'static str> {
    let repo = match repository.strip_prefix("https://github.com/")? {
        ORIGINAL => ORIGINAL,
        RENAMED => RENAMED,
        _ => return None,
    };
    let (repo, metadata) = match fetch_json(client, &format!("{api}/{repo}")).await {
        Ok(metadata) => (repo, metadata),
        Err(Failure::Moved) if repo == ORIGINAL => (
            RENAMED,
            fetch_json(client, &format!("{api}/{RENAMED}")).await.ok()?,
        ),
        Err(_) => return None,
    };
    (metadata["id"] == REPOSITORY_ID
        && metadata["owner"]["id"] == OWNER_ID
        && metadata["full_name"] == repo)
        .then_some(repo)
}

async fn fetch_manifest(client: &Client, raw: &str, jsdelivr: &str, repo: &str) -> Option<Value> {
    let primary = format!("{raw}/{repo}/{MANIFEST_BRANCH}/{MANIFEST_FILE}");
    if let Ok(data) = fetch_json(client, &primary).await {
        return Some(data);
    }
    let backup = format!("{jsdelivr}/{repo}@{MANIFEST_BRANCH}/{MANIFEST_FILE}");
    fetch_json(client, &backup).await.ok()
}

pub async fn check_with_endpoints(
    client: &Client,
    api: &str,
    raw: &str,
    jsdelivr: &str,
    repository: &str,
    target: Target<'_>,
) -> Option<UpdateCheck> {
    let repo = verified_repo(client, api, repository).await?;
    let manual = || UpdateCheck::Manual {
        page: format!("https://github.com/{repo}/releases"),
    };
    let Some(manifest) = fetch_manifest(client, raw, jsdelivr, repo).await else {
        return Some(manual());
    };
    let Some(candidate) = parse_manifest(&manifest, target) else {
        return Some(manual());
    };
    match is_newer(&candidate, target) {
        Some(false) => return Some(UpdateCheck::UpToDate),
        None => return Some(manual()),
        Some(true) => {}
    }
    let tag_url = format!("{api}/{repo}/releases/tags/{}", candidate.tag);
    let Ok(release) = fetch_json(client, &tag_url).await else {
        return Some(manual());
    };
    Some(match verify_release(&release, &candidate, repo) {
        Some(info) => UpdateCheck::Available(info),
        None => manual(),
    })
}

fn run_check(repository: &str, target: Target<'_>) -> Option<UpdateCheck> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let user_agent = format!("Simple-Live/{} ({repository})", env!("CARGO_PKG_VERSION"));
    let result = runtime.block_on(async {
        let http = client(user_agent)?;
        check_with_endpoints(&http, API, RAW, JSDELIVR, repository, target).await
    });
    runtime.shutdown_background();
    result
}

pub fn check_desktop(repository: &str, current: &str) -> Option<UpdateCheck> {
    run_check(
        repository,
        Target::Desktop {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            current,
        },
    )
}

pub fn check_android(
    repository: &str,
    tv: bool,
    version_code: u64,
    abis: &[&str],
) -> Option<UpdateCheck> {
    run_check(
        repository,
        Target::Android {
            tv,
            version_code,
            abis,
        },
    )
}

pub fn check_ios(repository: &str, version_code: u64) -> Option<UpdateCheck> {
    run_check(repository, Target::Ios { version_code })
}

pub fn check_harmonyos(repository: &str, version_code: u64, abis: &[&str]) -> Option<UpdateCheck> {
    run_check(repository, Target::HarmonyOs { version_code, abis })
}

#[cfg(test)]
mod tests;
