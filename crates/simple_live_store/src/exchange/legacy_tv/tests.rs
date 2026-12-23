use super::*;
use crate::Room;
use tempfile::tempdir;

const TS: f64 = 1_738_555_506_789.0;

fn frame(key: &str, value: &[u8]) -> Vec<u8> {
    let mut bytes = ((10 + key.len() + value.len()) as u32)
        .to_le_bytes()
        .to_vec();
    bytes.extend([1, key.len().try_into().unwrap()]);
    bytes.extend_from_slice(key.as_bytes());
    bytes.extend_from_slice(value);
    bytes.extend(crc32fast::hash(&bytes).to_le_bytes());
    bytes
}

fn string(text: &str) -> Vec<u8> {
    let mut bytes = vec![4];
    bytes.extend((text.len() as u32).to_le_bytes());
    bytes.extend_from_slice(text.as_bytes());
    bytes
}

fn word(value: &str) -> Vec<u8> {
    frame(value, &string(value))
}

fn value(key: &str, kind: u8, ms: f64) -> Vec<u8> {
    let (site, id) = key.split_once('_').unwrap();
    let mut record = vec![kind, 6];
    for (n, text) in [key, id, site, "合成🌅", "https://example.test/img?test=1#x"]
        .iter()
        .enumerate()
    {
        record.push(n as u8);
        record.extend(string(text));
    }
    record.extend([5, 18]);
    record.extend(ms.to_le_bytes());
    record.push(1);
    record
}

fn room(key: &str, kind: u8, ms: f64) -> Vec<u8> {
    frame(key, &value(key, kind, ms))
}

fn write_all(dir: &Path) -> Result<()> {
    fs::write(
        dir.join(hive::FOLLOW),
        [
            room("huya_1", 33, TS),
            room("huya_1", 33, TS + 1.0),
            room("douyu_3", 33, TS),
            frame("douyu_3", &[]),
        ]
        .concat(),
    )?;
    fs::write(dir.join(hive::HISTORY), room("douyin_2", 34, TS))?;
    fs::write(
        dir.join(hive::SHIELD),
        [
            word("已删"),
            frame("已删", &[]),
            word("🍀"),
            word("词条"),
            word("/正则/"),
        ]
        .concat(),
    )?;
    Ok(())
}

#[test]
fn replay_is_read_only_and_duplicate_merge_keeps_combined_undo_after_reopen() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let db_path = root.join("client.db");
    let mut db = Store::open(&db_path)?;
    assert!(db.preview_legacy_tv(root)?.is_none());
    assert!(db.preview_legacy_tv(&root.join("absent"))?.is_none());
    fs::create_dir(root.join("tvsettings.hive"))?;
    fs::write(root.join(hive::FOLLOW), [])?;
    let empty = db.preview_legacy_tv(root)?.unwrap();
    assert_eq!(empty.counts(), LegacyTvCounts::default());
    write_all(root)?;
    assert!(db.merge_legacy_tv(empty).is_err());
    let p = db.preview_legacy_tv(root)?.unwrap();
    let source = p.files;
    assert_eq!(
        p.counts(),
        LegacyTvCounts {
            favorites: 1,
            history: 1,
            keywords: 2,
            unsupported: 1,
            ..Default::default()
        }
    );
    assert!(db.favorites(0, 10)?.is_empty() && db.history(0, 10)?.is_empty());
    assert_eq!(db.merge_legacy_tv(p)?, 4);
    let rows = db.favorites(0, 10)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (&*rows[0].anchor, &*rows[0].avatar),
        ("合成🌅", "https://example.test/img")
    );
    let t = db.history_entries(0, 10)?;
    assert_eq!(
        DateTime::parse_from_rfc3339(&t[0].watched_at)?.timestamp_millis(),
        TS as i64
    );
    let favorites: Value = serde_json::from_slice(&db.export_data(false)?)?;
    assert_eq!(
        DateTime::parse_from_rfc3339(favorites[0]["addTime"].as_str().unwrap())?.timestamp_millis(),
        TS as i64 + 1
    );
    assert_eq!(keywords::local(&db.db)?, ["词条", "🍀"]);
    let repeated = db.preview_legacy_tv(root)?.unwrap();
    assert_eq!(
        repeated.counts(),
        LegacyTvCounts {
            skipped: 4,
            unsupported: 1,
            ..Default::default()
        }
    );
    assert_eq!(db.merge_legacy_tv(repeated)?, 0);
    drop(db);
    let mut db = Store::open(&db_path)?;
    assert_eq!(db.undo_exchange()?, 4);
    assert_eq!(db.undo_exchange()?, 0);
    assert!(db.history(0, 10)?.is_empty() && db.favorites(0, 10)?.is_empty());
    assert!(keywords::local(&db.db)?.is_empty());
    assert_eq!(hive::scan(root, |_, _| Ok(()))?, source);
    Ok(())
}

#[test]
fn conflicts_preserve_local_fields_and_only_advance_explicitly_older_history() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let mut db = Store::open(root.join("client.db"))?;
    let favorite = Room {
        site: "huya".into(),
        id: "1".into(),
        anchor: "本地".into(),
        ..Default::default()
    };
    db.set_favorite(&favorite, true)?;
    let old = json!([
        {"siteId":"douyin","roomId":"2","userName":"本地历史","updateTime":"2025-01-01T12:01:02+08:00"},
        {"siteId":"douyin","roomId":"3","updateTime":"2025-03-01T12:01:02Z"},
        {"siteId":"douyin","roomId":"4","updateTime":"2025-01-01 12:01:02"}
    ]);
    let p = db.preview_data(&serde_json::to_vec(&old)?, true)?;
    db.apply_exchange(p, false)?;
    db.set_setting(PREFERENCES, r#"{"volume":37,"keywords":["🍀"]}"#)?;
    let before = db.export_data(true)?;
    write_all(root)?;
    fs::write(
        root.join(hive::HISTORY),
        [
            room("douyin_2", 34, TS),
            room("douyin_3", 34, TS),
            room("douyin_4", 34, TS),
            room("old_1", 34, TS),
        ]
        .concat(),
    )?;
    let p = db.preview_legacy_tv(root)?.unwrap();
    assert_eq!(
        p.counts(),
        LegacyTvCounts {
            updated_history: 1,
            keywords: 1,
            skipped: 3,
            conflicts: 4,
            unsupported: 3,
            ..Default::default()
        }
    );
    assert_eq!(db.merge_legacy_tv(p)?, 2);
    assert_eq!(db.favorites(0, 10)?, [favorite]);
    let records = db.history_entries(0, 10)?;
    assert_eq!(records[1].room.anchor, "本地历史");
    assert_eq!(
        DateTime::parse_from_rfc3339(&records[1].watched_at)?.timestamp_millis(),
        TS as i64
    );
    assert_eq!(db.undo_exchange()?, 2);
    assert_eq!(db.export_data(true)?, before);
    assert_eq!(keywords::local(&db.db)?, ["🍀"]);
    assert_eq!(
        db.db.query_row(
            "SELECT json_extract(value,'$.volume') FROM settings WHERE key=?",
            [PREFERENCES],
            |r| r.get::<_, i64>(0)
        )?,
        37
    );
    Ok(())
}

#[test]
fn stale_previews_and_last_table_failure_do_not_change_any_list_or_previous_undo() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let path = root.join("client.db");
    let mut db = Store::open(&path)?;
    let mut other = Store::open(&path)?;
    write_all(root)?;
    let preview = |db: &Store| db.preview_legacy_tv(root).unwrap().unwrap();
    assert!(other.merge_legacy_tv(preview(&db)).is_err());
    let old = preview(&db);
    other.set_setting("test", "1")?;
    assert!(db.merge_legacy_tv(old).is_err());
    let old = preview(&db);
    fs::write(root.join(hive::HISTORY), room("douyin_2", 34, TS + 1.0))?;
    assert!(db.merge_legacy_tv(old).is_err());
    let old = preview(&db);
    fs::remove_file(root.join(hive::SHIELD))?;
    assert!(db.merge_legacy_tv(old).is_err());
    write_all(root)?;
    let p = db.preview_list(br#"["original"]"#, List::Keywords)?;
    db.apply_exchange(p, false)?;
    db.db.execute_batch(
        "CREATE TEMP TRIGGER fail_words BEFORE UPDATE ON settings
        BEGIN SELECT RAISE(ABORT,'fixture'); END;",
    )?;
    assert!(db.merge_legacy_tv(preview(&db)).is_err());
    assert!(db.history(0, 10)?.is_empty() && db.favorites(0, 10)?.is_empty());
    assert_eq!(keywords::local(&db.db)?, ["original"]);
    db.db.execute_batch("DROP TRIGGER fail_words;")?;
    assert_eq!(db.undo_exchange()?, 1);
    assert!(keywords::local(&db.db)?.is_empty());
    Ok(())
}

#[test]
fn sqlite_full_rolls_back_all_lists_and_preserves_the_previous_undo_on_disk() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let path = root.join("client.db");
    let mut db = Store::open(&path)?;
    let old = db.preview_list(br#"["original"]"#, List::Keywords)?;
    db.apply_exchange(old, false)?;
    write_all(root)?;
    fs::write(
        root.join(hive::HISTORY),
        (0..2048)
            .flat_map(|i| room(&format!("douyin_{i}"), 34, TS))
            .collect::<Vec<_>>(),
    )?;
    let source = hive::scan(root, |_, _| Ok(()))?;
    let pages: usize = db.db.query_row("PRAGMA page_count", [], |r| r.get(0))?;
    // 只限制此次临时连接可增长的页数。让已写入关注后继续插入历史时触发 SQLite FULL。
    let limit: usize =
        db.db
            .query_row(&format!("PRAGMA max_page_count={}", pages + 2), [], |r| {
                r.get(0)
            })?;
    assert_eq!(limit, pages + 2);
    let before = db.db.total_changes();
    let p = db.preview_legacy_tv(root)?.unwrap();
    assert_eq!(p.counts().history, 2048);
    let err = db.merge_legacy_tv(p).unwrap_err();
    let cause = err.downcast_ref::<rusqlite::Error>().unwrap();
    assert_eq!(
        cause.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DiskFull)
    );
    assert!(db.db.total_changes() > before + 2);
    drop(db);
    let mut db = Store::open(&path)?;
    assert!(db.favorites(0, 10)?.is_empty() && db.history(0, 10)?.is_empty());
    assert_eq!(keywords::local(&db.db)?, ["original"]);
    assert_eq!(db.undo_exchange()?, 1);
    assert!(keywords::local(&db.db)?.is_empty());
    assert_eq!(hive::scan(root, |_, _| Ok(()))?, source);
    Ok(())
}

#[test]
fn later_edits_invalidate_only_their_own_undo_rows() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let mut db = Store::open(root.join("client.db"))?;
    write_all(root)?;
    let p = db.preview_legacy_tv(root)?.unwrap();
    db.merge_legacy_tv(p)?;
    db.record_watch(&Room {
        site: "douyin".into(),
        id: "2".into(),
        anchor: "回看".into(),
        ..Default::default()
    })?;
    db.set_setting(PREFERENCES, r#"{"keywords":["手动"]}"#)?;
    assert_eq!(db.undo_exchange()?, 1);
    assert!(db.favorites(0, 10)?.is_empty());
    assert_eq!(db.history(0, 10)?[0].anchor, "回看");
    assert_eq!(keywords::local(&db.db)?, ["手动"]);
    Ok(())
}

#[test]
fn invalid_frames_are_rejected_even_if_superseded_or_deleted() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let db = Store::open(root.join("client.db"))?;
    write_all(root)?;
    let good = room("huya_1", 33, TS);
    for end in 1..good.len() {
        assert!(hive::rooms(&good[..end], false).is_err());
    }
    for i in 0..good.len() {
        let mut bad = good.clone();
        bad[i] ^= 1;
        assert!(hive::rooms(&bad, false).is_err());
    }
    let mut invalid = vec![
        vec![255; 4],
        frame("huya_1", &[33, 0]),
        room("huya_1", 34, TS),
        room("huya_1", 35, TS),
        room("huya_1", 33, f64::NAN),
        room("huya_1", 33, 0.25),
        room("huya_1", 33, f64::MAX),
        frame("huya_2", &value("huya_1", 33, TS)),
        frame("huya_1", &vec![0; MAX_ROW_BYTES]),
    ];
    let mut raw = value("huya_1", 33, TS);
    for (pos, byte) in [
        (2, 5),
        (3, 8),
        (4, 255),
        (8, 255),
        (raw.len() - 1, 2),
        (raw.len() - 10, 20),
    ] {
        let mut bad = raw.clone();
        bad[pos] = byte;
        invalid.push(frame("huya_1", &bad));
    }
    raw.push(0);
    invalid.push(frame("huya_1", &raw));
    for input in invalid {
        fs::write(
            root.join(hive::FOLLOW),
            [input, frame("huya_1", &[]), good.clone()].concat(),
        )?;
        assert!(db.preview_legacy_tv(root).is_err());
    }
    assert!(hive::words(&frame("a", &string("b"))).is_err());
    assert!(hive::words(&frame("a", &[4, 255, 255, 255, 255])).is_err());
    assert!(hive::words(&frame("a", &[4, 1, 0, 0, 0, 255])).is_err());
    assert!(hive::words(&frame("a", &[2, 0])).is_err());
    fs::write(root.join(hive::FOLLOW), &good)?;
    fs::write(root.join(hive::SHIELD), [word("词"), vec![0]].concat())?;
    assert!(db.preview_legacy_tv(root).is_err());
    assert!(db.favorites(0, 10)?.is_empty() && db.history(0, 10)?.is_empty());
    Ok(())
}

#[test]
fn old_datetime_adapter_and_utc_flag_represent_the_same_epoch() -> Result<()> {
    let key = "huya_1";
    let mut raw = value(key, 33, TS);
    for flag in [0, 1] {
        *raw.last_mut().unwrap() = flag;
        let encoded = frame(key, &raw);
        assert_eq!(
            hive::rooms(&encoded, false)?[0].stamp.timestamp_millis(),
            TS as i64
        );
    }
    raw.pop();
    let index = raw.len() - 9;
    raw[index] = 16;
    let encoded = frame(key, &raw);
    assert_eq!(
        hive::rooms(&encoded, false)?[0].stamp.timestamp_millis(),
        TS as i64
    );
    Ok(())
}

#[test]
fn replay_caps_both_live_keys_and_deleted_frames() -> Result<()> {
    let mut deletes = frame("a", &[]).repeat(hive::MAX_FRAMES);
    assert!(hive::words(&deletes)?.is_empty());
    deletes.extend(frame("a", &[]));
    assert!(hive::words(&deletes).is_err());
    let mut keys: Vec<_> = (0..MAX_ROWS).flat_map(|i| word(&i.to_string())).collect();
    assert_eq!(hive::words(&keys)?.len(), MAX_ROWS);
    keys.extend(word("extra"));
    assert!(hive::words(&keys).is_err());
    Ok(())
}

#[test]
fn rejects_non_files_compaction_and_oversize_and_reports_unsupported_words() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let db = Store::open(root.join("client.db"))?;
    let path = root.join(hive::SHIELD);
    fs::create_dir(&path)?;
    assert!(db.preview_legacy_tv(root).is_err());
    fs::remove_dir(&path)?;
    File::create(&path)?.set_len(LIMIT + 1)?;
    assert!(db.preview_legacy_tv(root).is_err());
    fs::write(
        &path,
        [
            word(" /a/ "),
            word("/./"),
            word("//"),
            word(&"a".repeat(65)),
        ]
        .concat(),
    )?;
    let counts = db.preview_legacy_tv(root)?.unwrap().counts();
    assert_eq!((counts.keywords, counts.unsupported), (1, 3));
    fs::write(
        &path,
        (0..=MAX_KEYWORDS)
            .flat_map(|i| word(&format!("k{i}")))
            .collect::<Vec<_>>(),
    )?;
    let counts = db.preview_legacy_tv(root)?.unwrap().counts();
    assert_eq!((counts.keywords, counts.unsupported), (0, MAX_KEYWORDS + 1));
    fs::write(path.with_extension("hivec"), [])?;
    assert!(db.preview_legacy_tv(root).is_err());
    Ok(())
}
