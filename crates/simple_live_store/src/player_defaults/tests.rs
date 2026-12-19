use super::*;
use crate::List;
use tempfile::{TempDir, tempdir};

fn pair() -> Result<(TempDir, Store, Store)> {
    let dir = tempdir()?;
    let path = dir.path().join("client.db");
    Ok((dir, Store::open(&path)?, Store::open(&path)?))
}

fn raw(db: &Store) -> Result<Value> {
    Ok(serde_json::from_str(&db.setting(PREFERENCES)?.unwrap())?)
}

#[test]
fn partial_or_invalid_fields_do_not_reset_the_others() {
    let defaults = PlayerDefaults::default();
    assert_eq!(PlayerDefaults::from_value(&Value::Null), defaults);
    let prefs = PlayerDefaults::from_value(&json!({
        "decoder":"unsupported", "font_size":65548, "limit":40, "keyword":" 旧词 ",
        "keep_super_chat":false, "danmaku":{"enabled":false}
    }));
    assert_eq!(
        prefs,
        PlayerDefaults {
            limit: 40,
            keywords: vec!["旧词".into()],
            keep_super_chat: false,
            danmaku: false,
            ..defaults.clone()
        }
    );
    assert_eq!(
        PlayerDefaults::from_value(&json!({
            "keywords":[], "keyword":"已清除", "limit":1001, "font_size":9,
            "keep_super_chat":"1", "danmaku":{"enabled":0}
        })),
        defaults
    );
}

#[test]
fn disjoint_changes_merge_and_same_field_conflicts_roll_back_the_whole_edit() -> Result<()> {
    let (_dir, a, b) = pair()?;
    a.set_setting(
        PREFERENCES,
        r#"{"volume":8,"future":"ok","danmaku":{"scale":125}}"#,
    )?;
    let initial = a.player_defaults()?;
    let mut first = initial.clone();
    first.font_size = 64;
    first.decoder = "hardware";
    b.edit_player_defaults(&initial, &first)?;
    let mut second = initial.clone();
    second.limit = 1000;
    second.danmaku = false;
    let combined = a.edit_player_defaults(&initial, &second)?;
    assert_eq!(
        combined,
        PlayerDefaults {
            limit: 1000,
            danmaku: false,
            ..first.clone()
        }
    );
    assert_eq!(a.edit_player_defaults(&initial, &first)?, combined);
    let saved = raw(&b)?;
    assert_eq!(saved["future"], "ok");
    assert_eq!(saved["volume"], 8);
    assert_eq!(saved["danmaku"], json!({"enabled":false,"scale":125}));
    assert!(saved.get("keywords").is_none());
    assert_eq!(b.setting("danmaku")?.as_deref(), Some("1"));
    let conflicting = PlayerDefaults {
        decoder: "auto",
        limit: 300,
        ..first.clone()
    };
    assert!(b.edit_player_defaults(&first, &conflicting).is_err());
    assert_eq!(raw(&a)?, saved);
    Ok(())
}

#[test]
fn unchanged_window_seeds_missing_defaults_without_reverting_another_window() -> Result<()> {
    let (_dir, first, second) = pair()?;
    let defaults = PlayerDefaults::default();
    let opened = json!({
        "volume":80,"sidebar":280.0,"keep_super_chat":true,"keywords":[],
        "danmaku":{"enabled":true,"effect":"outline","scale":100,"opacity":100}
    });
    assert_eq!(
        first.save_player_snapshot(opened.clone(), &defaults, &opened)?,
        PlayerSave::Saved
    );
    let seeded = raw(&second)?;
    assert_eq!(seeded["volume"], 80);
    assert_eq!(seeded["keep_super_chat"], true);
    assert_eq!(seeded["keywords"], json!([]));
    let mut a = opened.clone();
    a["volume"] = json!(35);
    a["sidebar"] = json!(333.5);
    a["danmaku"]["scale"] = json!(150);
    a["danmaku"]["effect"] = json!("shadow");
    first.save_player_snapshot(a, &defaults, &opened)?;
    let mut b = opened.clone();
    b["danmaku"]["opacity"] = json!(65);
    second.save_player_snapshot(b, &defaults, &opened)?;
    let saved = raw(&first)?;
    assert_eq!(saved["volume"], 35);
    assert_eq!(saved["sidebar"], 333.5);
    assert_eq!(
        saved["danmaku"],
        json!({
            "enabled":true,"effect":"shadow","scale":150,"opacity":65
        })
    );
    Ok(())
}

#[test]
fn room_exit_keeps_new_settings_and_merges_overlay_fields() -> Result<()> {
    let (_dir, a, b) = pair()?;
    a.set_setting(PREFERENCES, r#"{"future":"ok","danmaku":{"extra":1}}"#)?;
    let initial = a.player_defaults()?;
    let changes = PlayerDefaults {
        decoder: "software",
        font_size: 10,
        limit: 40,
        keep_super_chat: false,
        keywords: vec!["甲".into()],
        danmaku: false,
    };
    b.edit_player_defaults(&initial, &changes)?;
    a.save_player_settings(
        json!({
            "decoder":"hardware","font_size":28,"limit":500,"keep_super_chat":true,
            "keywords":[],"volume":37,"sidebar":330,"danmaku":{"enabled":true,"area":50}
        }),
        &initial,
    )?;
    assert_eq!(a.player_defaults()?, changes);
    let saved = raw(&a)?;
    assert_eq!(
        saved["danmaku"],
        json!({"enabled":false,"area":50,"extra":1})
    );
    assert_eq!(saved["future"], "ok");
    assert_eq!(saved["sidebar"], 330);
    assert_eq!(saved["volume"], 37);
    assert_eq!(saved["keyword"], "甲");
    // 双方都改词表，词表报冲突，但不影响其他偏好提交。
    assert!(
        a.save_player_settings(json!({"volume":85,"keywords":["乙"]}), &initial)
            .is_err()
    );
    assert_eq!(raw(&b)?["volume"], 85);
    assert_eq!(b.player_defaults()?, changes);
    Ok(())
}

#[test]
fn old_global_switch_is_retired_only_on_an_explicit_toggle() -> Result<()> {
    let (_dir, a, b) = pair()?;
    a.set_setting("danmaku", "0")?;
    a.set_setting(
        PREFERENCES,
        r#"{"danmaku":{"enabled":true},"keyword":"甲"}"#,
    )?;
    let initial = a.player_defaults()?;
    assert!(!initial.danmaku);
    let mut next = initial.clone();
    next.limit = 400;
    assert_eq!(b.edit_player_defaults(&initial, &next)?, next);
    a.save_player_settings(json!({"danmaku":{"enabled":false}}), &initial)?;
    assert_eq!(a.setting("danmaku")?.as_deref(), Some("0"));
    assert_eq!(a.player_defaults()?, next);
    let enabled = PlayerDefaults {
        danmaku: true,
        ..next.clone()
    };
    assert_eq!(b.edit_player_defaults(&next, &enabled)?, enabled);
    assert_eq!(a.setting("danmaku")?.as_deref(), Some("1"));
    a.save_player_settings(json!({"danmaku":{"enabled":false,"scale":90}}), &initial)?;
    assert_eq!(raw(&a)?["danmaku"], json!({"enabled":true,"scale":90}));
    assert_eq!(a.player_defaults()?, enabled);
    Ok(())
}

#[test]
fn unrelated_save_preserves_keyword_undo_but_a_manual_edit_invalidates_it() -> Result<()> {
    let (_dir, mut a, b) = pair()?;
    let initial = a.player_defaults()?;
    let plan = a.preview_list(br#"["test"]"#, List::Keywords)?;
    a.apply_exchange(plan, false)?;
    b.edit_player_defaults(
        &initial,
        &PlayerDefaults {
            font_size: 18,
            ..initial.clone()
        },
    )?;
    b.save_player_settings(json!({"keywords":[],"decoder":"hardware"}), &initial)?;
    assert_eq!(a.undo_exchange()?, 1);
    let current = a.player_defaults()?;
    assert_eq!((current.decoder, current.font_size), ("hardware", 18));
    assert!(current.keywords.is_empty());
    let plan = a.preview_list(br#"["test"]"#, List::Keywords)?;
    a.apply_exchange(plan, false)?;
    b.edit_player_defaults(&b.player_defaults()?, &current)?;
    assert_eq!(a.undo_exchange()?, 0);
    assert!(raw(&a)?["keyword"].is_null());
    Ok(())
}

#[test]
fn invalid_edits_and_oversized_writes_leave_no_partial_updates() -> Result<()> {
    let (_dir, db, _) = pair()?;
    let initial = db.player_defaults()?;
    for candidate in [
        PlayerDefaults {
            decoder: "unknown",
            ..initial.clone()
        },
        PlayerDefaults {
            limit: 39,
            ..initial.clone()
        },
        PlayerDefaults {
            limit: 1001,
            ..initial.clone()
        },
        PlayerDefaults {
            font_size: 9,
            ..initial.clone()
        },
        PlayerDefaults {
            font_size: 65,
            ..initial.clone()
        },
        PlayerDefaults {
            keywords: vec!["甲".into(), "甲".into()],
            ..initial.clone()
        },
        PlayerDefaults {
            keywords: vec!["\n".into()],
            ..initial.clone()
        },
        PlayerDefaults {
            keywords: vec!["🌕".repeat(33)],
            ..initial.clone()
        },
        PlayerDefaults {
            keywords: (0..=MAX_KEYWORDS).map(|i| i.to_string()).collect(),
            ..initial.clone()
        },
    ] {
        assert!(db.edit_player_defaults(&initial, &candidate).is_err());
    }
    for invalid in [
        json!({"font_size":110}),
        json!({"decoder":"x"}),
        json!({"keywords":[false]}),
        json!({"danmaku":{"enabled":1}}),
    ] {
        assert!(db.save_player_settings(invalid, &initial).is_err());
    }
    assert_eq!(db.setting(PREFERENCES)?, None);
    db.set_setting("danmaku", "0")?;
    let large = json!({"private":"a".repeat(PREFERENCE_BYTES-20)}).to_string();
    db.set_setting(PREFERENCES, &large)?;
    assert!(
        db.edit_player_defaults(&db.player_defaults()?, &initial)
            .is_err()
    );
    assert_eq!(db.setting("danmaku")?.as_deref(), Some("0"));
    assert_eq!(db.setting(PREFERENCES)?, Some(large));
    Ok(())
}
