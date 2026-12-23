use super::*;
use crate::Room;
use tempfile::{TempDir, tempdir};

mod preview;

// 与 UWP FavoriteVM.Output（Simple Live）及 SyncVM.SendHistory 的 JsonProperty 命名和时间后缀一致。
const FAVORITES: &str = r#"[
    {"siteId":"huya","id":"huya_007","roomId":"007","userName":"甲","face":"https://img.example/1.png","addTime":"2026-12-17 13:14:15.12"},
    {"siteId":"douyu","id":"douyu_007","roomId":"007","userName":"乙","face":"","addTime":"2026-01-18 12:00:00.1"}
]"#;
const HISTORY: &str = r#"[
    {"siteId":"bilibili","id":"bilibili_001","roomId":"001","userName":"丙","face":"","updateTime":"2026-12-17 13:14:15.12"},
    {"siteId":"douyin","id":"douyin_42","roomId":"42","userName":"丁","face":"","updateTime":"2026-11-07T03:04:05.678Z"}
]"#;

fn sample(json: &str) -> (TempDir, Store, PathBuf) {
    let temp = tempdir().unwrap();
    let file = temp.path().join("sample.json");
    fs::write(&file, json).unwrap();
    let db = Store::open(temp.path().join("client.db")).unwrap();
    (temp, db, file)
}

fn room(site: &str, id: &str, anchor: &str) -> Room {
    Room {
        site: site.into(),
        id: id.into(),
        anchor: anchor.into(),
        title: "保留标题".into(),
        cover: "保留封面".into(),
        ..Default::default()
    }
}

fn write_file(db: &mut Store, path: &Path, history: bool, replace: bool) -> usize {
    let p = db.preview_exchange(path, history).unwrap();
    db.apply_exchange(p, replace).unwrap()
}

#[test]
fn upload_counts_remote_only_and_duplicate_rows_but_keeps_conflicting_keys() -> Result<()> {
    let (_dir, mut db, _) = sample(FAVORITES);
    db.set_favorite(&room("huya", "007", "本地"), true)?;
    let rows: Value = serde_json::from_str(FAVORITES)?;
    let remote = json!([rows[0], rows[0], rows[1]]);
    let plan = db.preview_list(&serde_json::to_vec(&remote)?, List::Favorites)?;
    assert_eq!((plan.added, plan.conflicts, plan.skipped), (1, 1, 1));
    let (local, removed) = db.export_for_preview(&plan)?;
    assert_eq!(removed, Some(2));
    assert_eq!(read_rows(&local)?.len(), 1);
    db.set_favorite(&room("douyu", "007", "同号"), true)?;
    assert!(db.export_for_preview(&plan).is_err());
    let invalid = db.preview_data(br#"[{}]"#, true)?;
    assert_eq!(db.export_for_preview(&invalid)?.1, None);
    let plan = db.preview_data(HISTORY.as_bytes(), true)?;
    assert_eq!(db.export_for_preview(&plan)?.1, Some(2));
    db.apply_exchange(plan, false)?;
    let same = db.preview_data(HISTORY.as_bytes(), true)?;
    assert_eq!(db.export_for_preview(&same)?.1, Some(0));
    let words = db.preview_list(br#"["A","B"]"#, List::Keywords)?;
    db.apply_exchange(words, false)?;
    let words = db.preview_list(br#"["A","A","C"]"#, List::Keywords)?;
    assert_eq!(db.export_for_preview(&words)?.1, Some(2));
    Ok(())
}

#[test]
fn syncvm_snapshots_roundtrip_without_retaining_source_buffers() {
    let tmp = tempdir().unwrap();
    let mut sender = Store::open(tmp.path().join("sender.db")).unwrap();
    let mut receiver = Store::open(tmp.path().join("receiver.db")).unwrap();
    for (history, fixture) in [(false, FAVORITES), (true, HISTORY)] {
        assert_eq!(sender.export_data(history).unwrap(), b"[]");
        let mut input = fixture.as_bytes().to_vec();
        let p = sender.preview_data(&input, history).unwrap();
        input.fill(0);
        assert_eq!((p.added, p.conflicts, p.skipped), (2, 0, 0));
        assert_eq!(sender.apply_exchange(p, false).unwrap(), 2);

        let bytes = sender.export_data(history).unwrap();
        let actual: Value = serde_json::from_slice(&bytes).unwrap();
        let mut expected: Value = serde_json::from_str(fixture).unwrap();
        if !history {
            // 旧版 UWP 没有标签。补齐 Flutter 默认分组，保留关注时间。
            for i in 0..2 {
                assert!(valid_time(actual[i]["addTime"].as_str().unwrap()));
                expected[i]["tag"] = json!("全部");
            }
        }
        assert_eq!(actual, expected);
        let p = receiver.preview_data(&bytes, history).unwrap();
        drop(bytes);
        assert_eq!(receiver.apply_exchange(p, false).unwrap(), 2);
        assert_eq!(
            receiver
                .preview_data(fixture.as_bytes(), history)
                .unwrap()
                .skipped,
            2
        );
        assert_eq!(receiver.undo_exchange().unwrap(), 2);
        assert_eq!(receiver.export_data(history).unwrap(), b"[]");
    }
}

#[test]
fn stale_memory_previews_fail_before_changing_data_or_undo_log() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("client.db");
    let mut db = Store::open(&path).unwrap();
    let mut other = Store::open(&path).unwrap();
    let p = db.preview_data(HISTORY.as_bytes(), true).unwrap();
    assert_eq!(db.apply_exchange(p, true).unwrap(), 2);
    let outside = room("huya", "999", "无关的修改");
    let preview = || db.preview_data(FAVORITES.as_bytes(), false).unwrap();
    assert!(other.apply_exchange(preview(), true).is_err());
    let p = preview();
    db.set_favorite(&outside, true).unwrap();
    assert!(db.apply_exchange(p, true).is_err());
    let p = db.preview_data(FAVORITES.as_bytes(), false).unwrap();
    other.set_favorite(&outside, false).unwrap();
    assert!(db.apply_exchange(p, true).is_err());
    assert!(db.favorites(0, 10).unwrap().is_empty());
    assert_eq!(db.undo_exchange().unwrap(), 2);
    assert!(db.history(0, 10).unwrap().is_empty());
}

#[test]
fn simple_live_roundtrip_preserves_ids_order_and_existing_files() {
    let (tmp, mut db, file) = sample(FAVORITES);
    assert_eq!(db.undo_exchange().unwrap(), 0);
    let preview = db.preview_exchange(&file, false).unwrap();
    assert_eq!(
        (preview.added, preview.conflicts, preview.skipped),
        (2, 0, 0)
    );
    assert!(db.favorites(0, 10).unwrap().is_empty());
    assert_eq!(db.apply_exchange(preview, false).unwrap(), 2);
    let favorites = db.favorites(0, 10).unwrap();
    assert_eq!(favorites[0].id, "007");
    assert_eq!(favorites[0].site, "huya");
    assert_eq!(favorites[1].anchor, "乙");
    let export = tmp.path().join("favorite.json");
    assert_eq!(db.export_favorites(&export).unwrap(), 2);
    let bytes = fs::read(&export).unwrap();
    let rows: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(rows[0]["id"], "huya_007");
    assert_eq!(rows[0]["userName"], "甲");
    assert!(valid_time(rows[0]["addTime"].as_str().unwrap()));
    assert_eq!(rows[0]["tag"], "全部");
    assert_eq!(rows[0].as_object().unwrap().len(), 7);
    assert!(db.export_history(&export).is_err());
    assert_eq!(fs::read(&export).unwrap(), bytes);
    let mut other = Store::open(tmp.path().join("other.db")).unwrap();
    assert_eq!(write_file(&mut other, &export, false, false), 2);
    assert_eq!(other.favorites(0, 10).unwrap(), favorites);
}

#[test]
fn history_retains_month_suffix_utc_and_prior_import_references() {
    let (tmp, mut db, file) = sample(HISTORY);
    db.db.execute_batch(
        "INSERT INTO import_batches(id,digest,source_favorites,source_history) VALUES(1,'test',0,1);
         INSERT INTO history(site,room_id,title,anchor,avatar,cover,watched_at,imported_by)
         VALUES('bilibili','001','标题','原始','','','2025-01-03 00:00:00',1);"
    ).unwrap();
    let before = db.history_entries(0, 10).unwrap();
    let preview = db.preview_exchange(&file, true).unwrap();
    assert_eq!((preview.added, preview.conflicts), (1, 1));
    assert_eq!(db.apply_exchange(preview, true).unwrap(), 2);
    let export = tmp.path().join("history.json");
    assert_eq!(db.export_history(&export).unwrap(), 2);
    let actual: Value = serde_json::from_slice(&fs::read(&export).unwrap()).unwrap();
    assert_eq!(actual, serde_json::from_str::<Value>(HISTORY).unwrap());
    assert_eq!(db.undo_exchange().unwrap(), 2);
    assert_eq!(db.history_entries(0, 10).unwrap(), before);
    assert_eq!(db.undo_exchange().unwrap(), 0);
}

#[test]
fn only_replace_conflicts_and_undo_after_reopen() {
    let (tmp, mut db, file) = sample(FAVORITES);
    let existing = room("huya", "007", "旧名");
    db.set_favorite(&existing, true).unwrap();
    db.set_favorite(&room("douyin", "77", "未涉及"), true)
        .unwrap();
    assert_eq!(write_file(&mut db, &file, false, false), 1);
    assert!(db.favorites(0, 10).unwrap().contains(&existing));
    assert_eq!(write_file(&mut db, &file, false, true), 1);
    let new = db
        .favorites(0, 10)
        .unwrap()
        .into_iter()
        .find(|r| r.site == "huya")
        .unwrap();
    assert_eq!(new.title, existing.title);
    assert_eq!(new.cover, existing.cover);
    assert_eq!(new.anchor, "甲");
    drop(db);
    let mut db = Store::open(tmp.path().join("client.db")).unwrap();
    assert_eq!(db.undo_exchange().unwrap(), 1);
    let current = db.favorites(0, 10).unwrap();
    assert!(current.contains(&existing));
    assert_eq!(current.len(), 3);
}

#[test]
fn undo_skips_later_edits_and_recreated_rows_without_touching_new_keys() {
    let (_tmp, mut db, file) = sample(FAVORITES);
    assert_eq!(write_file(&mut db, &file, false, true), 2);
    let edited = room("huya", "007", "手动更名");
    db.set_favorite(&edited, true).unwrap();
    let outside = room("huya", "999", "后续添加");
    db.set_favorite(&outside, true).unwrap();
    assert_eq!(db.undo_exchange().unwrap(), 1);
    assert_eq!(db.favorites(0, 10).unwrap(), vec![outside, edited]);
    assert_eq!(write_file(&mut db, &file, false, false), 1);
    let recreated = db.favorites(0, 1).unwrap().remove(0);
    db.set_favorite(&recreated, false).unwrap();
    db.set_favorite(&recreated, true).unwrap();
    assert_eq!(db.undo_exchange().unwrap(), 0);
    assert!(db.is_favorite(&recreated.site, &recreated.id).unwrap());
}

#[test]
fn same_history_key_watched_again_is_not_undone() {
    let (_tmp, mut db, file) = sample(HISTORY);
    assert_eq!(write_file(&mut db, &file, true, true), 2);
    let new = room("bilibili", "001", "新记录");
    db.record_watch(&new).unwrap();
    assert_eq!(db.undo_exchange().unwrap(), 1);
    assert_eq!(db.history(0, 10).unwrap(), vec![new]);
}

#[test]
fn stale_source_or_database_fails_without_writing() {
    let (tmp, mut db, file) = sample(FAVORITES);
    let p = db.preview_exchange(&file, false).unwrap();
    fs::write(&file, "[]").unwrap();
    assert!(db.apply_exchange(p, true).is_err());
    fs::write(&file, FAVORITES).unwrap();
    let p = db.preview_exchange(&file, false).unwrap();
    let r = room("huya", "outside", "编辑");
    db.set_favorite(&r, true).unwrap();
    assert!(db.apply_exchange(p, true).is_err());
    let p = db.preview_exchange(&file, false).unwrap();
    let other = Store::open(tmp.path().join("client.db")).unwrap();
    other.set_favorite(&r, false).unwrap();
    assert!(db.apply_exchange(p, true).is_err());
    assert!(db.favorites(0, 10).unwrap().is_empty());
}

#[test]
fn reopened_database_needs_a_new_preview_even_if_data_version_resets() {
    let (tmp, db, file) = sample(FAVORITES);
    let p = db.preview_exchange(&file, false).unwrap();
    db.set_favorite(&room("huya", "outside", "新关注"), true)
        .unwrap();
    drop(db);
    let mut reopened = Store::open(tmp.path().join("client.db")).unwrap();
    assert!(reopened.apply_exchange(p, true).is_err());
    assert_eq!(reopened.favorites(0, 10).unwrap().len(), 1);
    assert_eq!(write_file(&mut reopened, &file, false, true), 2);
}

#[test]
fn empty_confirmation_does_not_undo_a_previous_batch() {
    let (_tmp, mut db, file) = sample(FAVORITES);
    assert_eq!(write_file(&mut db, &file, false, true), 2);
    let p = db.preview_exchange(&file, false).unwrap();
    assert_eq!((p.added, p.conflicts, p.skipped), (0, 0, 2));
    assert_eq!(db.apply_exchange(p, true).unwrap(), 0);
    assert_eq!(db.undo_exchange().unwrap(), 0);
    assert_eq!(db.favorites(0, 10).unwrap().len(), 2);
}

#[test]
fn malformed_duplicates_and_wrong_kind_are_never_applied() {
    let (_tmp, mut db, file) = sample(HISTORY);
    assert_eq!(db.preview_exchange(&file, false).unwrap().skipped, 2);
    fs::write(&file, b"{}").unwrap();
    assert!(db.preview_exchange(&file, false).is_err());
    fs::write(
        &file,
        "\u{feff}[
        {\"siteId\":\"huya\",\"roomId\":\"7\",\"updateTime\":\"2025-02-29 00:00:00\"},
        {\"siteId\":\"unknown\",\"roomId\":\"7\",\"updateTime\":\"2026-01-01 00:00:00\"},
        {\"siteId\":\"huya\",\"roomId\":\"7\",\"updateTime\":\"2026-01-01 00:00:00\"},
        {\"siteId\":\"huya\",\"roomId\":7,\"updateTime\":\"2026-01-01 00:00:00\"},
        {\"siteId\":\"huya\",\"roomId\":\"7?sig=xyz\",\"updateTime\":\"2026-01-01 00:00:00\"}
    ]",
    )
    .unwrap();
    let p = db.preview_exchange(&file, true).unwrap();
    assert_eq!((p.added, p.skipped), (1, 4));
    assert_eq!(db.apply_exchange(p, true).unwrap(), 1);
    assert_eq!(db.history(0, 10).unwrap().len(), 1);
}

#[test]
fn write_failure_rolls_back_rows_and_previous_undo_log() {
    let (_tmp, mut db, file) = sample(HISTORY);
    assert_eq!(write_file(&mut db, &file, true, false), 2);
    db.db
        .execute_batch(
            "CREATE TRIGGER simulate_error BEFORE INSERT ON favorites
          WHEN NEW.site='huya' BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        )
        .unwrap();
    fs::write(&file, FAVORITES).unwrap();
    let p = db.preview_exchange(&file, false).unwrap();
    assert!(db.apply_exchange(p, true).is_err());
    assert!(db.favorites(0, 10).unwrap().is_empty());
    assert_eq!(db.undo_exchange().unwrap(), 2);
    assert!(db.history_entries(0, 10).unwrap().is_empty());
}

#[test]
fn bounded_rows_reject_extra_input_and_skip_oversized_records() {
    assert!(read_rows(b"[] []").is_err());
    let too_many = format!("[{}0]", "0,".repeat(MAX_ROWS));
    assert!(read_rows(too_many.as_bytes()).is_err());
    let oversized = json!([
        {"siteId":"huya","roomId":"42","ignored":"a".repeat(MAX_ROW_BYTES)},
        {"siteId":"huya","roomId":"43","userName":"示例"}
    ]);
    let (_tmp, mut db, file) = sample(&oversized.to_string());
    let mut padded = b"[]".to_vec();
    padded.resize(LIMIT as usize, b' ');
    assert_eq!(db.preview_data(&padded, false).unwrap().added, 0);
    padded.push(b' ');
    assert!(db.preview_data(&padded, false).is_err());
    assert!(db.preview_data(too_many.as_bytes(), false).is_err());
    let p = db.preview_exchange(&file, false).unwrap();
    assert_eq!((p.added, p.skipped), (1, 1));
    assert_eq!(db.apply_exchange(p, false).unwrap(), 1);
    assert_eq!(db.favorites(0, 1).unwrap()[0].id, "43");
    File::create(&file).unwrap().set_len(LIMIT + 1).unwrap();
    assert!(db.preview_exchange(&file, false).is_err());
}

#[test]
fn keep_image_size_suffix_and_discard_query_and_userinfo() {
    assert_eq!(
        photo("https://images.example/a.jpg@128w?x=1#y"),
        Some("https://images.example/a.jpg@128w")
    );
    assert_eq!(photo("https://user@example.invalid/a.jpg"), None);
    assert_eq!(photo("//account@example.invalid/image"), None);
}

#[test]
fn discarded_avatar_does_not_clear_existing_photo_but_explicit_empty_does() -> Result<()> {
    let (_dir, mut db, path) = sample(FAVORITES);
    assert_eq!(write_file(&mut db, &path, false, false), 2);
    let current_face = |db: &Store| -> Result<Value> {
        let rows: Vec<Value> = serde_json::from_slice(&db.export_data(false)?)?;
        Ok(rows.iter().find(|r| r["id"] == "huya_007").unwrap()["face"].clone())
    };
    let before = current_face(&db)?;
    assert_eq!(before, "https://img.example/1.png");
    for face in ["//user@example.invalid/a", "?private", "  "] {
        let raw = json!([{"siteId":"huya","roomId":"007","face":face}]);
        let plan = db.preview_data(&serde_json::to_vec(&raw)?, false)?;
        assert!(!plan.has_merge_changes());
        assert_eq!(db.apply_sync(plan, false)?, 0);
        assert_eq!(current_face(&db)?, before);
    }
    let changed =
        br#"[{"siteId":"huya","roomId":"007","userName":"new","face":"//user@example.invalid/a"}]"#;
    let plan = db.preview_data(changed, false)?;
    assert_eq!(db.apply_sync(plan, false)?, 1);
    assert_eq!(current_face(&db)?, before);
    let clear = br#"[{"siteId":"huya","roomId":"007","face":""}]"#;
    let plan = db.preview_data(clear, false)?;
    assert_eq!(db.apply_sync(plan, false)?, 1);
    assert_eq!(current_face(&db)?, "");
    Ok(())
}

#[test]
fn legacy_placeholders_preserve_existing_details_and_do_not_become_display_names() -> Result<()> {
    let (_dir, mut db, path) = sample(FAVORITES);
    assert_eq!(write_file(&mut db, &path, false, false), 2);
    let before = db.export_data(false)?;
    let same = br#"[{"siteId":"huya","roomId":"007","userName":" ","face":" "}]"#;
    let plan = db.preview_data(same, false)?;
    assert_eq!(plan.unchanged(), 1);
    assert_eq!(db.apply_sync(plan, false)?, 0);
    assert_eq!(db.export_data(false)?, before);
    let clear = br#"[{"siteId":"huya","roomId":"007","userName":"","face":""}]"#;
    let plan = db.preview_data(clear, false)?;
    assert_eq!(db.apply_sync(plan, false)?, 1);
    let favorites = db.favorites(0, 2)?;
    let cleared = favorites.iter().find(|room| room.id == "007").unwrap();
    assert!(cleared.anchor.is_empty() && cleared.avatar.is_empty());

    let new = br#"[{"siteId":"huya","roomId":"008","userName":" ","face":" "}]"#;
    let plan = db.preview_data(new, false)?;
    assert_eq!(db.apply_sync(plan, false)?, 1);
    let added = &db.favorites(0, 1)?[0];
    assert_eq!(added.id, "008");
    assert!(added.anchor.is_empty() && added.avatar.is_empty());
    Ok(())
}

fn current_words(db: &Store) -> Vec<String> {
    serde_json::from_slice(&db.export_list(List::Keywords).unwrap()).unwrap()
}

#[test]
fn keyword_file_roundtrip_preview_undo_keep_unrelated_settings() -> Result<()> {
    let (dir, mut db, file) = sample(r#"["甲"," 乙","乙"]"#);
    db.set_setting(
        PREFERENCES,
        &json!({"volume":7,"keyword":"甲","keep_super_chat":false,"other":42}).to_string(),
    )?;
    let preview = db.preview_list_file(&file, List::Keywords)?;
    assert_eq!(
        (preview.added, preview.conflicts, preview.skipped),
        (1, 0, 2)
    );
    assert_eq!(current_words(&db), ["甲"]);
    assert!(!format!("{preview:?}").contains("甲"));
    assert_eq!(db.apply_exchange(preview, false)?, 1);
    assert_eq!(current_words(&db), ["甲", "乙"]);
    let out = dir.path().join("words.json");
    assert_eq!(db.export_list_file(&out, List::Keywords)?, 2);
    assert_eq!(fs::read_to_string(&out)?, r#"["甲","乙"]"#);
    assert!(db.export_list_file(&out, List::Keywords).is_err());
    let mut value: Value = serde_json::from_str(&db.setting(PREFERENCES)?.unwrap())?;
    assert_eq!(value["other"], 42);
    assert_eq!(value["keep_super_chat"], false);
    value["volume"] = json!(51);
    db.set_setting(PREFERENCES, &value.to_string())?;
    drop(db);
    let mut db = Store::open(dir.path().join("client.db"))?;
    assert_eq!(db.undo_exchange()?, 1);
    assert_eq!(current_words(&db), ["甲"]);
    assert_eq!(db.undo_exchange()?, 0);
    assert_eq!(
        serde_json::from_str::<Value>(&db.setting(PREFERENCES)?.unwrap())?["volume"],
        51
    );
    Ok(())
}

#[test]
fn clearing_local_keywords_preserves_other_filters_and_can_be_undone_after_reopen() -> Result<()> {
    let (dir, mut db, _) = sample("[]");
    let mut prefs = json!({
        "keyword":"旧词", "patterns":["^测试.*"], "keep_super_chat":false,
        "special_filters":{"gift":true, "words":["其他"]}, "volume":37
    });
    db.set_setting(PREFERENCES, &prefs.to_string())?;
    let before = current_words(&db);
    assert_eq!(before, ["旧词"]);
    assert!(db.clear_keywords(&[]).is_err());
    assert_eq!(current_words(&db), before);
    db.clear_keywords(&before)?;
    assert_eq!(db.export_list(List::Keywords)?, b"[]");
    prefs["keywords"] = json!([]);
    prefs["keyword"] = Value::Null;
    let settings = |db: &Store| -> Result<Value> {
        Ok(serde_json::from_str(&db.setting(PREFERENCES)?.unwrap())?)
    };
    assert_eq!(settings(&db)?, prefs);
    db.clear_keywords(&[])?; // 空表重复保存不能吞掉删除操作的撤销记录。
    drop(db);
    let mut db = Store::open(dir.path().join("client.db"))?;
    assert!(current_words(&db).is_empty());
    assert_eq!(db.undo_exchange()?, 1);
    prefs["keyword"] = json!("旧词");
    prefs["keywords"] = json!(before);
    assert_eq!(settings(&db)?, prefs);
    assert_eq!(db.undo_exchange()?, 0);
    Ok(())
}

#[test]
fn empty_keyword_import_cannot_clear_or_replace_the_last_undo() -> Result<()> {
    let (_dir, mut db, file) = sample("[]");
    let plan = db.preview_list(br#"["local"]"#, List::Keywords)?;
    db.apply_exchange(plan, true)?;
    let plan = db.preview_list_file(&file, List::Keywords)?;
    assert!(db.apply_exchange(plan, true).is_err());
    let plan = db.preview_list_file(&file, List::Keywords)?;
    assert!(db.apply_sync(plan, true).is_err());
    assert_eq!(current_words(&db), ["local"]);
    assert_eq!(db.undo_exchange()?, 1);
    assert!(current_words(&db).is_empty());
    Ok(())
}

#[test]
fn full_sized_flutter_keyword_list_survives_player_preferences_and_file_export() -> Result<()> {
    let (dir, mut db, _) = sample("[]");
    let words: Vec<_> = (0..simple_live_exchange::MAX_KEYWORDS)
        .map(|n| format!("{}{:03}", "屏".repeat(61), n))
        .collect();
    let plan = db.preview_list(&serde_json::to_vec(&words)?, List::Keywords)?;
    assert_eq!(db.apply_sync(plan, false)?, words.len());
    assert_eq!(db.player_defaults()?.keywords, words);
    let output = dir.path().join("words.json");
    assert_eq!(db.export_list_file(&output, List::Keywords)?, words.len());
    assert_eq!(db.preview_list_file(&output, List::Keywords)?.added, 0);
    assert_eq!(db.undo_exchange()?, words.len());
    assert!(current_words(&db).is_empty());
    Ok(())
}

#[test]
fn keyword_overflow_replace_and_undo_log_roll_back_together() -> Result<()> {
    let (_dir, mut db, _) = sample("[]");
    let full: Vec<_> = (0..simple_live_exchange::MAX_KEYWORDS)
        .map(|i| format!("T{i}"))
        .collect();
    let p = db.preview_list(&serde_json::to_vec(&full)?, List::Keywords)?;
    assert_eq!(db.apply_exchange(p, false)?, full.len());
    let p = db.preview_list(br#"["new"]"#, List::Keywords)?;
    assert!(!p.can_merge());
    assert!(db.apply_exchange(p, false).is_err());
    assert_eq!(current_words(&db), full);
    assert_eq!(db.undo_exchange()?, full.len());
    let p = db.preview_list(br#"["old"]"#, List::Keywords)?;
    db.apply_exchange(p, false)?;
    let p = db.preview_list(br#"["new"]"#, List::Keywords)?;
    assert_eq!((p.added, p.conflicts), (1, 1));
    assert_eq!(db.apply_exchange(p, true)?, 2);
    assert_eq!(current_words(&db), ["new"]);
    let empty = db.preview_list(b"[]", List::Keywords)?;
    assert!(db.apply_exchange(empty, true).is_err());
    assert_eq!(db.undo_exchange()?, 2);
    assert_eq!(current_words(&db), ["old"]);
    Ok(())
}

#[test]
fn stale_keyword_files_and_concurrent_updates_are_not_overwritten() -> Result<()> {
    let (dir, mut db, file) = sample(r#"["plain"]"#);
    let plan = db.preview_list_file(&file, List::Keywords)?;
    fs::write(&file, br#"["changed"]"#)?;
    assert!(db.apply_exchange(plan, false).is_err());
    let p = db.preview_list(br#"["a"]"#, List::Keywords)?;
    let other = Store::open(dir.path().join("client.db"))?;
    other.set_setting(PREFERENCES, r#"{"keywords":["remote"]}"#)?;
    assert!(db.apply_exchange(p, false).is_err());
    let initial = crate::PlayerDefaults::default();
    db.save_player_settings(json!({"volume":88,"keywords":[]}), &initial)?;
    assert_eq!(current_words(&db), ["remote"]);
    assert!(
        db.save_player_settings(json!({"keywords":["local"]}), &initial)
            .is_err()
    );
    assert_eq!(current_words(&db), ["remote"]);
    let p = db.preview_list(br#"["new"]"#, List::Keywords)?;
    db.apply_exchange(p, true)?;
    db.set_setting(PREFERENCES, r#"{"keywords":["manual"]}"#)?;
    assert_eq!(db.undo_exchange()?, 0);
    assert_eq!(current_words(&db), ["manual"]);
    for bad in [
        b"[{}]".as_slice(),
        br#"{"cookie":"bad"}"#,
        b"[false]",
        b"[null]",
    ] {
        assert!(db.preview_list(bad, List::Keywords).is_err());
    }
    Ok(())
}

#[test]
fn keyword_and_room_import_share_one_latest_undo() -> Result<()> {
    let (_dir, mut db, _) = sample("[]");
    let p = db.preview_list(FAVORITES.as_bytes(), List::Favorites)?;
    db.apply_exchange(p, false)?;
    let p = db.preview_list(br#"["only"]"#, List::Keywords)?;
    db.apply_exchange(p, false)?;
    assert_eq!(db.undo_exchange()?, 1);
    assert_eq!(db.undo_exchange()?, 0);
    assert_eq!(db.favorites(0, 20)?.len(), 2);
    Ok(())
}

const FLUTTER_FOLLOWS: &str = r#"[
    {"siteId":"huya","id":"huya_00_7","roomId":"00_7","userName":"甲","face":"https://img.example/a","tag":"游戏","addTime":"2026-12-17 13:14:15.126730"},
    {"siteId":"douyu","id":"douyu_007","roomId":"007","userName":"乙","face":"","tag":"全部","addTime":"2026-01-18 12:00:00.100Z"}
]"#;
const FLUTTER_TAGS: &str = r#"[
    {"id":"group-1","tag":"游戏","userId":["huya_00_7"]},
    {"id":"group-2","tag":"空分组","userId":[]}
]"#;

#[test]
fn flutter_files_and_text_keep_inline_tags_ids_and_original_timestamps() -> Result<()> {
    let (dir, mut db, file) = sample(FLUTTER_FOLLOWS);
    let plan = db.preview_list_file(&file, List::Favorites)?;
    db.apply_exchange(plan, false)?;
    let out = dir.path().join("SimpleLive_export.json");
    db.export_list_file(&out, List::Favorites)?;
    let expected = serde_json::from_str::<Value>(FLUTTER_FOLLOWS)?;
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(out)?)?, expected);
    assert_eq!(db.favorite_tag("huya", "00_7")?.as_deref(), Some("游戏"));
    assert!(db.favorite_tag("douyu", "007")?.is_none());
    let plan = db.preview_list(FLUTTER_FOLLOWS.as_bytes(), List::Favorites)?;
    assert_eq!((plan.added, plan.conflicts, plan.skipped), (0, 0, 2));
    let legacy = br#"[{"siteId":"huya","roomId":"00_7","userName":"updated","face":""}]"#;
    let plan = db.preview_data(legacy, false)?;
    db.apply_exchange(plan, true)?;
    let result = serde_json::from_slice::<Value>(&db.export_data(false)?)?;
    assert_eq!(result[0]["tag"], "游戏");
    assert_eq!(result[0]["addTime"], expected[0]["addTime"]);
    db.undo_exchange()?;
    assert_eq!(
        serde_json::from_slice::<Value>(&db.export_data(false)?)?,
        expected
    );
    Ok(())
}

#[test]
fn flutter_follow_tag_combined_overlay_and_undo_survive_restart() -> Result<()> {
    let (dir, mut db, _) = sample("[]");
    let a = room("huya", "a", "旧关注");
    let b = room("douyu", "007", "旧昵称");
    db.set_favorite(&a, true)?;
    db.set_favorite(&b, true)?;
    let old = br#"[{"id":"old","tag":"old","userId":["huya_a","douyu_007"]}]"#;
    let plan = db.preview_tags(old)?;
    db.apply_sync(plan, false)?;
    let old_data = db.export_data(false)?;
    let old_tags = db.export_tags()?;
    let plan =
        db.preview_favorites_with_tags(FLUTTER_FOLLOWS.as_bytes(), FLUTTER_TAGS.as_bytes())?;
    // 一个本地关注和一个旧分组会消失。
    assert_eq!(plan.overlay_removals(), Some(2));
    assert_eq!(plan.tag_count(), Some(2));
    db.apply_sync(plan, true)?;
    assert_eq!(
        serde_json::from_slice::<Value>(&db.export_data(false)?)?,
        serde_json::from_str::<Value>(FLUTTER_FOLLOWS)?
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&db.export_tags()?)?,
        serde_json::from_str::<Value>(FLUTTER_TAGS)?
    );
    assert_eq!(
        db.favorite_tags()?,
        vec![
            ("游戏".into(), vec!["huya_00_7".into()]),
            ("空分组".into(), vec![])
        ]
    );
    drop(db);
    let mut db = Store::open(dir.path().join("client.db"))?;
    db.undo_exchange()?;
    assert_eq!(db.export_data(false)?, old_data);
    assert_eq!(db.export_tags()?, old_tags);
    assert_eq!(db.favorites(0, 10)?, [b, a]);
    Ok(())
}

#[test]
fn tags_received_before_follows_keep_pending_members_and_empty_tags() -> Result<()> {
    let (_dir, mut db, _) = sample("[]");
    let plan = db.preview_tags(FLUTTER_TAGS.as_bytes())?;
    assert_eq!(
        (plan.added, plan.tag_count(), plan.overlay_removals()),
        (2, Some(2), Some(0))
    );
    assert_eq!(db.export_for_preview(&plan)?.0, b"[]");
    db.apply_sync(plan, false)?;
    let pending = db.export_tags()?;
    let plan = db.preview_data(br#"[{"siteId":"huya","roomId":"00_7"}]"#, false)?;
    db.apply_sync(plan, false)?;
    assert_eq!(db.favorite_tag("huya", "00_7")?.as_deref(), Some("游戏"));
    assert_eq!(db.export_tags()?, pending);
    let plan = db.preview_tags(br#"[{"id":"group-3","tag":"others","userId":["huya_00_7"]}]"#)?;
    assert_eq!(plan.overlay_removals(), Some(2));
    db.apply_sync(plan, true)?;
    assert_eq!(db.favorite_tag("huya", "00_7")?.as_deref(), Some("others"));
    db.undo_exchange()?;
    assert_eq!(db.export_tags()?, pending);
    db.set_favorite(&room("huya", "00_7", ""), false)?;
    assert!(db.favorite_tags()?.iter().all(|(_, ids)| ids.is_empty()));
    Ok(())
}

#[test]
fn add_only_keeps_existing_unassigned_favorites_and_imports_empty_tag_ids() -> Result<()> {
    let (_dir, mut db, _) = sample("[]");
    let local = room("huya", "00_7", "保留本地");
    db.set_favorite(&local, true)?;
    let plan =
        db.preview_favorites_with_tags(FLUTTER_FOLLOWS.as_bytes(), FLUTTER_TAGS.as_bytes())?;
    assert_eq!(db.apply_exchange(plan, false)?, 3);
    assert_eq!(db.favorite_tag("huya", "00_7")?, None);
    assert_eq!(db.favorites(0, 10)?[1], local);
    let tags = serde_json::from_slice::<Value>(&db.export_tags()?)?;
    assert_eq!(tags[0]["id"], "group-1");
    assert_eq!(tags[1]["id"], "group-2");
    assert_eq!(tags[0]["userId"], json!([]));
    assert_eq!(tags[1]["userId"], json!([]));
    db.undo_exchange()?;
    assert_eq!(db.favorites(0, 10)?, vec![local]);
    assert_eq!(db.export_tags()?, b"[]");
    Ok(())
}

#[test]
fn combined_import_is_atomic_on_member_write_failure() -> Result<()> {
    let (_dir, mut db, _) = sample("[]");
    let old_tags = br#"[{"id":"g","tag":"old","userId":[]}]"#;
    let initial = db.preview_tags(old_tags)?;
    db.apply_sync(initial, true)?;
    let before = db.export_tags()?;
    db.db.execute_batch(
        "CREATE TRIGGER fail_tag BEFORE INSERT ON favorite_tags
        WHEN new.id='group-2' BEGIN SELECT RAISE(ABORT,'fixture'); END;",
    )?;
    let plan =
        db.preview_favorites_with_tags(FLUTTER_FOLLOWS.as_bytes(), FLUTTER_TAGS.as_bytes())?;
    assert!(db.apply_sync(plan, true).is_err());
    assert_eq!(db.export_tags()?, before);
    assert_eq!(db.export_data(false)?, b"[]");
    assert_eq!(db.undo_exchange()?, 1);
    assert_eq!(db.export_tags()?, b"[]");
    Ok(())
}

#[test]
fn overlay_undo_never_reverts_recreated_rows_or_reuses_occupied_sequence() -> Result<()> {
    let (_dir, mut db, _) = sample("[]");
    let plan =
        db.preview_favorites_with_tags(FLUTTER_FOLLOWS.as_bytes(), FLUTTER_TAGS.as_bytes())?;
    db.apply_sync(plan, true)?;
    let current = room("huya", "00_7", "再次关注");
    let keep = db.export_data(false)?;
    let rows = serde_json::from_slice::<Value>(&keep)?;
    let keep = json!([rows[1]]);
    let plan = db.preview_data(&serde_json::to_vec(&keep)?, false)?;
    db.apply_sync(plan, true)?;
    db.set_favorite(&current, true)?;
    db.undo_exchange()?;
    assert_eq!(db.favorites(0, 10)?[0], current);
    assert_eq!(db.favorite_tag("huya", "00_7")?, None);
    let plan = db.preview_data(&serde_json::to_vec(&keep)?, false)?;
    db.apply_sync(plan, true)?;
    db.set_favorite(&room("bilibili", "123", "新关注"), true)?;
    db.undo_exchange()?;
    assert_eq!(db.favorites(0, 10)?.len(), 3);
    assert!(db.is_favorite("huya", "00_7")?);
    Ok(())
}

#[test]
fn flutter_history_merge_compares_instants_and_overlay_restores_removed_rows() -> Result<()> {
    let (_dir, mut db, _) = sample(HISTORY);
    let mut rows: Value = serde_json::from_str(HISTORY)?;
    rows[0]["updateTime"] = json!("2026-12-17T13:14:15.123457+08:00");
    let plan = db.preview_data(&serde_json::to_vec(&rows)?, true)?;
    db.apply_sync(plan, false)?;
    let original = db.export_data(true)?;
    rows[0]["updateTime"] = json!("2026-12-17T05:14:15.123456Z");
    let incoming = serde_json::to_vec(&json!([rows[0]]))?;
    let plan = db.preview_data(&incoming, true)?;
    assert_eq!(db.apply_sync(plan, false)?, 0);
    assert_eq!(db.export_data(true)?, original);
    let plan = db.preview_data(&incoming, true)?;
    assert_eq!(plan.overlay_removals(), Some(1));
    assert_eq!(db.apply_sync(plan, true)?, 2);
    assert_eq!(db.export_data(true)?, incoming);
    assert_eq!(db.undo_exchange()?, 2);
    assert_eq!(db.export_data(true)?, original);
    rows[0]["updateTime"] = json!("2026-12-17 05:14:15.123458Z");
    let plan = db.preview_data(&serde_json::to_vec(&json!([rows[0]]))?, true)?;
    assert_eq!(db.apply_sync(plan, false)?, 1);
    assert_eq!(
        db.history_entries(0, 10)?[0].watched_at,
        "2026-12-17 05:14:15.123458Z"
    );
    Ok(())
}

#[test]
fn duplicate_naive_flutter_history_prefers_newest_microsecond() -> Result<()> {
    let (_dir, mut db, _) = sample("[]");
    let data = br#"[
        {"siteId":"huya","roomId":"42","updateTime":"2026-12-19 00:00:00.123456"},
        {"siteId":"huya","roomId":"42","updateTime":"2026-12-19 00:00:00.123457"}
    ]"#;
    let plan = db.preview_data(data, true)?;
    assert_eq!(plan.overlay_removals(), None);
    db.apply_sync(plan, false)?;
    assert_eq!(
        db.history_entries(0, 10)?[0].watched_at,
        "2026-12-19 00:00:00.123457"
    );
    Ok(())
}

#[test]
fn malformed_and_stale_previews_never_clear_local_groups_or_lists() -> Result<()> {
    let (_dir, mut db, _) = sample("[]");
    let initial =
        db.preview_favorites_with_tags(FLUTTER_FOLLOWS.as_bytes(), FLUTTER_TAGS.as_bytes())?;
    db.apply_sync(initial, true)?;
    let before = (db.export_data(false)?, db.export_tags()?);
    for broken in [
        json!([]),
        json!([{"siteId":"huya","roomId":"a","tag":3}]),
        json!([{"siteId":"huya","roomId":"42","addTime":"bad"}]),
        json!([{"siteId":"huya","roomId":"a","tag":""},{"siteId":"huya","roomId":"b"}]),
    ] {
        let plan = db.preview_data(&serde_json::to_vec(&broken)?, false)?;
        assert_eq!(plan.overlay_removals(), None);
        assert!(db.apply_sync(plan, true).is_err());
    }
    let bad = br#"[{"id":"g","tag":"t","userId":["invalid"]}]"#;
    assert!(
        db.preview_favorites_with_tags(FAVORITES.as_bytes(), bad)
            .is_err()
    );
    let empty = db.preview_tags(b"[]")?;
    assert!(db.apply_sync(empty, true).is_err());
    let stale = db.preview_tags(FLUTTER_TAGS.as_bytes())?;
    db.set_setting("theme", "a")?;
    assert!(db.apply_sync(stale, true).is_err());
    assert_eq!((db.export_data(false)?, db.export_tags()?), before);
    db.undo_exchange()?;
    assert_eq!(db.export_tags()?, b"[]");
    assert_eq!(db.export_data(false)?, b"[]");
    Ok(())
}

#[test]
fn legacy_v1_migration_preserves_values_and_existing_undo() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("client.db");
    let old = Connection::open(&file)?;
    old.execute_batch(include_str!("../schema.sql"))?;
    old.execute_batch(
        "INSERT INTO favorites VALUES (1,'huya','7','Title','New','A','C');
         CREATE TABLE exchange_undo (
            history INTEGER NOT NULL, site TEXT NOT NULL, room_id TEXT NOT NULL,
            added INTEGER NOT NULL, anchor TEXT, avatar TEXT, watched_at TEXT, imported_by INTEGER,
            PRIMARY KEY(history,site,room_id)
         ) STRICT, WITHOUT ROWID;
         INSERT INTO exchange_undo VALUES(0,'huya','7',0,'Old','B',NULL,NULL);
         CREATE TRIGGER exchange_favorites_UPDATE AFTER UPDATE ON favorites
         BEGIN DELETE FROM exchange_undo WHERE history=0 AND site=old.site AND room_id=old.room_id; END;"
    )?;
    drop(old);
    let mut db = Store::open(&file)?;
    let now = serde_json::from_slice::<Value>(&db.export_data(false)?)?[0]["addTime"].clone();
    assert!(valid_time(now.as_str().unwrap()));
    assert_eq!(db.undo_exchange()?, 1);
    drop(db);
    let db = Store::open(file)?;
    let migrated = serde_json::from_slice::<Value>(&db.export_data(false)?)?;
    assert_eq!(migrated[0]["addTime"], now);
    assert_eq!(migrated[0]["tag"], "全部");
    assert_eq!(migrated[0]["userName"], "Old");
    assert_eq!(migrated[0]["face"], "B");
    Ok(())
}
