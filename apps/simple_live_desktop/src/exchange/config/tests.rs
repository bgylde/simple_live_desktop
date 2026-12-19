use super::*;

fn flutter() -> Value {
    json!({
        "type": "simple_live", "version": 1, "platform": "android", "time": 1234567890000_i64,
        "config": {
            "ThemeMode": 2, "PlayerVolume": 37.5, "ChatTextSize": 16.0, "HardwareDecode": false,
            "DanmuEnable": true, "DanmuArea": 0.8, "DanmuSpeed": 7.0, "DanmuSize": 18.0,
            "DanmuOpacity": 0.6, "DanmuFontWeight": 7, "DanmuTopMargin": 12.0,
            "BilibiliCookie": "ignored", "WebDAVUser": "ignored", "kWebDAVPassword": "ignored"
        },
        "shield": {"广告":"广告", "抽奖":"抽奖"}
    })
}

#[test]
fn flutter_import_previews_before_replacing_words_and_keeps_unrelated_settings() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::open(dir.path().join("prefs.db"))?;
    let path = dir.path().join("simple_live_config.json");
    let mut data = flutter();
    data["desktop"] = json!({"login":true, "site":"douyu", "WebDAVUser":"ignored"});
    fs::write(&path, format!("\u{feff}{data}"))?;
    store.set_setting("site", "huya")?;
    store.set_setting("danmaku", "0")?;
    store.set_setting(
        PREFERENCES,
        r#"{"keyword":"旧词","limit":320,"danmaku":{"effect":"shadow"}}"#,
    )?;
    let plan = preview(&store, &path)?;
    let info = plan.summary();
    assert!(info.contains("android") && info.contains("移除 1 个") && !info.contains("ignored"));
    assert_eq!(store.player_defaults()?.keywords, ["旧词"]);
    assert!(store.setting("theme")?.is_none());
    apply(&store, plan)?;
    assert_eq!(store.setting("theme")?.as_deref(), Some("dark"));
    assert_eq!(store.setting("site")?.as_deref(), Some("huya"));
    assert!(store.setting("WebDAVUser")?.is_none());
    assert!(store.setting("login")?.is_none());
    let current = store.player_defaults()?;
    assert_eq!(current.decoder, "software");
    assert_eq!(current.limit, 320);
    assert!(current.danmaku);
    assert_eq!(current.font_size, 16);
    assert_eq!(current.keywords, ["广告", "抽奖"]);
    let (_, player) = local_player(&store)?;
    assert_eq!(player["volume"], 38);
    assert_eq!(
        player["danmaku"],
        json!({
            "effect":"shadow", "enabled":true, "area":80, "duration":7,
            "scale":72, "opacity":60, "bold":true, "top":12
        })
    );
    assert!(!player.to_string().contains("ignored"));
    Ok(())
}

#[test]
fn desktop_roundtrip_preserves_ranges_order_and_omits_private_fields() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("simple_live_config.json");
    let from = Store::open(dir.path().join("source.db"))?;
    let target = Store::open(dir.path().join("target.db"))?;
    from.set_setting("theme", "contrast")?;
    from.set_setting("navigation", "top")?;
    from.set_setting("new_window", "1")?;
    from.set_setting("auto_update_check", "0")?;
    from.set_setting("WebDAVUser", "private")?;
    from.set_setting("danmaku", "0")?;
    from.set_setting(
        PREFERENCES,
        &json!({
            "decoder":"hardware","volume":29,"font_size":63,"brightness":81,"sidebar":321.25,
            "limit":765,"keep_super_chat":false,"keywords":["乙","丙","丁"],"token":"private",
            "danmaku":{"duration":22,"scale":20,"top":80,"area":65,"opacity":80,"bold":false,
                "effect":"projection","colored":false,"url":"private"}
        })
        .to_string(),
    )?;
    export(&from, &path)?;
    assert!(export(&target, &path).is_err());
    let data = read(&path)?;
    assert_eq!(data["shield"], json!({"乙":"乙", "丙":"丙", "丁":"丁"}));
    assert_eq!(data["platform"], OS);
    assert_eq!(data["config"]["DanmuSize"], 8.0);
    assert_eq!(data["config"]["ChatTextSize"], 36.0);
    assert_eq!(data["config"]["DanmuSpeed"], 20.0);
    assert_eq!(data["config"]["PlayerVolume"], 29.0);
    assert_eq!(data["config"]["DanmuEnable"], false);
    assert!(!data.to_string().contains("private"));
    apply(&target, preview(&target, &path)?)?;
    assert_eq!(target.setting("theme")?.as_deref(), Some("contrast"));
    assert_eq!(target.setting("navigation")?.as_deref(), Some("top"));
    assert_eq!(target.setting("new_window")?.as_deref(), Some("1"));
    assert_eq!(target.setting("auto_update_check")?.as_deref(), Some("0"));
    assert_eq!(target.player_defaults()?, from.player_defaults()?);
    let (_, row) = local_player(&target)?;
    assert_eq!(row["danmaku"]["scale"], 20);
    assert_eq!(row["danmaku"]["top"], 80);
    assert_eq!(row["danmaku"]["duration"], 22);
    assert_eq!(row["danmaku"]["effect"], "projection");
    assert_eq!(row["sidebar"], 321.25);
    assert!(preview(&target, &path)?.changes.is_empty());
    Ok(())
}

#[test]
fn invalid_inputs_are_rejected_before_any_write() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("config.json");
    let store = Store::open(dir.path().join("prefs.db"))?;
    for (pointer, invalid) in [
        ("/type", json!("other")),
        ("/version", json!(2)),
        ("/platform", json!("fake")),
        ("/config", json!([])),
        ("/config/ThemeMode", json!(4)),
        ("/config/DanmuArea", json!(90)),
        ("/config/DanmuEnable", json!("false")),
        ("/shield", json!({"词":"\n"})),
        ("/shield", json!({"词":true})),
        (
            "/shield",
            json!(
                (0..=MAX_KEYWORDS)
                    .map(|n| (n.to_string(), json!(n.to_string())))
                    .collect::<Map<_, _>>()
            ),
        ),
    ] {
        let mut data = flutter();
        *data.pointer_mut(pointer).unwrap() = invalid;
        fs::write(&path, data.to_string())?;
        assert!(preview(&store, &path).is_err());
    }
    fs::write(&path, vec![0; LIMIT as usize + 1])?;
    assert!(preview(&store, &path).is_err());
    assert!(store.setting("theme")?.is_none() && store.setting(PREFERENCES)?.is_none());
    Ok(())
}

#[test]
fn changed_file_or_local_setting_aborts_the_entire_plan() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("config.json");
    let store = Store::open(dir.path().join("prefs.db"))?;
    let mut data = flutter();
    fs::write(&path, data.to_string())?;
    let plan = preview(&store, &path)?;
    data["shield"] = json!({});
    fs::write(&path, data.to_string())?;
    assert!(apply(&store, plan).is_err());
    let plan = preview(&store, &path)?;
    store.set_setting(PREFERENCES, r#"{"keywords":["新词"]}"#)?;
    assert!(apply(&store, plan).is_err());
    assert!(
        store
            .compare_and_set_settings(&[("theme", None, "dark"), (PREFERENCES, None, "{}")])
            .is_err()
    );
    assert!(store.setting("theme")?.is_none());
    assert_eq!(store.player_defaults()?.keywords, ["新词"]);
    let plan = preview(&store, &path)?;
    assert!(plan.summary().contains("替换为 0 个"));
    apply(&store, plan)?;
    assert!(store.player_defaults()?.keywords.is_empty());
    Ok(())
}
