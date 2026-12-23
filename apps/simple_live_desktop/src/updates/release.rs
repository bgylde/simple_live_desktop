//! 委托 `simple_live_sync::updates` 读取更新清单并核对仓库身份与 Release 附件。
use semver::Version;
use simple_live_sync::updates::{self, ReleaseInfo, UpdateCheck};

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

#[derive(Debug)]
pub(super) enum Check {
    UpToDate,
    Published(Release),
    // 仓库身份已确认，但清单或对应平台的安装包无法核实。
    Manual { page: String },
}

#[derive(Debug)]
pub(super) struct Release {
    pub version: Version,
    pub notes: String,
    pub page: String,
}

impl Release {
    pub fn newer_than(&self, current: &str) -> bool {
        Version::parse(current).is_ok_and(|v| self.version.cmp_precedence(&v).is_gt())
    }
}

impl From<ReleaseInfo> for Release {
    fn from(info: ReleaseInfo) -> Self {
        Self {
            version: info.version,
            notes: info.notes,
            page: info.page,
        }
    }
}

pub(super) fn from_check(result: UpdateCheck) -> Check {
    match result {
        UpdateCheck::UpToDate => Check::UpToDate,
        UpdateCheck::Available(info) => Check::Published(info.into()),
        UpdateCheck::Manual { page } => Check::Manual { page },
    }
}

pub(super) fn check() -> Option<Check> {
    updates::check_desktop(REPOSITORY, env!("CARGO_PKG_VERSION")).map(from_check)
}

#[cfg(test)]
pub(super) mod tests;
