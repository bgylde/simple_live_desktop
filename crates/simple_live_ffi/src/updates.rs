//! 移动应用更新检查，复用 `simple_live_sync::updates` 的仓库身份与清单核验。
use simple_live_sync::updates::{self, UpdateCheck};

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
    from_check(updates::check_android(
        env!("CARGO_PKG_REPOSITORY"),
        tv,
        version_code,
        &refs,
    ))
}

#[uniffi::export]
pub fn check_ios_update(version_code: u64) -> AppUpdateStatus {
    from_check(updates::check_ios(
        env!("CARGO_PKG_REPOSITORY"),
        version_code,
    ))
}

#[uniffi::export]
pub fn check_harmonyos_update(version_code: u64, abis: Vec<String>) -> AppUpdateStatus {
    let refs: Vec<&str> = abis.iter().map(String::as_str).collect();
    from_check(updates::check_harmonyos(
        env!("CARGO_PKG_REPOSITORY"),
        version_code,
        &refs,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use semver::Version;
    use simple_live_sync::updates::ReleaseInfo;

    #[test]
    fn maps_all_update_check_variants() {
        assert_eq!(from_check(None), AppUpdateStatus::Unavailable);
        assert_eq!(
            from_check(Some(UpdateCheck::UpToDate)),
            AppUpdateStatus::UpToDate
        );
        assert_eq!(
            from_check(Some(UpdateCheck::Manual {
                page: "https://github.com/xiaoyaocz/simple_live_desktop/releases".into(),
            })),
            AppUpdateStatus::Manual {
                page: "https://github.com/xiaoyaocz/simple_live_desktop/releases".into(),
            }
        );
        let info = ReleaseInfo {
            version: Version::new(1, 2, 3),
            version_code: Some(10203),
            tag: "1.2.3".into(),
            notes: "修复播放".into(),
            page: "https://github.com/xiaoyaocz/simple_live_desktop/releases/tag/1.2.3".into(),
        };
        assert_eq!(
            from_check(Some(UpdateCheck::Available(info))),
            AppUpdateStatus::Available {
                version: "1.2.3".into(),
                version_code: 10203,
                notes: "修复播放".into(),
                page: "https://github.com/xiaoyaocz/simple_live_desktop/releases/tag/1.2.3".into(),
            }
        );
    }
}
