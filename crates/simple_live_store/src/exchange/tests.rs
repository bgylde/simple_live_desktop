use super::*;
use crate::Room;
use tempfile::{TempDir, tempdir};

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
            // 与 UWP 一样，关注的 addTime 由导出端按当前时间生成。
            for i in 0..2 {
                assert!(valid_time(actual[i]["addTime"].as_str().unwrap()));
                expected[i]["addTime"] = actual[i]["addTime"].clone();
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
    assert_eq!(rows[0].as_object().unwrap().len(), 6);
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
        "https://images.example/a.jpg@128w"
    );
    assert_eq!(photo("https://user@example.invalid/a.jpg"), "");
    assert_eq!(photo("//account@example.invalid/image"), "");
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
