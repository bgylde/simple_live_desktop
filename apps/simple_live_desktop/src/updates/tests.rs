use super::*;
use crate::Prefs;
use release::tests::version;
use simple_live_store::Store;

#[test]
fn preference_defaults_on_and_survives_a_restart() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("prefs.db");
    let db = Store::open(&path)?;
    assert!(Prefs::load(&db, 0)?.auto_update_check);
    db.set_setting("auto_update_check", "0")?;
    drop(db);
    assert!(!Prefs::load(&Store::open(path)?, 0)?.auto_update_check);
    Ok(())
}

#[test]
fn one_request_at_a_time_and_only_newer_releases_prompt() {
    let mut state = Updates::default();
    assert!(!state.begin(false, false, false));
    assert!(state.begin(false, true, false));
    assert!(!state.begin(true, true, false));
    assert!(state.checking());
    state.finish(version("v1.10.0"), "1.9.9");
    assert!(!state.checking());
    assert!(state.status().unwrap().contains("1.10.0"));
    assert!(state.prompt.take().is_some());
    assert!(!state.has_prompt());
    assert!(!state.begin(false, true, false));
    for tag in ["1.9.9", "v1.0.0"] {
        assert!(state.begin(true, false, false));
        state.finish(version(tag), "1.9.9");
        assert!(!state.has_prompt());
        assert_eq!(state.status(), Some("未发现更新"));
    }
}

#[test]
fn failure_allows_a_manual_retry_and_skips_delayed_startup_check() {
    let mut state = Updates::default();
    assert!(state.begin(true, false, false));
    state.finish(None, "1.0.0");
    assert!(!state.checking() && !state.has_prompt());
    assert!(state.status().unwrap().contains("失败"));
    assert!(!state.begin(false, true, false));
    assert!(state.begin(true, false, false));
    state.finish(version("1.0.1"), "1.0.0");
    assert!(state.has_prompt());
}

#[test]
fn offline_checks_never_schedule_requests_even_when_manual() {
    let mut state = Updates::default();
    for manual in [false, true] {
        assert!(!state.begin(manual, true, true));
    }
    assert!(!state.checking());
    assert!(state.status().is_none());
    assert!(state.manual_page().is_none());
}

#[test]
fn mirror_tags_only_offer_manual_verification() {
    let page = "https://github.com/xiaoyaocz/simple_live_desktop/releases";
    let mut state = Updates::default();
    for version in [None, Some("0.9.0"), Some("2.0.0")] {
        assert!(state.begin(true, false, false));
        assert!(state.manual_page().is_none());
        state.finish(
            Some(Check::Manual {
                page: page.into(),
                tag: version.map(|s| s.parse().unwrap()),
            }),
            "1.0.0",
        );
        assert!(!state.has_prompt());
        assert_eq!(state.manual_page(), Some(page));
        assert!(state.status().unwrap().contains("发布页"));
    }
}
