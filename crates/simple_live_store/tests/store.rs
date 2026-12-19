//! 每个测试独立生成客户端库与合成 UWP 快照，不读取用户目录或已有数据库。
use anyhow::Result;
use rusqlite::Connection;
use simple_live_store::{Room, Store};
use std::{fs, path::Path};

fn room(site: &str, id: &str) -> Room {
    Room {
        site: site.into(),
        id: id.into(),
        title: "直播标题".into(),
        anchor: "主播".into(),
        avatar: "头像".into(),
        cover: "封面".into(),
    }
}

fn snapshot(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.execute_batch(
        "CREATE TABLE Favorite (
          id INTEGER PRIMARY KEY AUTOINCREMENT, user_name TEXT, site_name TEXT, photo TEXT, room_id TEXT);
         CREATE TABLE History (
          id INTEGER PRIMARY KEY AUTOINCREMENT, user_name TEXT, site_name TEXT, photo TEXT, room_id TEXT, watch_time DATETIME);",
    )?;
    Ok(db)
}

#[test]
fn favorite_version_catches_equal_count_swaps_without_invalidating_on_history() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("test.db");
    // 原 v1 数据库尚无版本计数器。模拟升级时已存在关注，确保原有顺序保留。
    let old = Connection::open(&file)?;
    old.execute_batch(include_str!("../src/schema.sql"))?;
    old.execute_batch("INSERT INTO favorites VALUES (1, 'huya', '1', '', '', '', '')")?;
    drop(old);

    let db = Store::open(&file)?;
    let other = Store::open(&file)?;
    db.set_favorite(&room("huya", "2"), true)?;
    let first = db.library_page(false, 1, 1)?;
    let version = first.favorite_version.unwrap();
    assert_eq!(first.rows[0].0.id, "2");
    other.record_watch(&room("huya", "2"))?;
    other.set_setting("theme", "dark")?;
    other.set_favorite(&room("huya", "2"), true)?;
    assert_eq!(db.favorite_version()?, version);
    assert!(db.library_page(true, 1, 1)?.favorite_version.is_none());

    let writer = Connection::open(&file)?;
    writer.execute_batch("BEGIN; DELETE FROM favorites; ROLLBACK;")?;
    assert_eq!(db.favorite_version()?, version);
    other.set_favorite(&room("huya", "1"), false)?;
    other.set_favorite(&room("huya", "3"), true)?;
    let second = db.library_page(false, 2, 1)?;
    assert_eq!((second.total, second.rows), (first.total, first.rows));
    assert_ne!(second.favorite_version, Some(version));
    let version = db.favorite_version()?;
    writer.execute_batch("UPDATE favorites SET room_id = '4' WHERE room_id = '2'")?;
    assert_ne!(db.favorite_version()?, version);
    Ok(())
}

#[test]
fn scrolling_windows_remain_contiguous_and_clamp_as_the_tail_shrinks() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path().join("test.db"))?;
    for n in 1..=10 {
        let r = room("huya", &n.to_string());
        db.set_favorite(&r, true)?;
        db.record_watch(&r)?;
    }
    for history in [false, true] {
        let initial = db.library_window(history, 1, 2, 3)?;
        let later = db.library_window(history, 2, 2, 3)?;
        assert_eq!(&initial.rows[3..], &later.rows[..3]);
        let tail = db.library_window(history, u32::MAX, 2, 3)?;
        assert_eq!((tail.number, tail.total, tail.rows.len()), (3, 10, 4));
        assert_eq!(tail.rows.last().unwrap().0.id, "1");
        assert!(db.library_window(history, 1, 0, 60).is_err());
        assert!(db.library_window(history, 1, 2, 0).is_err());
        assert!(db.library_window(history, 1, 9, 60).is_err());
        assert!(db.library_window(history, 1, usize::MAX, 2).is_err());
    }
    db.set_favorite(&room("huya", "1"), false)?;
    let clamped = db.library_window(false, 3, 2, 3)?;
    assert_eq!((clamped.number, clamped.rows.len()), (2, 6));
    assert_eq!(clamped.rows.last().unwrap().0.id, "2");
    Ok(())
}

#[test]
fn display_window_converts_only_zoned_times_without_resorting_or_changing_export() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("history.db");
    let db = Store::open(&file)?;
    let sql = Connection::open(&file)?;
    db.record_watch(&room("huya", "1"))?;
    let now = db.history_entries(0, 1)?.remove(0).watched_at;
    assert!(now.ends_with('Z'));
    let local = |stamp: &str| {
        sql.query_row("SELECT datetime(?, 'localtime')", [stamp], |r| {
            r.get::<_, String>(0)
        })
    };
    let shown = db.library_display_window(true, 1, 1, 3)?;
    assert_eq!(shown.rows[0].1.as_deref(), Some(local(&now)?.as_str()));
    for (id, stamp) in [
        ("2", "2024-01-01T00:30:18.998+08:00"),
        ("3", "2023-12-31T16:30:18.998Z"),
        ("4", "2024-01-01 02:30:18.12"),
        ("5", "2024-01-01T02:30:18"),
    ] {
        sql.execute(
            "INSERT INTO history(site,room_id,title,anchor,avatar,cover,watched_at)
             VALUES ('huya',?,'','主播','','',?)",
            [id, stamp],
        )?;
    }
    let original = db.library_window(true, 1, 1, 5)?.rows;
    let exported = db.export_data(true)?;
    let shown = db.library_display_window(true, 1, 2, 3)?.rows;
    let ids = |rows: &[(Room, Option<String>)]| {
        rows.iter().map(|(r, _)| r.id.clone()).collect::<Vec<_>>()
    };
    assert_eq!(ids(&original), ids(&shown));
    let label = |id: &str| {
        shown
            .iter()
            .find(|(r, _)| r.id == id)
            .unwrap()
            .1
            .as_deref()
            .unwrap()
    };
    assert_eq!(label("2"), local("2023-12-31T16:30:18Z")?);
    assert_eq!(label("3"), label("2"));
    assert_eq!(label("4"), "2024-01-01 02:30:18.12");
    assert_eq!(label("5"), "2024-01-01T02:30:18");
    assert_eq!(db.library_display_window(true, 2, 1, 3)?.rows, shown[3..]);
    assert_eq!(db.library_window(true, 1, 1, 5)?.rows, original);
    assert_eq!(db.export_data(true)?, exported);
    Ok(())
}

#[test]
fn library_pages_follow_removal_clear_and_refresh_without_crossing_lists() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(dir.path().join("test.db"))?;
    for i in 1..=7 {
        let r = room("huya", &i.to_string());
        db.set_favorite(&r, true)?;
        db.record_watch(&r)?;
    }
    let first = db.library_page(false, 0, 3)?;
    assert_eq!((first.number, first.total, first.rows.len()), (1, 7, 3));
    assert_eq!(first.rows[0], (room("huya", "7"), None));
    let last = db.library_page(true, u32::MAX, 3)?;
    assert_eq!((last.number, last.total, last.rows.len()), (3, 7, 1));
    let (item, time) = &last.rows[0];
    assert_eq!(
        time.as_ref().unwrap(),
        &db.history_entries(6, 1)?[0].watched_at
    );
    db.remove_history(&item.site, &item.id)?;
    let page = db.library_page(true, last.number, 3)?;
    assert_eq!((page.number, page.total, page.rows.len()), (2, 6, 3));
    assert!(db.is_favorite(&item.site, &item.id)?);
    db.set_favorite(item, false)?;
    let page = db.library_page(false, 3, 3)?;
    assert_eq!((page.number, page.total, page.rows.len()), (2, 6, 3));

    db.clear_history()?;
    let empty = db.library_page(true, 3, 3)?;
    assert_eq!((empty.number, empty.total, empty.rows.len()), (1, 0, 0));
    assert_eq!(db.library_page(false, 2, 3)?.rows, page.rows);
    assert!(db.library_page(true, 1, 0).is_err());
    assert!(db.library_page(false, 1, 501).is_err());
    Ok(())
}

#[test]
fn favorites_history_settings_and_pages_survive_reopen() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("新 目录/desktop.db");
    let a = room("bilibili", "001");
    let b = room("huya", "001");
    let c = room("bilibili", "1");
    {
        let db = Store::open(&file)?;
        for r in [&a, &b, &c, &a] {
            db.set_favorite(r, true)?;
            db.record_watch(r)?;
        }
        assert!(db.is_favorite(&a.site, &a.id)?);
        assert_eq!(db.favorites(0, 2)?, [c.clone(), b.clone()]);
        assert_eq!(db.favorites(2, 2)?, std::slice::from_ref(&a));
        assert_eq!(db.history(0, 3)?, [a.clone(), c.clone(), b.clone()]);
        assert!(db.history(3, 2)?.is_empty());
        assert!(db.history(0, 501).is_err());
        assert!(db.favorites(0, 0).is_err());
        assert!(db.record_watch(&room("huya", "")).is_err());
        assert!(db.set_favorite(&room("other", "001"), true).is_err());
        assert!(db.setting("theme")?.is_none());
        db.set_setting("theme", "light")?;
        db.set_setting("theme", "dark")?;
        db.set_setting("LiveDanmuShieldWordString1", "词组'＆中文")?;
        assert!(db.set_setting("BiliCookie", "test").is_err());
        db.set_favorite(&a, false)?;
        db.remove_history(&b.site, &b.id)?;
    }
    let db = Store::open(file)?;
    assert!(!db.is_favorite(&a.site, &a.id)?);
    assert_eq!(db.favorites(0, 5)?, [c.clone(), b]);
    assert_eq!(db.history(0, 5)?, [a, c]);
    assert_eq!(db.setting("theme")?.as_deref(), Some("dark"));
    assert_eq!(
        db.setting("LiveDanmuShieldWordString1")?.as_deref(),
        Some("词组'＆中文")
    );
    db.clear_history()?;
    assert!(db.history(0, 5)?.is_empty());
    assert_eq!(db.favorites(0, 5)?.len(), 2);
    Ok(())
}

#[test]
fn import_reason_pages_are_batch_scoped_and_exclude_snapshot_values() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(dir.path().join("client.db"))?;
    assert!(store.imports(0, 1)?.is_empty());
    let old = dir.path().join("snapshot.db");
    snapshot(&old)?.execute_batch(
        "INSERT INTO Favorite VALUES
         (91,'昵称甲','不支持的站点','头像甲','房间甲'),
         (11,'昵称乙','斗鱼直播','头像乙',NULL),
         (12,'昵称丙','斗鱼直播',NULL,'示例'),
         (14,'昵称丁','斗鱼直播',NULL,'示例');
         INSERT INTO History VALUES
         (7,'昵称戊','另一站点','头像丙','', '日期无效');",
    )?;
    let first = store.import_uwp_snapshot(&old)?;
    fs::remove_file(&old)?;
    assert_eq!((first.skipped, first.issues), (1, 3));
    let id = first.batch_id;
    assert_eq!(
        store.import_issue_reasons(id, 0, 2)?,
        [
            ("Favorite".to_string(), 11, "invalid_room".to_string()),
            ("Favorite".to_string(), 91, "unknown_site".to_string()),
        ]
    );

    // 在两页之间导入另一批，旧窗口仍可按原批次读取固定的下一页。
    drop(snapshot(&old)?);
    let latest = store.import_uwp_snapshot(&old)?;
    assert_eq!(store.imports(0, 1)?, std::slice::from_ref(&latest));
    assert!(
        store
            .import_issue_reasons(latest.batch_id, 0, 2)?
            .is_empty()
    );
    assert_eq!(
        store.import_issue_reasons(id, 2, 2)?,
        [(
            "History".to_string(),
            7,
            "unknown_site,invalid_room,invalid_watch_time".to_string(),
        )]
    );
    assert!(store.import_issue_reasons(id, 3, 2)?.is_empty());
    assert!(store.import_issue_reasons(id, 0, 0).is_err());
    assert!(store.import_issue_reasons(id, 0, 501).is_err());
    assert_eq!(store.imports(0, 2)?, [latest, first]);
    Ok(())
}

#[test]
fn snapshot_preserves_ids_naive_time_and_failures_and_is_idempotent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let old = dir.path().join("用户 只读.db");
    snapshot(&old)?.execute_batch(
        "INSERT INTO Favorite VALUES
         (1,'甲','哔哩哔哩直播','头像','000123'),
         (2,'重复','哔哩哔哩直播',NULL,'000123'),
         (3,'乙','虎牙直播',NULL,'000123'),
         (4,'丙','未收录平台','头像丙','alpha'),
         (5,NULL,'斗鱼直播',NULL,NULL);
         INSERT INTO History VALUES
         (1,'旧','斗鱼直播','abc','001','2020-01-02 23:59:59'),
         (2,'新','斗鱼直播','def','001','2024-02-29 15:59:59.1234567'),
         (3,NULL,'抖音直播',NULL,'001','2024-02-29 15:59:59'),
         (4,'无效','虎牙直播',NULL,'t','2023-02-29 15:59:59'),
         (5,'异常','未知',NULL,'x',42),
         (6,NULL,'斗鱼直播',NULL,'t',NULL);
         CREATE TABLE settings(key TEXT,value TEXT);
         INSERT INTO settings VALUES('theme','old');",
    )?;
    let original = fs::read(&old)?;
    assert!(Store::open(&old).is_err());
    let file = dir.path().join("desktop.db");
    let mut store = Store::open(&file)?;
    store.set_setting("theme", "new")?;
    let preview = store.preview_uwp_snapshot(&old)?;
    assert!(!preview.already_imported);
    assert_eq!(
        (
            preview.favorites,
            preview.history,
            preview.issues,
            preview.skipped
        ),
        (2, 2, 5, 2)
    );
    assert!(store.imports(0, 10)?.is_empty());
    assert!(store.history(0, 10)?.is_empty());
    assert!(store.favorites(0, 10)?.is_empty());
    let report = store.apply_uwp_snapshot(preview)?;
    assert_eq!((report.source_favorites, report.source_history), (5, 6));
    assert_eq!(
        (
            report.favorites,
            report.history,
            report.issues,
            report.skipped
        ),
        (2, 2, 5, 2)
    );
    assert!(!report.already_imported);
    assert!(store.is_favorite("bilibili", "000123")?);
    assert!(store.is_favorite("huya", "000123")?);
    assert!(!store.is_favorite("huya", "123")?);
    assert_eq!(store.setting("theme")?.as_deref(), Some("new"));
    let watches = store.history_entries(0, 20)?;
    assert_eq!(watches.len(), 2);
    assert_eq!(watches[0].room.anchor, "新");
    assert_eq!(watches[0].room.avatar, "def");
    assert_eq!(watches[0].watched_at, "2024-02-29 15:59:59.1234567");
    assert!(watches[0].from_uwp);
    assert_eq!(watches[1].room.site, "douyin");
    assert_eq!(
        store.library_display_window(true, 1, 1, 20)?.rows,
        store.library_page(true, 1, 20)?.rows
    );
    let bad = store.import_issues(report.batch_id, 0, 20)?;
    assert_eq!(bad.len(), report.issues);
    assert_eq!(bad[0].site_name.as_deref(), Some("未收录平台"));
    assert_eq!(bad[0].room_id.as_deref(), Some("alpha"));
    assert_eq!(bad[0].photo.as_deref(), Some("头像丙"));
    assert_eq!(bad[1].reason, "invalid_room");
    assert_eq!(bad[2].reason, "invalid_watch_time");
    assert_eq!(bad[3].reason, "unknown_site,invalid_watch_time");
    assert_eq!(bad[3].watch_time.as_deref(), Some("42"));
    assert!(bad[4].watch_time.is_none());
    assert_eq!(store.import_issues(report.batch_id, 1, 2)?, bad[1..3]);
    store.clear_history()?;
    drop(store);
    let mut store = Store::open(file)?;
    let second = dir.path().join("same.db");
    fs::copy(&old, &second)?;
    assert!(store.preview_uwp_snapshot(&second)?.already_imported);
    let repeated = store.import_uwp_snapshot(second)?;
    assert!(repeated.already_imported);
    assert_eq!(repeated.batch_id, report.batch_id);
    assert_eq!(store.imports(0, 10)?, [report]);
    assert!(store.history(0, 10)?.is_empty());
    assert_eq!(fs::read(old)?, original);
    Ok(())
}

#[test]
fn cancelled_changed_and_foreign_previews_cannot_import() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let old = dir.path().join("old.db");
    let dest = dir.path().join("desktop.db");
    snapshot(&old)?.execute(
        "INSERT INTO Favorite VALUES (1,'甲','虎牙直播',NULL,'42')",
        [],
    )?;
    let mut store = Store::open(&dest)?;
    let mut other = Store::open(&dest)?;
    let before = fs::read(&old)?;
    drop(store.preview_uwp_snapshot(&old)?);
    assert_eq!(fs::read(&old)?, before);
    assert!(store.imports(0, 5)?.is_empty());
    assert!(
        other
            .apply_uwp_snapshot(store.preview_uwp_snapshot(&old)?)
            .is_err()
    );
    let preview = store.preview_uwp_snapshot(&old)?;
    Connection::open(&old)?.execute("UPDATE Favorite SET user_name='乙'", [])?;
    assert!(store.apply_uwp_snapshot(preview).is_err());
    let preview = store.preview_uwp_snapshot(&old)?;
    other.set_favorite(&room("douyu", "42"), true)?;
    assert!(store.apply_uwp_snapshot(preview).is_err());
    let preview = store.preview_uwp_snapshot(&old)?;
    store.record_watch(&room("huya", "42"))?;
    assert!(store.apply_uwp_snapshot(preview).is_err());
    assert!(!store.is_favorite("huya", "42")?);
    assert!(store.imports(0, 5)?.is_empty());
    Ok(())
}

#[test]
fn snapshot_compares_naive_times_by_value_and_preserves_unknown_times_as_issues() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let old = dir.path().join("old.db");
    snapshot(&old)?.execute_batch(
        "INSERT INTO History VALUES
        (1,'原名','斗鱼直播',NULL,'1','2024-03-01 10:00:00.1'),
        (2,'原名','斗鱼直播',NULL,'2','2024-03-01 10:00:00.1'),
        (3,'原名','斗鱼直播',NULL,'3','2024-03-01 10:00:00.1');",
    )?;
    let mut store = Store::open(dir.path().join("desktop.db"))?;
    store.import_uwp_snapshot(&old)?;
    Connection::open(&old)?.execute_batch(
        "UPDATE History SET user_name='同一时刻',watch_time='2024-03-01 10:00:00.1000000' WHERE id=1;
         UPDATE History SET user_name='更新',watch_time='2024-03-01 10:00:00.1000001' WHERE id=2;
         UPDATE History SET user_name='异常',watch_time='2024-03-01 10:00:00+08:00' WHERE id=3;"
    )?;
    let preview = store.preview_uwp_snapshot(&old)?;
    assert_eq!(
        (preview.history, preview.skipped, preview.issues),
        (1, 1, 1)
    );
    let report = store.apply_uwp_snapshot(preview)?;
    assert_eq!(
        store.import_issues(report.batch_id, 0, 1)?[0].reason,
        "invalid_watch_time"
    );
    let watches = store.history_entries(0, 10)?;
    assert_eq!(watches.len(), 3);
    assert_eq!(watches[0].room.anchor, "更新");
    assert!(
        watches[1..]
            .iter()
            .all(|w| w.room.anchor == "原名" && w.watched_at == "2024-03-01 10:00:00.1")
    );
    Ok(())
}

#[test]
fn new_snapshot_keeps_desktop_changes_and_updates_only_newer_legacy_history() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let old = dir.path().join("old.db");
    let mut store = Store::open(dir.path().join("desktop.db"))?;
    let local = room("huya", "abc");
    store.record_watch(&local)?;
    store.set_favorite(&local, true)?;
    snapshot(&old)?.execute_batch(
        "INSERT INTO Favorite VALUES(1,'旧名','虎牙直播',NULL,'abc');
         INSERT INTO History VALUES
         (1,'旧名','虎牙直播',NULL,'abc','2099-12-30 00:00:00'),
         (2,'旧名','抖音直播',NULL,'xyz','2024-05-02 12:00:00');",
    )?;
    let first = store.import_uwp_snapshot(&old)?;
    assert_eq!((first.favorites, first.history, first.skipped), (0, 1, 2));
    Connection::open(&old)?.execute(
        "UPDATE History SET user_name='更新',watch_time='2024-05-03 12:00:00' WHERE id=2",
        [],
    )?;
    let second = store.import_uwp_snapshot(&old)?;
    assert_ne!(first.batch_id, second.batch_id);
    assert_eq!((second.history, second.skipped), (1, 2));
    let watches = store.history_entries(0, 10)?;
    assert_eq!(watches[0].room, local);
    assert!(!watches[0].from_uwp);
    assert!(watches[0].watched_at.ends_with('Z'));
    assert_eq!(watches[1].room.anchor, "更新");
    assert_eq!(store.favorites(0, 10)?, [local]);
    assert_eq!(store.imports(0, 10)?, [second, first]);
    Ok(())
}

#[test]
fn malformed_history_rolls_back_already_processed_favorites_and_issues() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let old = dir.path().join("broken.db");
    snapshot(&old)?.execute_batch(
        "INSERT INTO Favorite VALUES (1,'甲','虎牙直播',NULL,'abc'),(2,'乙','未知',NULL,'def');
         ALTER TABLE History DROP COLUMN watch_time;",
    )?;
    let before = fs::read(&old)?;
    let mut store = Store::open(dir.path().join("desktop.db"))?;
    let local = room("douyin", "777");
    store.set_favorite(&local, true)?;
    assert!(store.import_uwp_snapshot(&old).is_err());
    assert!(store.imports(0, 10)?.is_empty());
    assert!(store.import_issues(1, 0, 10)?.is_empty());
    assert_eq!(store.favorites(0, 10)?, [local]);
    assert_eq!(fs::read(old)?, before);
    Ok(())
}

#[test]
fn active_wal_is_rejected_without_changes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let old = dir.path().join("active.db");
    let wal = dir.path().join("active.db-wal");
    let source = snapshot(&old)?;
    source.execute_batch(
        "PRAGMA journal_mode=WAL; INSERT INTO Favorite VALUES(1,'甲','斗鱼直播',NULL,'42');",
    )?;
    let before = (fs::read(&old)?, fs::read(&wal)?);
    let mut store = Store::open(dir.path().join("desktop.db"))?;
    assert!(store.import_uwp_snapshot(&old).is_err());
    assert!(store.imports(0, 10)?.is_empty());
    assert_eq!((fs::read(&old)?, fs::read(&wal)?), before);
    drop(source);
    assert_eq!(store.import_uwp_snapshot(&old)?.favorites, 1);
    Ok(())
}
