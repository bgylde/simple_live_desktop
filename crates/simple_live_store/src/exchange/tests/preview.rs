use super::*;

#[test]
fn direct_links_and_aliases_are_deduplicated_before_matching_local_keys() -> Result<()> {
    let (_dir, mut db, _) = sample("[]");
    db.set_favorite(&room("huya", "A77", "本机昵称"), true)?;
    let data = json!([
        {"siteId":"哔哩哔哩直播","roomId":"https://live.bilibili.com/blanc/12?x=discard","userName":"甲"},
        {"siteId":"bilibili","roomId":"12","userName":"不覆盖首项"},
        {"siteId":"HUYA","roomId":"www.huya.com/A77","id":"huya_A77","userName":"乙"},
        {"siteId":"douyu","roomId":"m.douyu.com/23","id":"douyu_m.douyu.com/23","userName":"丙"},
        {"siteId":"抖音直播","roomId":"https://live.douyin.com/45#discard","userName":"丁"},
        {"siteId":"斗鱼直播","roomId":23,"id":"斗鱼直播_23"}
    ]);
    let plan = db.preview_data(&serde_json::to_vec(&data)?, false)?;
    assert_eq!((plan.added, plan.conflicts, plan.skipped), (3, 1, 2));
    assert_eq!(
        (plan.merge_updates(), plan.duplicates(), plan.normalized()),
        (1, 2, 5)
    );
    assert_eq!((plan.invalid(), plan.unsupported()), (0, 0));
    assert!(plan.has_merge_changes());
    assert!(!plan.has_overlay_changes());
    assert_eq!(plan.overlay_removals(), None);
    assert_eq!(db.export_for_preview(&plan)?.1, None);
    assert_eq!(db.apply_sync(plan, false)?, 4);
    let exported = db.export_data(false)?;
    let text = std::str::from_utf8(&exported)?;
    assert!(!text.contains(".com") && !text.contains("discard"));
    let rows: Vec<Value> = serde_json::from_slice(&exported)?;
    assert_eq!(rows.len(), 4);
    for (key, name) in [
        ("bilibili_12", "甲"),
        ("huya_A77", "乙"),
        ("douyu_23", "丙"),
        ("douyin_45", "丁"),
    ] {
        assert!(rows.iter().any(|r| r["id"] == key && r["userName"] == name));
    }
    let same = db.preview_data(&serde_json::to_vec(&data)?, false)?;
    assert_eq!((same.unchanged(), same.skipped), (4, 6));
    assert_eq!(db.apply_sync(same, false)?, 0);
    assert_eq!(db.undo_exchange()?, 4);
    assert_eq!(db.favorites(0, 10)?[0].anchor, "本机昵称");
    Ok(())
}

#[test]
fn ambiguous_short_and_ephemeral_links_only_report_source_positions() -> Result<()> {
    let (_dir, mut db, _) = sample("[]");
    let rows = json!([
        {"siteId":"douyu","roomId":"https://www.huya.com/77"},
        {},
        {"siteId":"douyin","roomId":"https://v.douyin.com/Ab9"},
        {"siteId":"bilibili","roomId":"b23.tv/q9"},
        {"siteId":"douyin","roomId":"https://webcast.amemv.com/reflow/999"},
        {"siteId":"huya","roomId":"https://www.huya.com/77 https://www.huya.com/78"},
        {"siteId":"huya","roomId":"https://u@www.huya.com/77"},
        {"siteId":"huya","roomId":"https://www.huya.com/77","id":"huya_78"},
        {"siteId":"未知站点","roomId":"77"},
        {"siteId":"huya","roomId":"77","id":"huya_78"}
    ]);
    let input = serde_json::to_vec(&rows)?;
    let p = db.preview_data(&input, false)?;
    assert_eq!(p.review_rows(), [1, 3, 4, 5, 6, 7, 9]);
    assert_eq!((p.invalid(), p.unsupported(), p.skipped), (3, 7, 10));
    assert_eq!((p.added, p.normalized(), p.conflicts), (0, 0, 0));
    assert!(!p.has_merge_changes() && !p.has_overlay_changes());
    assert_eq!(db.export_for_preview(&p)?.1, None);
    assert!(db.apply_sync(p, true).is_err());
    let p = db.preview_data(&input, false)?;
    assert_eq!(db.apply_sync(p, false)?, 0);
    assert_eq!(db.export_data(false)?, b"[]");
    Ok(())
}

#[test]
fn structured_room_id_rejects_ambiguous_text_and_duplicate_json_fields() -> Result<()> {
    let (_dir, db, _) = sample("[]");
    let rows = r#"[
        {"siteId":"huya","roomId":"77 https://www.huya.com/88"},
        {"siteId":"huya","roomId":"分享：www.huya.com/77"},
        {"siteId":"huya","roomId":"77","room\u0049d":"88","id":"huya_88"},
        {"siteId":"huya","roomId":"88","userName":"甲","userName":"乙"}
    ]"#;
    let plan = db.preview_data(rows.as_bytes(), false)?;
    assert_eq!(plan.review_rows(), [1, 2]);
    assert_eq!((plan.invalid(), plan.skipped, plan.added), (2, 4, 0));
    assert_eq!(db.export_for_preview(&plan)?.1, None);
    assert!(!plan.has_merge_changes() && !plan.has_overlay_changes());
    Ok(())
}

#[test]
fn missing_fields_keep_local_details_and_unzoned_local_history_warns_on_comparison() -> Result<()> {
    let (_dir, mut db, _) = sample("[]");
    let initial = db.preview_data(FAVORITES.as_bytes(), false)?;
    assert_eq!(db.apply_sync(initial, false)?, 2);
    let before = db.export_data(false)?;
    let url_only = br#"[{"siteId":"HUYA","roomId":"www.huya.com/007"}]"#;
    let p = db.preview_data(url_only, false)?;
    assert_eq!((p.unchanged(), p.merge_updates()), (1, 0));
    assert_eq!(db.apply_sync(p, false)?, 0);
    assert_eq!(db.export_data(false)?, before);
    let clear = br#"[{"siteId":"huya","roomId":"007","face":""}]"#;
    let p = db.preview_data(clear, false)?;
    assert_eq!(p.merge_updates(), 1);
    assert_eq!(db.apply_sync(p, false)?, 1);
    let rows: Value = serde_json::from_slice(&db.export_data(false)?)?;
    assert_eq!(rows[0]["face"], "");
    assert_eq!(rows[0]["userName"], "甲");
    let p = db.preview_data(HISTORY.as_bytes(), true)?;
    db.apply_sync(p, false)?;
    let incoming = br#"[{"siteId":"bilibili","roomId":"001","updateTime":"2026-12-20T12:00:00Z"}]"#;
    let p = db.preview_data(incoming, true)?;
    assert_eq!((p.local_times(), p.merge_updates()), (1, 1));
    assert_eq!(db.apply_sync(p, false)?, 1);
    let rows: Value = serde_json::from_slice(&db.export_data(true)?)?;
    assert_eq!(rows[0]["userName"], "丙");
    Ok(())
}

#[test]
fn history_normalization_uses_the_newest_instant_with_fractional_seconds() -> Result<()> {
    let (_dir, mut db, _) = sample("[]");
    let rows = json!([
        {"siteId":"douyin","roomId":"42","userName":"旧","updateTime":"2026-11-07T03:04:05.678Z"},
        {"siteId":"DOUYIN","roomId":"live.douyin.com/42","userName":"新","updateTime":"2026-11-07T11:04:05.678001+08:00"},
        {"siteId":"douyin","roomId":"42","userName":"同刻","updateTime":"2026-11-07T03:04:05.678001Z"}
    ]);
    let p = db.preview_data(&serde_json::to_vec(&rows)?, true)?;
    assert_eq!(
        (p.added, p.duplicates(), p.normalized(), p.local_times()),
        (1, 2, 1, 0)
    );
    assert_eq!(db.apply_sync(p, false)?, 1);
    let data: Value = serde_json::from_slice(&db.export_data(true)?)?;
    assert_eq!(data[0]["userName"], "新");
    assert_eq!(data[0]["updateTime"], rows[1]["updateTime"]);
    Ok(())
}

#[test]
fn no_op_sync_preserves_previous_undo_across_reopen_but_checks_the_revision() -> Result<()> {
    for (input, history, before, after) in [
        (
            HISTORY,
            true,
            "2026-11-07T03:04:05.678Z",
            "2026-11-07T11:04:05.678+08:00",
        ),
        (
            HISTORY,
            true,
            "2026-11-07T03:04:05.678Z",
            "2026-11-07T11:04:05.677+08:00",
        ),
        (
            FAVORITES,
            false,
            "2026-01-18 12:00:00.1",
            "2026-01-18 12:00:01.1",
        ),
    ] {
        let (dir, mut db, _) = sample(input);
        let initial = db.preview_data(input.as_bytes(), history)?;
        assert_eq!(initial.local_times(), usize::from(history));
        assert_eq!(db.apply_sync(initial, false)?, 2);
        let data = db.export_data(history)?;
        let same = db.preview_data(&data, history)?;
        assert_eq!(same.overlay_removals(), Some(0));
        assert!(!same.has_overlay_changes());
        assert_eq!(db.apply_sync(same, true)?, 0);
        let other = input.replace(before, after);
        let p = db.preview_data(other.as_bytes(), history)?;
        assert_eq!((p.unchanged(), p.conflicts, p.merge_updates()), (1, 1, 0));
        assert!(!p.has_merge_changes() && p.has_overlay_changes());
        assert_eq!(db.apply_sync(p, false)?, 0);
        assert_eq!(db.export_data(history)?, data);
        drop(db);
        let mut db = Store::open(dir.path().join("client.db"))?;
        let stale = db.preview_data(other.as_bytes(), history)?;
        assert_eq!(db.undo_exchange()?, 2);
        assert!(db.apply_sync(stale, false).is_err());
        assert_eq!(db.export_data(history)?, b"[]");
    }
    Ok(())
}
