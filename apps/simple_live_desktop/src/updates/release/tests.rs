use super::*;

pub(in crate::updates) fn version(tag: &str) -> Option<Check> {
    let parsed = Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()?;
    Some(Check::Published(Release {
        version: parsed,
        notes: String::new(),
        page: format!("{REPOSITORY}/releases/tag/{tag}"),
    }))
}

#[test]
fn maps_shared_update_check_variants() {
    assert!(matches!(from_check(UpdateCheck::UpToDate), Check::UpToDate));
    let page = format!("{REPOSITORY}/releases");
    assert_eq!(
        page,
        "https://github.com/xiaoyaocz/simple_live_app/releases"
    );
    assert!(matches!(
        from_check(UpdateCheck::Manual { page: page.clone() }),
        Check::Manual { page: got } if got == page
    ));
    let info = ReleaseInfo {
        version: Version::new(1, 2, 0),
        version_code: None,
        tag: "1.2.0".into(),
        notes: "修复播放问题".into(),
        page: format!("{page}/tag/1.2.0"),
        assets: vec![],
    };
    let Check::Published(release) = from_check(UpdateCheck::Available(info)) else {
        panic!("expected Published");
    };
    assert!(release.newer_than("1.1.9"));
    assert!(!release.newer_than("1.2.0"));
    assert_eq!(release.notes, "修复播放问题");
}
