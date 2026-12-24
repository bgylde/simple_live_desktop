//! 移动应用更新检查，复用 `simple_live_sync::updates` 的仓库身份与清单核验。
use simple_live_sync::updates::{self, UpdateCheck};

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AppUpdateStatus {
    UpToDate,
    Available {
        version: String,
        version_code: u64,
        notes: String,
        page: String,
    },
    Manual {
        page: String,
    },
    Unavailable,
}

pub(crate) fn from_check(result: Option<UpdateCheck>) -> AppUpdateStatus {
    match result {
        Some(UpdateCheck::UpToDate) => AppUpdateStatus::UpToDate,
        Some(UpdateCheck::Available(info)) => AppUpdateStatus::Available {
            version: info.version.to_string(),
            version_code: info.version_code.unwrap_or(0),
            notes: info.notes,
            page: info.page,
        },
        Some(UpdateCheck::Manual { page }) => AppUpdateStatus::Manual { page },
        None => AppUpdateStatus::Unavailable,
    }
}

#[uniffi::export]
pub fn check_app_update(tv: bool, version_code: u64, abis: Vec<String>) -> AppUpdateStatus {
    let refs: Vec<&str> = abis.iter().map(String::as_str).collect();
    from_check(updates::check_android(REPOSITORY, tv, version_code, &refs))
}

// 独立导出 TV 下载信息，保持其他宿主使用的 AppUpdateStatus 布局不变。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TvUpdateApk {
    pub url: String,
    pub size: u64,
    pub digest: Option<String>,
}

#[derive(Debug, uniffi::Record)]
pub struct TvUpdateCheck {
    pub status: AppUpdateStatus,
    pub apk: Option<TvUpdateApk>,
}

fn tv_check(mut result: Option<UpdateCheck>) -> TvUpdateCheck {
    let apk = match &mut result {
        Some(UpdateCheck::Available(info)) => info.assets.pop().map(|asset| TvUpdateApk {
            url: asset.url,
            size: asset.size,
            digest: asset.digest,
        }),
        _ => None,
    };
    TvUpdateCheck {
        status: from_check(result),
        apk,
    }
}

#[uniffi::export]
pub fn check_tv_update(version_code: u64, abis: Vec<String>) -> TvUpdateCheck {
    let refs: Vec<&str> = abis.iter().map(String::as_str).collect();
    tv_check(updates::check_android(
        REPOSITORY,
        true,
        version_code,
        &refs,
    ))
}

#[uniffi::export]
pub fn check_ios_update(version_code: u64) -> AppUpdateStatus {
    from_check(updates::check_ios(REPOSITORY, version_code))
}

#[uniffi::export]
pub fn check_harmonyos_update(version_code: u64, abis: Vec<String>) -> AppUpdateStatus {
    let refs: Vec<&str> = abis.iter().map(String::as_str).collect();
    from_check(updates::check_harmonyos(REPOSITORY, version_code, &refs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use semver::Version;
    use simple_live_sync::updates::{ReleaseAsset, ReleaseInfo};

    #[test]
    fn maps_all_update_check_variants() {
        assert_eq!(from_check(None), AppUpdateStatus::Unavailable);
        assert_eq!(
            from_check(Some(UpdateCheck::UpToDate)),
            AppUpdateStatus::UpToDate
        );
        assert_eq!(
            from_check(Some(UpdateCheck::Manual {
                page: format!("{REPOSITORY}/releases"),
            })),
            AppUpdateStatus::Manual {
                page: "https://github.com/xiaoyaocz/simple_live_app/releases".into(),
            }
        );
        let url = format!(
            "{REPOSITORY}/releases/download/1.2.3/simple_live-1.2.3-android-tv-universal.apk"
        );
        let info = ReleaseInfo {
            version: Version::new(1, 2, 3),
            version_code: Some(10203),
            tag: "1.2.3".into(),
            notes: "修复播放".into(),
            page: format!("{REPOSITORY}/releases/tag/1.2.3"),
            assets: vec![ReleaseAsset {
                url: url.clone(),
                size: 123,
                digest: None,
            }],
        };
        let check = tv_check(Some(UpdateCheck::Available(info)));
        assert_eq!(
            check.apk,
            Some(TvUpdateApk {
                url,
                size: 123,
                digest: None
            })
        );
        assert!(tv_check(None).apk.is_none());
        assert!(
            tv_check(Some(UpdateCheck::Manual {
                page: REPOSITORY.into()
            }))
            .apk
            .is_none()
        );
        assert_eq!(
            check.status,
            AppUpdateStatus::Available {
                version: "1.2.3".into(),
                version_code: 10203,
                notes: "修复播放".into(),
                page: "https://github.com/xiaoyaocz/simple_live_app/releases/tag/1.2.3".into(),
            }
        );
    }
}
