use super::*;
use tempfile::{TempDir, tempdir};

const BASE: &[u8] = br#"[
    {"id":"g","tag":"main","userId":["huya_a","huya_b"]},
    {"id":"e","tag":"empty","userId":[]},
    {"id":"o","tag":"other","userId":["douyu_7"]}
]"#;

fn seeded() -> Result<(TempDir, Store)> {
    let dir = tempdir()?;
    let mut db = Store::open(dir.path().join("tags.db"))?;
    let plan = db.preview_tags(BASE)?;
    assert_eq!(db.apply_sync(plan, false)?, 3);
    Ok((dir, db))
}

#[test]
fn local_tag_editor_checks_previous_order_and_can_undo_last_deletion() -> Result<()> {
    let (_dir, mut db) = seeded()?;
    let original = db.export_tags()?;
    let one = br#"[{"id":"g","tag":"renamed","userId":["huya_b"]}]"#;
    db.save_local_tags(&original, one)?;
    assert_eq!(db.favorite_tag("huya", "b")?.as_deref(), Some("renamed"));
    assert!(db.save_local_tags(&original, b"[]").is_err());
    let current = db.export_tags()?;
    db.save_local_tags(&current, b"[]")?;
    assert_eq!(db.export_tags()?, b"[]");
    assert_eq!(db.undo_exchange()?, 1);
    assert_eq!(db.export_tags()?, current);
    let empty = db.preview_tags(b"[]")?;
    assert!(db.apply_sync(empty, true).is_err());
    Ok(())
}

#[test]
fn duplicate_names_count_source_rows_and_keep_members() -> Result<()> {
    let (_dir, db) = seeded()?;
    let preview = db.preview_tags(
        br#"[
            {"id":"g","tag":"main","userId":["huya_a","huya_a"]},
            {"id":"extra","tag":"main","userId":["huya_a","huya_b"]},
            {"id":"e","tag":"empty","userId":[]}
        ]"#,
    )?;
    assert_eq!(
        (preview.added, preview.conflicts, preview.skipped),
        (0, 0, 3)
    );
    assert_eq!(preview.duplicates(), 1);
    assert_eq!(preview.unchanged(), 2);
    assert_eq!(preview.skipped, preview.duplicates() + preview.unchanged());
    assert_eq!(preview.tag_count(), Some(2));
    assert_eq!(db.export_for_preview(&preview)?.1, Some(1));
    assert!(!preview.has_merge_changes());
    Ok(())
}

#[test]
fn merge_ignores_order_and_omissions_without_replacing_undo() -> Result<()> {
    let (_dir, mut db) = seeded()?;
    let original = db.export_tags()?;
    let writes = db.db.total_changes();
    let cases: &[(&[u8], usize, usize)] = &[
        (BASE, 0, 3),
        (
            br#"[{"id":"g","tag":"main","userId":["huya_b","huya_a"]}]"#,
            1,
            0,
        ),
        (br#"[{"id":"g","tag":"main","userId":["huya_b"]}]"#, 1, 0),
        (br#"[{"id":"g","tag":"main","userId":[]}]"#, 1, 0),
        (b"[]", 0, 0),
    ];
    for &(source, conflicts, skipped) in cases {
        let preview = db.preview_tags(source)?;
        assert_eq!((preview.conflicts, preview.skipped), (conflicts, skipped));
        assert_eq!(preview.merge_updates(), 0);
        assert!(!preview.has_merge_changes());
        let tags = preview.tags.as_ref().unwrap();
        assert!(!tags.has_changes(Policy::ReplaceConflicts));
        assert!(!tags.has_changes(Policy::Add));
        assert_eq!(db.apply_sync(preview, false)?, 0);
    }
    let same = db.preview_tags(BASE)?;
    assert!(!same.has_overlay_changes());
    assert_eq!(db.apply_sync(same, true)?, 0);
    assert_eq!(db.db.total_changes(), writes);
    assert_eq!(db.export_tags()?, original);
    assert_eq!(db.undo_exchange()?, 3);
    assert_eq!(db.export_tags()?, b"[]");
    Ok(())
}

#[test]
fn merge_counts_only_changed_groups_and_keeps_local_only_members() -> Result<()> {
    let (_dir, mut db) = seeded()?;
    let original = db.export_tags()?;
    db.db.execute_batch(
        "CREATE TRIGGER redundant_id BEFORE UPDATE ON favorite_tags WHEN old.id=new.id
             BEGIN SELECT RAISE(ABORT,'unchanged id'); END;
         CREATE TRIGGER redundant_member BEFORE UPDATE ON favorite_members WHEN old.tag=new.tag
             BEGIN SELECT RAISE(ABORT,'unchanged member'); END;",
    )?;
    let preview = db.preview_tags(
        br#"[
            {"id":"g","tag":"main","userId":["huya_b"]},
            {"id":"e","tag":"empty","userId":["douyu_7","huya_c"]},
            {"id":"renamed","tag":"other","userId":[]},
            {"id":"new","tag":"new","userId":[]}
        ]"#,
    )?;
    assert_eq!((preview.added, preview.conflicts), (1, 3));
    assert_eq!(preview.merge_updates(), 2);
    assert_eq!(db.apply_sync(preview, false)?, 3);
    assert_eq!(db.favorite_tag("huya", "a")?.as_deref(), Some("main"));
    assert_eq!(db.favorite_tag("huya", "c")?.as_deref(), Some("empty"));
    assert_eq!(db.favorite_tag("douyu", "7")?.as_deref(), Some("empty"));
    let rows: Value = serde_json::from_slice(&db.export_tags()?)?;
    assert_eq!(rows[2]["id"], "renamed");
    assert_eq!(rows[3]["tag"], "new");
    assert_eq!(db.undo_exchange()?, 3);
    assert_eq!(db.export_tags()?, original);
    Ok(())
}

#[test]
fn overlay_can_reorder_groups_and_remove_members_ignored_by_merge() -> Result<()> {
    let (_dir, mut db) = seeded()?;
    let rows: Value = serde_json::from_slice(BASE)?;
    let mut reversed = json!([rows[2], rows[1], rows[0]]);
    let plan = db.preview_tags(&serde_json::to_vec(&reversed)?)?;
    assert_eq!(plan.skipped, 3);
    assert!(!plan.has_merge_changes());
    assert!(plan.has_overlay_changes());
    assert_eq!(db.apply_sync(plan, true)?, 2);
    assert_eq!(
        serde_json::from_slice::<Value>(&db.export_tags()?)?,
        reversed
    );
    reversed[2]["userId"] = json!(["huya_b"]);
    let plan = db.preview_tags(&serde_json::to_vec(&reversed)?)?;
    assert_eq!(plan.merge_updates(), 0);
    assert!(plan.has_overlay_changes());
    assert_eq!(db.apply_sync(plan, true)?, 1);
    assert!(db.favorite_tag("huya", "a")?.is_none());
    assert_eq!(db.undo_exchange()?, 1);
    assert_eq!(db.favorite_tag("huya", "a")?.as_deref(), Some("main"));
    Ok(())
}

#[test]
fn standalone_add_fills_only_unassigned_members_and_skips_taken_ids() -> Result<()> {
    let (_dir, mut db) = seeded()?;
    let original = db.export_tags()?;
    let source = br#"[
        {"id":"unused","tag":"main","userId":["huya_c","douyu_7"]},
        {"id":"e","tag":"collision","userId":["huya_d"]}
    ]"#;
    let plan = db.preview_tags(source)?;
    assert_eq!(db.apply_exchange(plan, false)?, 1);
    assert_eq!(db.favorite_tag("huya", "c")?.as_deref(), Some("main"));
    assert!(db.favorite_tag("huya", "d")?.is_none());
    assert_eq!(db.favorite_tag("douyu", "7")?.as_deref(), Some("other"));
    let again = db.preview_tags(source)?;
    assert!(!again.tags.unwrap().has_changes(Policy::Add));
    assert_eq!(db.undo_exchange()?, 1);
    assert_eq!(db.export_tags()?, original);
    Ok(())
}

#[test]
fn combined_explicit_members_win_and_replays_keep_the_original_undo() -> Result<()> {
    let favorites = r#"[{"siteId":"huya","id":"huya_a","roomId":"a","userName":"A",
        "face":"","tag":"全部","addTime":"2026-01-18T12:00:00Z"}]"#;
    for (overlay, inline) in [
        (false, "全部"),
        (true, "全部"),
        (false, "obsolete"),
        (true, "obsolete"),
    ] {
        let (_dir, mut db) = seeded()?;
        let favorites = favorites.replace("全部", inline);
        let before = db.export_tags()?;
        let preview = db.preview_favorites_with_tags(favorites.as_bytes(), BASE)?;
        assert_eq!(preview.tag_count(), Some(3));
        assert!(!preview.tags.as_ref().unwrap().has_changes(Policy::Merge));
        assert_eq!(db.apply_sync(preview, overlay)?, 1);
        assert_eq!(db.favorite_tag("huya", "a")?.as_deref(), Some("main"));
        let groups = db.favorite_tags()?;
        assert_eq!(groups[1].0, "empty");
        assert!(groups[1].1.is_empty());
        assert_eq!(db.export_tags()?, before);
        let writes = db.db.total_changes();
        let repeat = db.preview_favorites_with_tags(favorites.as_bytes(), BASE)?;
        assert_eq!(
            (repeat.conflicts, repeat.skipped, repeat.unchanged()),
            (0, 1, 1)
        );
        assert!(!repeat.has_merge_changes() && !repeat.has_overlay_changes());
        assert_eq!(db.apply_sync(repeat, overlay)?, 0);
        assert_eq!(db.db.total_changes(), writes);
        assert_eq!(db.undo_exchange()?, 1);
        assert_eq!(db.export_tags()?, before);
    }
    Ok(())
}

#[test]
fn combined_overlay_reuses_inline_fallback_but_removes_unlisted_pending_members() -> Result<()> {
    let dir = tempdir()?;
    let mut db = Store::open(dir.path().join("partial.db"))?;
    let favorites = br#"[
        {"siteId":"huya","id":"huya_a","roomId":"a","tag":"main","addTime":"2026-01-18T12:00:00Z"},
        {"siteId":"huya","id":"huya_b","roomId":"b","tag":"inline","addTime":"2026-01-18T12:00:00Z"}
    ]"#;
    let tags = br#"[
        {"id":"g","tag":"main","userId":[]},
        {"id":"e","tag":"empty","userId":[]}
    ]"#;
    let initial = db.preview_favorites_with_tags(favorites, tags)?;
    let applied = db.apply_sync(initial, true)?;
    let before = db.export_tags()?;
    assert_eq!(db.favorite_tag("huya", "a")?.as_deref(), Some("main"));
    assert_eq!(db.favorite_tag("huya", "b")?.as_deref(), Some("inline"));
    let repeat = db.preview_favorites_with_tags(favorites, tags)?;
    assert_eq!(repeat.overlay_removals(), Some(0));
    assert!(!repeat.has_merge_changes() && !repeat.has_overlay_changes());
    assert_eq!(db.apply_sync(repeat, true)?, 0);
    assert_eq!(db.export_tags()?, before);
    assert_eq!(db.undo_exchange()?, applied);
    assert_eq!(db.export_tags()?, b"[]");

    let restore = db.preview_favorites_with_tags(favorites, tags)?;
    db.apply_sync(restore, true)?;
    let extra = db.preview_tags(br#"[{"id":"g","tag":"main","userId":["huya_pending"]}]"#)?;
    db.apply_sync(extra, false)?;
    let remove = db.preview_favorites_with_tags(favorites, tags)?;
    assert!(remove.has_overlay_changes());
    db.apply_sync(remove, true)?;
    assert!(db.favorite_tag("huya", "pending")?.is_none());
    assert_eq!(db.favorite_tag("huya", "a")?.as_deref(), Some("main"));
    Ok(())
}

#[test]
fn combined_tag_only_updates_respect_add_only_and_undo() -> Result<()> {
    let (_dir, mut db) = seeded()?;
    let before = db.export_tags()?;
    let incoming = br#"[{"id":"e","tag":"empty","userId":["huya_c"]}]"#;
    let add = db.preview_favorites_with_tags(b"[]", incoming)?;
    assert_eq!(db.apply_exchange(add, false)?, 0);
    assert_eq!(db.export_tags()?, before);
    let merge = db.preview_favorites_with_tags(b"[]", incoming)?;
    assert_eq!(
        (merge.added, merge.conflicts, merge.tag_count()),
        (0, 0, Some(1))
    );
    assert_eq!(merge.merge_updates(), 0);
    assert!(merge.has_merge_changes());
    assert_eq!(merge.tags.as_ref().unwrap().merge_updates(), 1);
    assert_eq!(db.apply_sync(merge, false)?, 1);
    assert_eq!(db.favorite_tag("huya", "c")?.as_deref(), Some("empty"));
    let repeat = db.preview_favorites_with_tags(b"[]", incoming)?;
    assert_eq!(db.apply_sync(repeat, false)?, 0);
    assert_eq!(db.undo_exchange()?, 1);
    assert_eq!(db.export_tags()?, before);
    Ok(())
}
