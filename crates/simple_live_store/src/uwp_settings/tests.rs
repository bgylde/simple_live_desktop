use super::*;
use tempfile::tempdir;

fn preferences(pairs: &[(&'static str, &str)]) -> UwpSettings {
    UwpSettings(pairs.iter().map(|&(k, v)| (k, v.to_owned())).collect())
}

#[test]
fn toolkit_doubles_use_the_culture_of_each_write() -> Result<()> {
    let plan = normalize(
        preferences(&[
            ("PlayerVolume", "0,65"),
            ("PlayeBrightness", "0٫15"),
            ("PlayerRightDetailWidth", "316,5"),
            ("MessageFontSize", "17٫5"),
            ("LiveDanmuOpacity", "0,8"),
            ("LiveDanmuArea", "0.75"),
            ("LiveDanmuFontZoom", "1٫25"),
            ("LiveDanmuShieldWordString1", r#"["0,65","0٫65"]"#),
        ])
        .0,
        Records::new(),
    )?;
    let prefs: Value = serde_json::from_str(&plan.after[PREFERENCES])?;
    assert_eq!(prefs["volume"], 65);
    assert_eq!(prefs["brightness"], 85);
    assert_eq!(prefs["sidebar"], 316.5);
    assert_eq!(prefs["font_size"], 18);
    assert_eq!(
        prefs["danmaku"],
        json!({"opacity":80,"area":75,"scale":125})
    );
    assert_eq!(prefs["keywords"], json!(["0,65", "0٫65"]));
    assert_eq!(stored_double("2٫5E\u{61c}-05", 0., 1.)?, 0.000025);
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "需本机 UWP x64 工具包依赖、PowerShell 7.3+、Python 和 Windows Offline Registry"]
fn toolkit_and_offline_registry_round_trip() -> Result<()> {
    use std::process::Command;

    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let target = root.join("target");
    std::fs::create_dir_all(&target)?;
    let workspace = tempfile::Builder::new()
        .prefix("uwp-regf-")
        .tempdir_in(target)?;
    let folder = workspace.path().join("fixture");
    let status = Command::new("python")
        .args(["-I", "-B", "-X", "utf8"])
        .arg(root.join("tools/check-uwp-settings.py"))
        .arg("--emit-native")
        .arg(&folder)
        .status()?;
    ensure!(status.success(), "无法创建工具包设置样本");
    let path = folder.join("native.dat");
    let original = std::fs::read(&path)?;
    let db = Store::open(workspace.path().join("new.db"))?;
    let before = db.migration_records()?;
    let preview = db.preview_uwp_settings(UwpSettings::read(&path)?)?;
    assert_eq!((preview.fields(), preview.added_words()), (9, 2));
    assert_eq!(db.migration_records()?, before);
    db.apply_uwp_settings(preview)?;
    assert_eq!(db.setting("theme")?.as_deref(), Some("dark"));
    assert_eq!(db.setting("mouse_back")?.as_deref(), Some("0"));
    let p: Value = serde_json::from_str(&db.setting(PREFERENCES)?.unwrap())?;
    assert_eq!(p["font_size"], 18);
    assert_eq!(p["sidebar"], 316.5);
    assert_eq!(p["volume"], 65);
    assert_eq!(p["brightness"], 85);
    assert_eq!(p["danmaku"], json!({"area":75, "scale":125}));
    assert_eq!(p["keywords"], json!(["0,65", "0٫65"]));
    assert!(
        db.preview_uwp_settings(UwpSettings::read(&path)?)?
            .unchanged()
    );
    assert!(std::fs::read(path)? == original);
    drop(db);
    workspace.close()?;
    Ok(())
}

#[test]
fn preview_cancel_commit_and_reopen_preserve_unrelated_settings() -> Result<()> {
    let d = tempdir()?;
    let file = d.path().join("app.db");
    let db = Store::open(&file)?;
    db.set_setting("danmaku", "0")?;
    db.set_setting("material", "mica-alt")?;
    db.set_setting(
        PREFERENCES,
        r#"{"keyword":"甲","volume":71,"danmaku":{"speed":80},"unknown":2}"#,
    )?;
    let incoming = || {
        preferences(&[
            ("theme", "2"),
            ("VideoDecoder", "2"),
            ("LiveDanmuShowBool", "True"),
            ("LiveDanmuArea", "0.5"),
            ("LiveDanmuFontZoom", "1.25"),
            ("LiveDanmuStyle", "0"),
            ("PlayeBrightness", "0.15"),
            ("LiveDanmuShieldWordString1", r#"["甲","乙","乙"]"#),
        ])
    };
    let before = db.migration_records()?;
    let pending = db.preview_uwp_settings(incoming())?;
    assert_eq!((pending.fields(), pending.added_words()), (8, 1));
    drop(pending);
    assert_eq!(db.migration_records()?, before);
    db.apply_uwp_settings(db.preview_uwp_settings(incoming())?)?;
    drop(db);
    let opened = Store::open(file)?;
    let prefs = opened.player_defaults()?;
    assert!(prefs.danmaku);
    assert_eq!(prefs.keywords, ["甲", "乙"]);
    assert_eq!(prefs.decoder, "software");
    assert_eq!(opened.setting("theme")?.as_deref(), Some("dark"));
    assert_eq!(opened.setting("material")?.as_deref(), Some("mica-alt"));
    let p: Value = serde_json::from_str(&opened.setting(PREFERENCES)?.unwrap())?;
    assert_eq!(
        p["danmaku"],
        json!({"enabled":true,"area":50,"scale":125,"effect":"projection","speed":80})
    );
    assert_eq!(p["brightness"], 85);
    assert_eq!(p["volume"], 71);
    assert_eq!(p["unknown"], 2);
    assert!(opened.preview_uwp_settings(incoming())?.unchanged());
    Ok(())
}

#[test]
fn conflict_failed_second_write_and_capacity_never_partially_apply() -> Result<()> {
    let d = tempdir()?;
    let db = Store::open(d.path().join("app.db"))?;
    let incoming = || {
        preferences(&[
            ("theme", "1"),
            ("PaneDisplayMode", "1"),
            ("PlayerVolume", "0.5"),
        ])
    };
    let plan = db.preview_uwp_settings(incoming())?;
    db.set_setting("theme", "dark")?;
    let before = db.migration_records()?;
    assert!(db.apply_uwp_settings(plan).is_err());
    assert_eq!(db.migration_records()?, before);
    db.db.execute_batch(
        "CREATE TEMP TRIGGER fail_migration BEFORE INSERT ON settings
        WHEN NEW.key='theme' BEGIN SELECT RAISE(ABORT,'fixture'); END;",
    )?;
    assert!(
        db.apply_uwp_settings(db.preview_uwp_settings(incoming())?)
            .is_err()
    );
    assert_eq!(db.migration_records()?, before);
    let words: Vec<_> = (0..MAX_KEYWORDS).map(|n| n.to_string()).collect();
    db.set_setting(PREFERENCES, &json!({"keywords":words}).to_string())?;
    assert!(
        db.preview_uwp_settings(preferences(&[("LiveDanmuShieldWordString1", r#"["new"]"#)]))
            .is_err()
    );
    assert_eq!(db.player_defaults()?.keywords, words);
    Ok(())
}

#[test]
fn invalid_values_never_force_fallback_or_clear_the_current_settings() {
    for (name, v) in [
        ("LiveDanmuStyle", "3"),
        ("theme", "1.1"),
        ("theme", "1,0"),
        ("MessageFontSize", "9,99"),
        ("MessageFontSize", "64٫01"),
        ("PlayerVolume", "1,01"),
        ("PlayerVolume", "0,,25"),
        ("PlayerVolume", "0,2٫5"),
        ("PlayerVolume", "0٫2.5"),
        ("PlayerVolume", "0,"),
        ("PlayerVolume", "0,5\u{61c}"),
        ("PlayerRightDetailWidth", "1,234.50"),
        ("PlayerVolume", "NaN"),
        ("KeepSuperChat", "yes"),
        ("PlayerRightDetailWidth", "inf"),
        ("LiveDanmuOpacity", "0"),
        ("LiveDanmuShieldWordString1", r#"[""]"#),
        ("LiveCleanCount", "1001"),
        ("BiliCookie", "ignored"),
    ] {
        assert!(normalize(preferences(&[(name, v)]).0, Records::new()).is_err());
    }
}
