//! 仅接受调用者明确选择的单文件一致性快照。原文件从不交给 SQLite。
use super::{
    Store,
    exchange::{Revision, revision},
    page, valid_id,
};
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, NaiveDateTime, Timelike};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Row, TransactionBehavior, config::DbConfig,
    limits::Limit, params,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

/// 跨确认对话框仅保留统计和校验信息，不长期占用数据库事务或保留源记录。
pub struct UwpSnapshotPreview {
    pub favorites: usize,
    pub history: usize,
    pub skipped: usize,
    pub issues: usize,
    pub already_imported: bool,
    path: PathBuf,
    digest: String,
    session: Arc<()>,
    revision: Revision,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportReport {
    pub batch_id: i64,
    pub imported_at: String,
    pub source_favorites: usize,
    pub source_history: usize,
    /// 此批新增的关注和新增或更新的历史，分别按站点及房间号去重。
    pub favorites: usize,
    pub history: usize,
    /// 批内重复或目标已保留的记录数，不含异常记录。
    pub skipped: usize,
    pub issues: usize,
    /// 重复选择相同文件时原样返回上一批的统计，不恢复已删除的内容。
    pub already_imported: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportIssue {
    pub source: String,
    pub source_id: i64,
    pub reason: String,
    pub site_name: Option<String>,
    pub room_id: Option<String>,
    pub user_name: Option<String>,
    pub photo: Option<String>,
    pub watch_time: Option<String>,
}

const REPORT: &str = "SELECT id,imported_at,source_favorites,source_history,
                      favorites,history,skipped,issues FROM import_batches";

fn report(row: &Row<'_>) -> rusqlite::Result<ImportReport> {
    Ok(ImportReport {
        batch_id: row.get(0)?,
        imported_at: row.get(1)?,
        source_favorites: row.get(2)?,
        source_history: row.get(3)?,
        favorites: row.get(4)?,
        history: row.get(5)?,
        skipped: row.get(6)?,
        issues: row.get(7)?,
        already_imported: false,
    })
}

fn check_sidecars(path: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut side = path.as_os_str().to_owned();
        side.push(suffix);
        ensure!(
            !Path::new(&side).try_exists()?,
            "快照旁存在 SQLite 日志或共享文件，请先导出独立的一致性快照，不要删除原日志"
        );
    }
    Ok(())
}

fn copy_snapshot(path: &Path, target: &Path) -> Result<String> {
    ensure!(fs::symlink_metadata(path)?.is_file(), "请选择普通快照文件");
    check_sidecars(path)?;
    let mut input = File::open(path)?;
    let before = input.metadata()?;
    ensure!(
        (100..=128 * 1024 * 1024).contains(&before.len()),
        "快照过小或超过 128 MiB"
    );
    let mut copy = File::create_new(target)?;
    let mut digest = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        ensure!(total <= before.len(), "快照在复制时变大");
        digest.update(&buf[..n]);
        copy.write_all(&buf[..n])?;
    }
    check_sidecars(path)?;
    let after = input.metadata()?;
    ensure!(
        total == before.len() && after.len() == total && before.modified()? == after.modified()?,
        "快照在复制时发生变化"
    );
    Ok(format!("{:x}", digest.finalize()))
}

fn snapshot_db(path: &Path) -> Result<Connection> {
    #[cfg(target_os = "macos")]
    let path = crate::sqlite_path(path);
    let source = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    source.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    source.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_VIEW, false)?;
    source.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)?;
    source.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
    source.set_limit(Limit::SQLITE_LIMIT_LENGTH, 1024 * 1024)?;
    source.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    Ok(source)
}

pub(crate) fn site_id(name: &str) -> Option<&'static str> {
    // 与 AllLive.Core 各站点 Name 及 FavoriteVM 的 SiteId 对应。
    match name {
        "哔哩哔哩直播" | "bilibili" => Some("bilibili"),
        "虎牙直播" | "huya" => Some("huya"),
        "斗鱼直播" | "douyu" => Some("douyu"),
        "抖音直播" | "douyin" => Some("douyin"),
        _ => None,
    }
}

fn watch_time(text: &str) -> Option<NaiveDateTime> {
    // DatabaseHelper.AddHistory 传 DateTime.Now。Microsoft.Data.Sqlite 最多保留 7 位小数。
    // 按无时区的原始精度比较，.1 与 .1000000 表示同一时刻。存储时仍保留原文。
    let (stamp, fraction) = text.split_at_checked(19)?;
    if !(fraction.is_empty()
        || (fraction.starts_with('.')
            && (2..=8).contains(&fraction.len())
            && fraction[1..].bytes().all(|b| b.is_ascii_digit())))
    {
        return None;
    }
    let t = NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S%.f").ok()?;
    (t.year() > 0
        && t.nanosecond() < 1_000_000_000
        && t.format("%Y-%m-%d %H:%M:%S").to_string() == stamp)
        .then_some(t)
}

#[derive(Default)]
struct Tally {
    rows: usize,
    issues: usize,
    changes: usize,
}

enum Pass<'a> {
    Preview(&'a Connection),
    Apply(i64),
}

fn import_rows(
    source: &Connection,
    dest: &Connection,
    pass: Pass<'_>,
    history: bool,
) -> Result<Tally> {
    let (name, select) = if history {
        (
            "History",
            "SELECT id,user_name,site_name,photo,room_id,
          CASE typeof(watch_time) WHEN 'blob' THEN '0x'||hex(watch_time)
          ELSE CAST(watch_time AS TEXT) END FROM History ORDER BY id",
        )
    } else {
        (
            "Favorite",
            "SELECT id,user_name,site_name,photo,room_id,NULL FROM Favorite ORDER BY id",
        )
    };
    let expected: usize =
        source.query_row(&format!("SELECT count(*) FROM {name}"), [], |r| r.get(0))?;
    ensure!(expected <= 500_000, "单表超过 50 万条");
    let mut query = source.prepare(select)?;
    let mut rows = query.query([])?;
    let mut tally = Tally::default();
    let mut existing = dest.prepare(if history {
        "SELECT CASE WHEN imported_by IS NOT NULL THEN watched_at END FROM history WHERE site=? AND room_id=?"
    } else {
        "SELECT NULL FROM favorites WHERE site=? AND room_id=?"
    })?;
    let mut seen = match pass {
        Pass::Preview(scratch) => {
            Some(scratch.prepare("INSERT OR IGNORE INTO seen VALUES (?,?,?)")?)
        }
        Pass::Apply(_) => None,
    };
    let mut upsert = dest.prepare(if history {
        "INSERT INTO history(site,room_id,anchor,avatar,title,cover,watched_at,imported_by)
         VALUES(?1,?2,?3,?4,'','',?5,?6)
         ON CONFLICT(site,room_id) DO UPDATE SET anchor=excluded.anchor,avatar=excluded.avatar,
             watched_at=excluded.watched_at,imported_by=excluded.imported_by"
    } else {
        "INSERT INTO favorites(site,room_id,anchor,avatar,title,cover) VALUES(?1,?2,?3,?4,'','')
         ON CONFLICT(site,room_id) DO NOTHING"
    })?;
    let mut issue = dest.prepare(
        "INSERT INTO import_issues(batch_id,source,source_id,reason,site_name,room_id,user_name,photo,watch_time)
         VALUES(?,?,?,?,?,?,?,?,?)",
    )?;
    while let Some(row) = rows.next()? {
        let source_id: i64 = row.get(0)?;
        let user: Option<String> = row.get(1)?;
        let site_name: Option<String> = row.get(2)?;
        let photo: Option<String> = row.get(3)?;
        let room_id: Option<String> = row.get(4)?;
        let time: Option<String> = row.get(5)?;
        let site = site_name.as_deref().and_then(site_id);
        let mut reasons = Vec::new();
        if site.is_none() {
            reasons.push("unknown_site");
        }
        if !room_id.as_deref().is_some_and(valid_id) {
            reasons.push("invalid_room");
        }
        let watched = time.as_deref().and_then(watch_time);
        if history && watched.is_none() {
            reasons.push("invalid_watch_time");
        }
        tally.rows += 1;
        if !reasons.is_empty() {
            tally.issues += 1;
            if let Pass::Apply(batch) = pass {
                issue.execute(params![
                    batch,
                    name,
                    source_id,
                    reasons.join(","),
                    site_name,
                    room_id,
                    user,
                    photo,
                    time
                ])?;
            }
            continue;
        }
        // 预览和写入共用冲突规则。保留已有关注、本机观看以及无法比较的旧时间。
        let old: Option<Option<String>> = existing
            .query_row(params![site, room_id], |r| r.get(0))
            .optional()?;
        if let Some(prior) = old
            && prior
                .as_deref()
                .and_then(watch_time)
                .zip(watched)
                .is_none_or(|(a, b)| a >= b)
        {
            continue;
        }
        if let Some(seen) = &mut seen {
            // 同一房间即使有多次符合条件的更新，也只影响一条目标记录。
            tally.changes += seen.execute(params![history, site, room_id])?;
        } else if let Pass::Apply(batch) = pass {
            let user = user.as_deref().unwrap_or_default();
            let avatar = photo.as_deref().unwrap_or_default();
            if history {
                upsert.execute(params![site, room_id, user, avatar, time, batch])?;
            } else {
                upsert.execute(params![site, room_id, user, avatar])?;
            }
        }
    }
    ensure!(tally.rows == expected, "源表 {name} 行数校验失败");
    Ok(tally)
}

struct Snapshot {
    db: Connection,
    temp: tempfile::TempDir,
    digest: String,
}

impl Snapshot {
    fn open(path: &Path) -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let copy = temp.path().join("snapshot.db");
        let digest = copy_snapshot(path, &copy)?;
        let db = snapshot_db(&copy)?;
        let check: String = db.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        ensure!(check == "ok", "快照完整性检查失败");
        let tables: i64 = db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type='table' AND rootpage>0
             AND name COLLATE NOCASE IN ('Favorite','History')",
            [],
            |r| r.get(0),
        )?;
        ensure!(tables == 2, "快照缺少 UWP 关注或历史表");
        Ok(Self { db, temp, digest })
    }
}

impl Store {
    /// 只读核对 UWP 数据库。用独立临时表去重，不写客户端库或用户选择的源文件。
    pub fn preview_uwp_snapshot(&self, path: impl AsRef<Path>) -> Result<UwpSnapshotPreview> {
        let path = path.as_ref().to_owned();
        let mut snapshot = Snapshot::open(&path)?;
        let digest = snapshot.digest;
        let tx = self.db.unchecked_transaction()?;
        let revision = revision(&tx)?;
        let prior = tx
            .query_row(&format!("{REPORT} WHERE digest=?"), [&digest], report)
            .optional()?;
        let (favorites, history, skipped, issues) = if let Some(r) = &prior {
            (r.favorites, r.history, r.skipped, r.issues)
        } else {
            let source = snapshot.db.transaction()?;
            let mut scratch = Connection::open(snapshot.temp.path().join("keys.db"))?;
            scratch.execute_batch("CREATE TABLE seen(history INTEGER, site TEXT, room TEXT, PRIMARY KEY(history,site,room)) WITHOUT ROWID;")?;
            let keys = scratch.transaction()?;
            let f = import_rows(&source, &tx, Pass::Preview(&keys), false)?;
            let h = import_rows(&source, &tx, Pass::Preview(&keys), true)?;
            let issues = f.issues + h.issues;
            let skipped = f.rows + h.rows - f.changes - h.changes - issues;
            (f.changes, h.changes, skipped, issues)
        };
        tx.commit()?;
        drop(snapshot.db);
        snapshot.temp.close()?;
        Ok(UwpSnapshotPreview {
            favorites,
            history,
            skipped,
            issues,
            already_imported: prior.is_some(),
            path,
            digest,
            session: self.session.clone(),
            revision,
        })
    }

    /// 用户确认后重新核对源文件和目标库。预览失效时拒绝写入。
    pub fn apply_uwp_snapshot(&mut self, plan: UwpSnapshotPreview) -> Result<ImportReport> {
        ensure!(
            Arc::ptr_eq(&plan.session, &self.session),
            "预览来自另一数据库连接"
        );
        self.import_snapshot(&plan.path, Some(&plan))
    }

    /// 用户明确选择独立一致性快照后调用。仅导入关注和历史，不触碰 UWP 设置或登录态。
    pub fn import_uwp_snapshot(&mut self, path: impl AsRef<Path>) -> Result<ImportReport> {
        self.import_snapshot(path.as_ref(), None)
    }

    fn import_snapshot(
        &mut self,
        path: &Path,
        plan: Option<&UwpSnapshotPreview>,
    ) -> Result<ImportReport> {
        let mut snapshot = Snapshot::open(path)?;
        let digest = snapshot.digest;
        let source = snapshot.db.transaction()?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(plan) = plan {
            ensure!(
                plan.digest == digest && plan.revision == revision(&tx)?,
                "快照或目标库已更改"
            );
        }
        let query = format!("{REPORT} WHERE digest=?");
        if let Some(mut prior) = tx.query_row(&query, [&digest], report).optional()? {
            prior.already_imported = true;
            return Ok(prior);
        }
        tx.execute(
            "INSERT INTO import_batches(digest,source_favorites,source_history) VALUES(?,0,0)",
            [&digest],
        )?;
        let batch = tx.last_insert_rowid();
        let count = |sql| tx.query_row(sql, [], |r| r.get::<_, usize>(0));
        let before = count("SELECT count(*) FROM favorites")?;
        let source_favorites = import_rows(&source, &tx, Pass::Apply(batch), false)
            .context("关注导入失败")?
            .rows;
        let source_history = import_rows(&source, &tx, Pass::Apply(batch), true)
            .context("历史导入失败")?
            .rows;
        source.commit()?;
        drop(snapshot.db);
        snapshot.temp.close()?;
        let favorites = count("SELECT count(*) FROM favorites")?
            .checked_sub(before)
            .context("关注记录数异常")?;
        let history: usize = tx.query_row(
            "SELECT count(*) FROM history WHERE imported_by=?",
            [batch],
            |r| r.get(0),
        )?;
        let issues: usize = tx.query_row(
            "SELECT count(*) FROM import_issues WHERE batch_id=?",
            [batch],
            |r| r.get(0),
        )?;
        let skipped = (source_favorites + source_history)
            .checked_sub(favorites + history + issues)
            .context("批次行数校验失败")?;
        if let Some(plan) = plan {
            ensure!(
                !plan.already_imported
                    && (favorites, history, skipped, issues)
                        == (plan.favorites, plan.history, plan.skipped, plan.issues),
                "导入结果与预览不一致"
            );
        }
        tx.execute(
            "UPDATE import_batches SET source_favorites=?,source_history=?,favorites=?,history=?,skipped=?,issues=? WHERE id=?",
            params![source_favorites, source_history, favorites, history, skipped, issues, batch],
        )?;
        let result = tx.query_row(&query, [&digest], report)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn imports(&self, offset: usize, limit: usize) -> Result<Vec<ImportReport>> {
        let mut query = self
            .db
            .prepare(&format!("{REPORT} ORDER BY id DESC LIMIT ? OFFSET ?"))?;
        Ok(query
            .query_map(page(offset, limit)?, report)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// 供导入明细页使用。只读取来源表、原表 id 和本地原因码，避免将原记录带到 UI。
    /// 批内重复及目标已保留的行只记入 ImportReport.skipped，没有逐行记录。
    pub fn import_issue_reasons(
        &self,
        batch_id: i64,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<(String, i64, String)>> {
        let [limit, offset] = page(offset, limit)?;
        let mut query = self.db.prepare(
            "SELECT source,source_id,reason FROM import_issues
             WHERE batch_id=? ORDER BY source,source_id LIMIT ? OFFSET ?",
        )?;
        let rows = query.query_map([batch_id, limit, offset], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn import_issues(
        &self,
        batch_id: i64,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<ImportIssue>> {
        let [limit, offset] = page(offset, limit)?;
        let mut query = self.db.prepare(
            "SELECT source,source_id,reason,site_name,room_id,user_name,photo,watch_time
             FROM import_issues WHERE batch_id=? ORDER BY source,source_id LIMIT ? OFFSET ?",
        )?;
        let rows = query.query_map([batch_id, limit, offset], |r| {
            Ok(ImportIssue {
                source: r.get(0)?,
                source_id: r.get(1)?,
                reason: r.get(2)?,
                site_name: r.get(3)?,
                room_id: r.get(4)?,
                user_name: r.get(5)?,
                photo: r.get(6)?,
                watch_time: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
