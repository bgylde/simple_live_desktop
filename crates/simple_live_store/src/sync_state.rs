//! 统一双向同步的数据模型、变更追踪、墓碑 GC 与整批原子写入/撤销。
use crate::{Store, exchange};
use anyhow::{Result, ensure};
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const SYNC_BUNDLE_VERSION: u32 = 1;
pub const TOMBSTONE_MAX_AGE_MS: i64 = 90 * 24 * 60 * 60 * 1000;
pub const TOMBSTONE_MAX_COUNT: usize = 10_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncScope {
    pub favorites: bool,
    pub history: bool,
    pub keywords: bool,
}

impl Default for SyncScope {
    fn default() -> Self {
        Self {
            favorites: true,
            history: true,
            keywords: true,
        }
    }
}

impl SyncScope {
    pub const ALL: Self = Self {
        favorites: true,
        history: true,
        keywords: true,
    };

    pub fn is_empty(self) -> bool {
        !self.favorites && !self.history && !self.keywords
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncFavorite {
    pub site: String,
    pub room_id: String,
    pub anchor: String,
    pub avatar: String,
    pub added_at: String,
    pub tag: Option<String>,
    pub updated_at_ms: i64,
    pub tag_updated_at_ms: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncTag {
    pub id: String,
    pub tag: String,
    pub members: Vec<String>,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncHistory {
    pub site: String,
    pub room_id: String,
    pub anchor: String,
    pub avatar: String,
    pub watched_at: String,
    pub watched_at_ms: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncKeyword {
    pub word: String,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncTombstone {
    pub kind: String,
    pub key: String,
    pub deleted_at_ms: i64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncBundle {
    pub version: u32,
    pub device_id: String,
    pub exported_at_ms: i64,
    pub history_cleared_at_ms: i64,
    pub has_meta: bool,
    pub favorites: Vec<SyncFavorite>,
    pub tags: Vec<SyncTag>,
    pub history: Vec<SyncHistory>,
    pub keywords: Vec<SyncKeyword>,
    pub tombstones: Vec<SyncTombstone>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SyncStatusInfo {
    pub device_id: String,
    pub local_change_seq: u64,
    pub last_sync_at_ms: i64,
    pub last_sync_source: String,
    pub last_sync_summary: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UndoInfo {
    pub created_at_ms: i64,
    pub source: String,
    pub summary: String,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn parse_time_ms(value: &str) -> i64 {
    if let Ok(dt) = DateTime::parse_from_rfc3339(value) {
        return dt.timestamp_millis();
    }
    let trimmed = value.trim();
    if trimmed.len() >= 19 {
        let format = if trimmed.as_bytes().get(10) == Some(&b'T') {
            "%Y-%m-%dT%H:%M:%S"
        } else {
            "%Y-%m-%d %H:%M:%S"
        };
        if let Ok(naive) = NaiveDateTime::parse_from_str(&trimmed[..19], format) {
            let secs = Utc.from_utc_datetime(&naive).timestamp_millis();
            let frac = trimmed
                .get(20..)
                .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next())
                .filter(|s| !s.is_empty())
                .map(|s| {
                    let take = s.len().min(3);
                    let mut val = s[..take].parse::<i64>().unwrap_or(0);
                    for _ in take..3 {
                        val *= 10;
                    }
                    val
                })
                .unwrap_or(0);
            return secs + frac;
        }
    }
    0
}

pub(crate) fn migrate(db: &Connection) -> Result<()> {
    let now = now_ms();
    let added_fav_updated = !db.column_exists(None, "favorites", "updated_at")?;
    let added_fav_tag_updated = !db.column_exists(None, "favorites", "tag_updated_at")?;
    let added_tag_updated = !db.column_exists(None, "favorite_tags", "updated_at")?;

    if added_fav_updated {
        db.execute(
            "ALTER TABLE favorites ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if added_fav_tag_updated {
        db.execute(
            "ALTER TABLE favorites ADD COLUMN tag_updated_at INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if added_tag_updated {
        db.execute(
            "ALTER TABLE favorite_tags ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if db.table_exists(None, "undo_tags")? && !db.column_exists(None, "undo_tags", "updated_at")? {
        db.execute(
            "ALTER TABLE undo_tags ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }

    db.execute_batch(include_str!("sync_state.sql"))?;

    if added_fav_updated || added_fav_tag_updated {
        // 回填新增同步时间列不能使旧版撤销记录失效。
        let had_undo_trigger: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='trigger' AND name='exchange_favorites_UPDATE')",
            [],
            |r| r.get(0),
        )?;
        if had_undo_trigger {
            db.execute("DROP TRIGGER IF EXISTS exchange_favorites_UPDATE", [])?;
        }
        set_suppressed(db, true)?;
        let backfill_res = (|| -> Result<()> {
            let mut stmt = db.prepare("SELECT seq, added_at FROM favorites")?;
            let rows: Vec<(i64, String)> = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut upd = db.prepare(
                "UPDATE favorites SET updated_at = CASE WHEN updated_at = 0 THEN ?1 ELSE updated_at END,
                                      tag_updated_at = CASE WHEN tag_updated_at = 0 THEN ?1 ELSE tag_updated_at END
                 WHERE seq = ?2",
            )?;
            for (seq, added_at) in rows {
                let ts = parse_time_ms(&added_at);
                upd.execute(params![if ts > 0 { ts } else { now }, seq])?;
            }
            Ok(())
        })();
        let _ = set_suppressed(db, false);
        backfill_res?;
        if had_undo_trigger {
            db.execute_batch(
                "CREATE TRIGGER IF NOT EXISTS exchange_favorites_UPDATE
                 AFTER UPDATE OF site, room_id, anchor, avatar, added_at, title, cover ON favorites
                 BEGIN DELETE FROM exchange_undo
                 WHERE history=0 AND site=OLD.site AND room_id=OLD.room_id; END;",
            )?;
        }
    }
    if db.table_exists(None, "exchange_undo")? {
        db.execute_batch(
            "DROP TRIGGER IF EXISTS exchange_favorites_UPDATE;
             CREATE TRIGGER exchange_favorites_UPDATE
             AFTER UPDATE OF site, room_id, anchor, avatar, added_at, title, cover ON favorites
             BEGIN DELETE FROM exchange_undo
             WHERE history=0 AND site=OLD.site AND room_id=OLD.room_id; END;",
        )?;
    }
    if added_tag_updated {
        set_suppressed(db, true)?;
        let res = db.execute(
            "UPDATE favorite_tags SET updated_at = ? WHERE updated_at = 0",
            [now],
        );
        let _ = set_suppressed(db, false);
        res?;
    }

    let meta_count: i64 =
        db.query_row("SELECT count(*) FROM sync_keyword_meta", [], |r| r.get(0))?;
    if meta_count == 0 {
        let words = exchange::local_keywords(db).unwrap_or_default();
        if !words.is_empty() {
            let mut ins = db.prepare(
                "INSERT OR IGNORE INTO sync_keyword_meta(word, updated_at) VALUES(?, ?)",
            )?;
            for word in words {
                ins.execute(params![word, now])?;
            }
        }
    }
    Ok(())
}

pub(crate) fn is_suppressed(db: &Connection) -> Result<bool> {
    let active: i64 = db
        .prepare_cached("SELECT active FROM sync_suppress WHERE id = 1")?
        .query_row([], |r| r.get(0))
        .optional()?
        .unwrap_or(0);
    Ok(active != 0)
}

pub(crate) fn set_suppressed(db: &Connection, active: bool) -> Result<()> {
    db.prepare_cached("UPDATE sync_suppress SET active = ? WHERE id = 1")?
        .execute([i64::from(active)])?;
    Ok(())
}

pub(crate) fn advance_clock(db: &Connection, bump_change_seq: bool) -> Result<i64> {
    let now = now_ms();
    let sql = if bump_change_seq {
        "UPDATE sync_state SET clock_ms = max(?1, clock_ms + 1), local_change_seq = local_change_seq + 1 WHERE id = 1 RETURNING clock_ms"
    } else {
        "UPDATE sync_state SET clock_ms = max(?1, clock_ms + 1) WHERE id = 1 RETURNING clock_ms"
    };
    let ts: i64 = db.query_row(sql, [now], |r| r.get(0))?;
    Ok(ts)
}

pub(crate) fn record_keyword_diff(
    db: &Connection,
    before: &[String],
    after: &[String],
) -> Result<()> {
    if is_suppressed(db)? || before == after {
        return Ok(());
    }
    let before_set: HashSet<&str> = before.iter().map(String::as_str).collect();
    let after_set: HashSet<&str> = after.iter().map(String::as_str).collect();
    let ts = advance_clock(db, true)?;
    for word in after {
        if !before_set.contains(word.as_str()) {
            db.prepare_cached(
                "INSERT INTO sync_keyword_meta(word, updated_at) VALUES(?, ?)
                 ON CONFLICT(word) DO UPDATE SET updated_at = excluded.updated_at",
            )?
            .execute(params![word, ts])?;
            db.prepare_cached(
                "DELETE FROM sync_tombstones WHERE kind = 'keyword' AND item_key = ?",
            )?
            .execute([word])?;
        }
    }
    for word in before {
        if !after_set.contains(word.as_str()) {
            db.prepare_cached("DELETE FROM sync_keyword_meta WHERE word = ?")?
                .execute([word])?;
            db.prepare_cached(
                "INSERT INTO sync_tombstones(kind, item_key, deleted_at) VALUES('keyword', ?, ?)
                 ON CONFLICT(kind, item_key) DO UPDATE SET deleted_at = excluded.deleted_at",
            )?
            .execute(params![word, ts])?;
        }
    }
    Ok(())
}

pub(crate) fn record_history_clear(db: &Connection) -> Result<()> {
    set_suppressed(db, true)?;
    let res = (|| {
        let ts = advance_clock(db, true)?;
        db.execute("DELETE FROM history", [])?;
        db.execute("DELETE FROM sync_tombstones WHERE kind = 'history'", [])?;
        db.execute(
            "UPDATE sync_state SET history_cleared_at = max(history_cleared_at, ?) WHERE id = 1",
            [ts],
        )?;
        Ok(())
    })();
    let _ = set_suppressed(db, false);
    res
}

fn gc_tombstones(mut tombstones: Vec<SyncTombstone>, now: i64) -> Vec<SyncTombstone> {
    let cutoff = now.saturating_sub(TOMBSTONE_MAX_AGE_MS);
    tombstones.retain(|t| t.deleted_at_ms >= cutoff);
    if tombstones.len() > TOMBSTONE_MAX_COUNT {
        tombstones.sort_by_key(|b| std::cmp::Reverse(b.deleted_at_ms));
        tombstones.truncate(TOMBSTONE_MAX_COUNT);
    }
    tombstones.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.key.cmp(&b.key)));
    tombstones
}

fn read_tombstones(db: &Connection) -> Result<Vec<SyncTombstone>> {
    let mut stmt = db.prepare(
        "SELECT kind, item_key, deleted_at FROM sync_tombstones ORDER BY kind, item_key",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok(SyncTombstone {
                kind: r.get(0)?,
                key: r.get(1)?,
                deleted_at_ms: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn read_keyword_meta(db: &Connection) -> Result<HashMap<String, i64>> {
    let mut stmt = db.prepare("SELECT word, updated_at FROM sync_keyword_meta")?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    Ok(rows)
}

pub(crate) fn save_meta_undo(db: &Connection, source: &str, summary: &str) -> Result<()> {
    let cleared: i64 = db.query_row(
        "SELECT history_cleared_at FROM sync_state WHERE id = 1",
        [],
        |r| r.get(0),
    )?;
    let tombstones = serde_json::to_string(&read_tombstones(db)?)?;
    let kw_meta: Vec<(String, i64)> = read_keyword_meta(db)?.into_iter().collect();
    let kw_meta_json = serde_json::to_string(&kw_meta)?;
    db.execute("DELETE FROM sync_meta_undo", [])?;
    db.execute(
        "INSERT INTO sync_meta_undo(id, created_at, source, summary, history_cleared_at, tombstones_json, keyword_meta_json)
         VALUES(1, ?, ?, ?, ?, ?, ?)",
        params![now_ms(), source, summary, cleared, tombstones, kw_meta_json],
    )?;
    Ok(())
}

pub(crate) fn restore_meta_undo(db: &Connection) -> Result<bool> {
    let row: Option<(i64, String, String)> = db
        .query_row(
            "SELECT history_cleared_at, tombstones_json, keyword_meta_json FROM sync_meta_undo WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((cleared, tombstones_json, kw_meta_json)) = row else {
        return Ok(false);
    };
    let tombstones: Vec<SyncTombstone> = serde_json::from_str(&tombstones_json)?;
    let kw_meta: Vec<(String, i64)> = serde_json::from_str(&kw_meta_json)?;
    db.execute("DELETE FROM sync_tombstones", [])?;
    {
        let mut ins = db.prepare(
            "INSERT OR REPLACE INTO sync_tombstones(kind, item_key, deleted_at) VALUES(?, ?, ?)",
        )?;
        for t in tombstones {
            ins.execute(params![t.kind, t.key, t.deleted_at_ms])?;
        }
    }
    db.execute("DELETE FROM sync_keyword_meta", [])?;
    {
        let mut ins =
            db.prepare("INSERT OR REPLACE INTO sync_keyword_meta(word, updated_at) VALUES(?, ?)")?;
        for (word, ts) in kw_meta {
            ins.execute(params![word, ts])?;
        }
    }
    db.execute(
        "UPDATE sync_state SET history_cleared_at = ? WHERE id = 1",
        [cleared],
    )?;
    db.execute("DELETE FROM sync_meta_undo", [])?;
    Ok(true)
}

impl Store {
    pub fn local_change_seq(&self) -> Result<u64> {
        let seq: i64 = self.db.query_row(
            "SELECT local_change_seq FROM sync_state WHERE id = 1",
            [],
            |r| r.get(0),
        )?;
        Ok(seq.max(0) as u64)
    }

    pub fn sync_status(&self) -> Result<SyncStatusInfo> {
        let row = self.db.query_row(
            "SELECT device_id, local_change_seq, last_sync_at, last_sync_source, last_sync_summary
             FROM sync_state WHERE id = 1",
            [],
            |r| {
                Ok(SyncStatusInfo {
                    device_id: r.get(0)?,
                    local_change_seq: r.get::<_, i64>(1)?.max(0) as u64,
                    last_sync_at_ms: r.get(2)?,
                    last_sync_source: r.get(3)?,
                    last_sync_summary: r.get(4)?,
                })
            },
        )?;
        Ok(row)
    }

    pub fn record_sync_status(&self, source: &str, summary: &str) -> Result<()> {
        let now = now_ms();
        self.db.execute(
            "UPDATE sync_state
             SET last_sync_at = ?, last_sync_source = ?, last_sync_summary = ?
             WHERE id = 1",
            params![now, source, summary],
        )?;
        Ok(())
    }

    pub fn last_undo_info(&self) -> Result<Option<UndoInfo>> {
        let present: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='sync_meta_undo')",
            [],
            |r| r.get(0),
        )?;
        if !present {
            return Ok(None);
        }
        let info = self
            .db
            .query_row(
                "SELECT created_at, source, summary FROM sync_meta_undo WHERE id = 1",
                [],
                |r| {
                    Ok(UndoInfo {
                        created_at_ms: r.get(0)?,
                        source: r.get(1)?,
                        summary: r.get(2)?,
                    })
                },
            )
            .optional()?;
        Ok(info)
    }

    pub fn export_sync_bundle(&self) -> Result<SyncBundle> {
        let tx = self.db.unchecked_transaction()?;
        let now = now_ms();
        let (device_id, history_cleared_at_ms): (String, i64) = tx.query_row(
            "SELECT device_id, history_cleared_at FROM sync_state WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;

        let mut favorites = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT f.site, f.room_id, f.anchor, f.avatar, f.added_at, m.tag, f.updated_at, f.tag_updated_at
                 FROM favorites f
                 LEFT JOIN favorite_members m ON m.user_id = f.site || '_' || f.room_id
                 ORDER BY f.seq DESC",
            )?;
            let rows = stmt.query_map([], |r| {
                let added_at: String = r.get(4)?;
                let updated: i64 = r.get(6)?;
                let tag_updated: i64 = r.get(7)?;
                let fallback = {
                    let ts = parse_time_ms(&added_at);
                    if ts > 0 { ts } else { now }
                };
                Ok(SyncFavorite {
                    site: r.get(0)?,
                    room_id: r.get(1)?,
                    anchor: r.get(2)?,
                    avatar: r.get(3)?,
                    added_at,
                    tag: r.get(5)?,
                    updated_at_ms: if updated > 0 { updated } else { fallback },
                    tag_updated_at_ms: if tag_updated > 0 {
                        tag_updated
                    } else {
                        fallback
                    },
                })
            })?;
            for row in rows {
                favorites.push(row?);
            }
        }

        let mut tags: Vec<SyncTag> = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT t.id, t.tag, t.updated_at, m.user_id
                 FROM favorite_tags t
                 LEFT JOIN favorite_members m USING(tag)
                 ORDER BY t.seq, m.seq",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                let updated: i64 = row.get(2)?;
                if tags.last().is_none_or(|g| g.id != id) {
                    tags.push(SyncTag {
                        id,
                        tag: row.get(1)?,
                        members: Vec::new(),
                        updated_at_ms: if updated > 0 { updated } else { now },
                    });
                }
                if let Some(member) = row.get::<_, Option<String>>(3)? {
                    tags.last_mut().unwrap().members.push(member);
                }
            }
        }

        let mut history = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT site, room_id, anchor, avatar, watched_at FROM history
                 ORDER BY (imported_by IS NULL) DESC, watched_at DESC, seq DESC",
            )?;
            let rows = stmt.query_map([], |r| {
                let watched_at: String = r.get(4)?;
                let watched_at_ms = parse_time_ms(&watched_at);
                Ok(SyncHistory {
                    site: r.get(0)?,
                    room_id: r.get(1)?,
                    anchor: r.get(2)?,
                    avatar: r.get(3)?,
                    watched_at,
                    watched_at_ms,
                })
            })?;
            for row in rows {
                history.push(row?);
            }
        }

        let kw_meta = read_keyword_meta(&tx)?;
        let keywords = exchange::local_keywords(&tx)?
            .into_iter()
            .map(|word| {
                let updated_at_ms = kw_meta.get(&word).copied().unwrap_or(now);
                SyncKeyword {
                    word,
                    updated_at_ms,
                }
            })
            .collect();

        let tombstones = gc_tombstones(read_tombstones(&tx)?, now);
        tx.commit()?;

        Ok(SyncBundle {
            version: SYNC_BUNDLE_VERSION,
            device_id,
            exported_at_ms: now,
            history_cleared_at_ms,
            has_meta: true,
            favorites,
            tags,
            history,
            keywords,
            tombstones,
        })
    }

    /// 在单个写事务内按 scope 原子应用合并结果，生成单一整批撤销点。
    /// 同步写入不增加 local_change_seq，不触发自动同步循环。
    pub fn apply_sync_bundle(
        &mut self,
        next: &SyncBundle,
        scope: SyncScope,
        source: &str,
        summary: &str,
    ) -> Result<usize> {
        let now = now_ms();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        set_suppressed(&tx, true)?;
        let result: Result<usize> = (|| {
            exchange::reset_log(&tx)?;
            save_meta_undo(&tx, source, summary)?;
            let mut changes = 0usize;

            if scope.favorites {
                exchange::snapshot_tags(&tx)?;
                // 保留本地 title/cover，不清空未参与同步的展示字段。
                type ExistingFavRow = (
                    i64,
                    String,
                    String,
                    String,
                    String,
                    String,
                    Option<String>,
                    i64,
                    i64,
                );
                let mut existing_fav: HashMap<(String, String), ExistingFavRow> = HashMap::new();
                {
                    let mut stmt = tx.prepare(
                        "SELECT f.seq, f.site, f.room_id, f.title, f.anchor, f.avatar, f.cover, f.added_at, m.tag, f.updated_at, f.tag_updated_at
                         FROM favorites f
                         LEFT JOIN favorite_members m ON m.user_id = f.site || '_' || f.room_id",
                    )?;
                    let rows = stmt.query_map([], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, String>(5)?,
                            r.get::<_, String>(6)?,
                            r.get::<_, String>(7)?,
                            r.get::<_, Option<String>>(8)?,
                            r.get::<_, i64>(9)?,
                            r.get::<_, i64>(10)?,
                        ))
                    })?;
                    for row in rows {
                        let (seq, site, room, title, anchor, avatar, cover, added, tag, upd, tupd) =
                            row?;
                        existing_fav.insert(
                            (site, room),
                            (seq, title, anchor, avatar, cover, added, tag, upd, tupd),
                        );
                    }
                }

                let mut next_fav_keys = HashSet::with_capacity(next.favorites.len());
                // 反序插入使列表头（新关注）保持较大 seq，与 export_sync_bundle 顺序一致。
                for fav in next.favorites.iter().rev() {
                    let key = (fav.site.clone(), fav.room_id.clone());
                    next_fav_keys.insert(key.clone());
                    if let Some((
                        _seq,
                        _title,
                        old_anchor,
                        old_avatar,
                        _cover,
                        old_added,
                        old_tag,
                        old_upd,
                        old_tupd,
                    )) = existing_fav.get(&key)
                    {
                        let changed = old_anchor != &fav.anchor
                            || old_avatar != &fav.avatar
                            || old_added != &fav.added_at
                            || old_tag != &fav.tag;
                        if changed {
                            tx.prepare_cached(
                                "UPDATE favorites SET anchor = ?, avatar = ?, added_at = ?, updated_at = ?, tag_updated_at = ?
                                 WHERE site = ? AND room_id = ?",
                            )?
                            .execute(params![
                                fav.anchor,
                                fav.avatar,
                                fav.added_at,
                                fav.updated_at_ms.max(1),
                                fav.tag_updated_at_ms.max(1),
                                fav.site,
                                fav.room_id,
                            ])?;
                            tx.prepare_cached(
                                "INSERT OR REPLACE INTO exchange_undo(history,site,room_id,added,anchor,avatar,watched_at,imported_by,added_at)
                                 VALUES(0,?,?,0,?,?,NULL,NULL,?)",
                            )?
                            .execute(params![fav.site, fav.room_id, old_anchor, old_avatar, old_added])?;
                            changes += 1;
                        } else if *old_upd != fav.updated_at_ms
                            || *old_tupd != fav.tag_updated_at_ms
                        {
                            tx.prepare_cached(
                                "UPDATE favorites SET updated_at = ?, tag_updated_at = ? WHERE site = ? AND room_id = ?",
                            )?
                            .execute(params![
                                fav.updated_at_ms.max(1),
                                fav.tag_updated_at_ms.max(1),
                                fav.site,
                                fav.room_id,
                            ])?;
                        }
                    } else {
                        tx.prepare_cached(
                            "INSERT INTO favorites(site,room_id,title,anchor,avatar,cover,added_at,updated_at,tag_updated_at)
                             VALUES(?,?,'',?,?,'',?,?,?)",
                        )?
                        .execute(params![
                            fav.site,
                            fav.room_id,
                            fav.anchor,
                            fav.avatar,
                            fav.added_at,
                            fav.updated_at_ms.max(1),
                            fav.tag_updated_at_ms.max(1),
                        ])?;
                        tx.prepare_cached(
                            "INSERT OR REPLACE INTO exchange_undo(history,site,room_id,added,anchor,avatar,watched_at,imported_by,added_at)
                             VALUES(0,?,?,1,NULL,NULL,NULL,NULL,NULL)",
                        )?
                        .execute(params![fav.site, fav.room_id])?;
                        changes += 1;
                    }
                }

                for ((site, room), (seq, title, anchor, avatar, cover, added, _tag, _upd, _tupd)) in
                    existing_fav
                {
                    if !next_fav_keys.contains(&(site.clone(), room.clone())) {
                        tx.prepare_cached("DELETE FROM favorites WHERE seq = ?")?
                            .execute([seq])?;
                        tx.prepare_cached(
                            "INSERT OR REPLACE INTO exchange_undo(history,site,room_id,added,anchor,avatar,watched_at,imported_by,added_at,seq,title,cover)
                             VALUES(0,?,?,0,?,?,NULL,NULL,?,?,?,?)",
                        )?
                        .execute(params![site, room, anchor, avatar, added, seq, title, cover])?;
                        changes += 1;
                    }
                }

                // 重建标签与成员关系
                let mut old_tags_map: HashMap<String, (String, Vec<String>)> = HashMap::new();
                {
                    let mut stmt = tx.prepare(
                        "SELECT t.id, t.tag, m.user_id FROM favorite_tags t
                         LEFT JOIN favorite_members m USING(tag) ORDER BY t.seq, m.seq",
                    )?;
                    let mut rows = stmt.query([])?;
                    while let Some(row) = rows.next()? {
                        let name: String = row.get(1)?;
                        let entry = old_tags_map
                            .entry(name)
                            .or_insert_with(|| (row.get(0).unwrap_or_default(), Vec::new()));
                        if let Some(uid) = row.get::<_, Option<String>>(2)? {
                            entry.1.push(uid);
                        }
                    }
                }
                let mut tag_changes = 0usize;
                let mut new_tag_names = HashSet::new();
                for tag in &next.tags {
                    new_tag_names.insert(tag.tag.as_str());
                    match old_tags_map.get(&tag.tag) {
                        Some((_, old_members)) if old_members == &tag.members => {}
                        _ => tag_changes += 1,
                    }
                }
                for name in old_tags_map.keys() {
                    if !new_tag_names.contains(name.as_str()) {
                        tag_changes += 1;
                    }
                }

                tx.execute("DELETE FROM favorite_tags", [])?;
                {
                    let mut used_ids = HashSet::new();
                    let mut insert_real = tx.prepare(
                        "INSERT INTO favorite_tags(id, tag, updated_at) VALUES(?, ?, ?)",
                    )?;
                    for tag in &next.tags {
                        let id = if tag.id.is_empty() || !used_ids.insert(tag.id.clone()) {
                            let fresh: String =
                                tx.query_row("SELECT lower(hex(randomblob(16)))", [], |r| {
                                    r.get(0)
                                })?;
                            used_ids.insert(fresh.clone());
                            fresh
                        } else {
                            tag.id.clone()
                        };
                        insert_real.execute(params![id, tag.tag, tag.updated_at_ms.max(1)])?;
                    }
                }
                {
                    let mut ins_member = tx.prepare(
                        "INSERT OR REPLACE INTO favorite_members(user_id, tag) VALUES(?, ?)",
                    )?;
                    for tag in &next.tags {
                        if tag.tag == "全部" {
                            continue;
                        }
                        for uid in &tag.members {
                            ins_member.execute(params![uid, tag.tag])?;
                        }
                    }
                    // 确保内嵌 tag 字段与 favorite_members 一致
                    for fav in &next.favorites {
                        if let Some(tag_name) =
                            fav.tag.as_deref().filter(|t| *t != "全部" && !t.is_empty())
                        {
                            let exists: bool = tx
                                .prepare_cached(
                                    "SELECT EXISTS(SELECT 1 FROM favorite_tags WHERE tag = ?)",
                                )?
                                .query_row([tag_name], |r| r.get(0))?;
                            if !exists {
                                tx.prepare_cached(
                                    "INSERT INTO favorite_tags(tag, updated_at) VALUES(?, ?)",
                                )?
                                .execute(params![tag_name, fav.tag_updated_at_ms.max(1)])?;
                            }
                            ins_member.execute(params![
                                format!("{}_{}", fav.site, fav.room_id),
                                tag_name
                            ])?;
                        }
                    }
                }
                tx.execute("INSERT INTO undo_tags_ready VALUES(1, ?)", [tag_changes])?;
                changes += tag_changes;
            } else {
                tx.execute("INSERT INTO undo_tags_ready VALUES(1, 0)", [])?;
            }

            if scope.history {
                type ExistingHistRow = (i64, String, String, String, String, String, Option<i64>);
                let mut existing_hist: HashMap<(String, String), ExistingHistRow> = HashMap::new();
                {
                    let mut stmt = tx.prepare(
                        "SELECT seq, site, room_id, title, anchor, avatar, cover, watched_at, imported_by FROM history",
                    )?;
                    let rows = stmt.query_map([], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, String>(5)?,
                            r.get::<_, String>(6)?,
                            r.get::<_, String>(7)?,
                            r.get::<_, Option<i64>>(8)?,
                        ))
                    })?;
                    for row in rows {
                        let (seq, site, room, title, anchor, avatar, cover, watched, imp) = row?;
                        existing_hist.insert(
                            (site, room),
                            (seq, title, anchor, avatar, cover, watched, imp),
                        );
                    }
                }

                let mut next_hist_keys = HashSet::with_capacity(next.history.len());
                for hist in next.history.iter().rev() {
                    let key = (hist.site.clone(), hist.room_id.clone());
                    next_hist_keys.insert(key.clone());
                    if let Some((
                        _seq,
                        _title,
                        old_anchor,
                        old_avatar,
                        _cover,
                        old_watched,
                        old_imp,
                    )) = existing_hist.get(&key)
                    {
                        if old_anchor != &hist.anchor
                            || old_avatar != &hist.avatar
                            || old_watched != &hist.watched_at
                        {
                            let keep_imp = if old_watched == &hist.watched_at {
                                *old_imp
                            } else {
                                None
                            };
                            tx.prepare_cached(
                                "UPDATE history SET anchor = ?, avatar = ?, watched_at = ?, imported_by = ?
                                 WHERE site = ? AND room_id = ?",
                            )?
                            .execute(params![
                                hist.anchor,
                                hist.avatar,
                                hist.watched_at,
                                keep_imp,
                                hist.site,
                                hist.room_id,
                            ])?;
                            tx.prepare_cached(
                                "INSERT OR REPLACE INTO exchange_undo(history,site,room_id,added,anchor,avatar,watched_at,imported_by,added_at)
                                 VALUES(1,?,?,0,?,?,?,?,NULL)",
                            )?
                            .execute(params![
                                hist.site,
                                hist.room_id,
                                old_anchor,
                                old_avatar,
                                old_watched,
                                old_imp
                            ])?;
                            changes += 1;
                        }
                    } else {
                        tx.prepare_cached(
                            "INSERT INTO history(site,room_id,title,anchor,avatar,cover,watched_at)
                             VALUES(?,?,'',?,?,'',?)",
                        )?
                        .execute(params![
                            hist.site,
                            hist.room_id,
                            hist.anchor,
                            hist.avatar,
                            hist.watched_at,
                        ])?;
                        tx.prepare_cached(
                            "INSERT OR REPLACE INTO exchange_undo(history,site,room_id,added,anchor,avatar,watched_at,imported_by,added_at)
                             VALUES(1,?,?,1,NULL,NULL,NULL,NULL,NULL)",
                        )?
                        .execute(params![hist.site, hist.room_id])?;
                        changes += 1;
                    }
                }

                for ((site, room), (seq, title, anchor, avatar, cover, watched, imp)) in
                    existing_hist
                {
                    if !next_hist_keys.contains(&(site.clone(), room.clone())) {
                        tx.prepare_cached("DELETE FROM history WHERE seq = ?")?
                            .execute([seq])?;
                        tx.prepare_cached(
                            "INSERT OR REPLACE INTO exchange_undo(history,site,room_id,added,anchor,avatar,watched_at,imported_by,added_at,seq,title,cover)
                             VALUES(1,?,?,0,?,?,?,?,NULL,?,?,?)",
                        )?
                        .execute(params![site, room, anchor, avatar, watched, imp, seq, title, cover])?;
                        changes += 1;
                    }
                }

                tx.execute(
                    "UPDATE sync_state SET history_cleared_at = max(history_cleared_at, ?) WHERE id = 1",
                    [next.history_cleared_at_ms],
                )?;
            }

            if scope.keywords {
                let before_words = exchange::local_keywords(&tx)?;
                let after_words: Vec<String> =
                    next.keywords.iter().map(|k| k.word.clone()).collect();
                let kw_changes = before_words
                    .iter()
                    .filter(|w| !after_words.contains(w))
                    .count()
                    + after_words
                        .iter()
                        .filter(|w| !before_words.contains(w))
                        .count();
                if before_words != after_words {
                    exchange::save_keywords_with_undo(&tx, &before_words, &after_words)?;
                }
                tx.execute("DELETE FROM sync_keyword_meta", [])?;
                {
                    let mut ins = tx.prepare(
                        "INSERT OR REPLACE INTO sync_keyword_meta(word, updated_at) VALUES(?, ?)",
                    )?;
                    for kw in &next.keywords {
                        ins.execute(params![kw.word, kw.updated_at_ms.max(1)])?;
                    }
                }
                changes += kw_changes;
            }

            let merged_tombstones = gc_tombstones(next.tombstones.clone(), now);
            {
                let mut del_kinds = Vec::new();
                if scope.favorites {
                    del_kinds.push("favorite");
                    del_kinds.push("tag");
                }
                if scope.history {
                    del_kinds.push("history");
                }
                if scope.keywords {
                    del_kinds.push("keyword");
                }
                for kind in &del_kinds {
                    tx.prepare_cached("DELETE FROM sync_tombstones WHERE kind = ?")?
                        .execute([*kind])?;
                }
                let mut ins = tx.prepare(
                    "INSERT OR REPLACE INTO sync_tombstones(kind, item_key, deleted_at) VALUES(?, ?, ?)",
                )?;
                for t in merged_tombstones {
                    if del_kinds.contains(&t.kind.as_str()) {
                        ins.execute(params![t.kind, t.key, t.deleted_at_ms])?;
                    }
                }
            }

            ensure!(!summary.is_empty() || changes == 0, "同步摘要无效");
            tx.execute(
                "UPDATE sync_state
                 SET clock_ms = max(clock_ms, ?1, ?2),
                     last_sync_at = ?2,
                     last_sync_source = ?3,
                     last_sync_summary = ?4
                 WHERE id = 1",
                params![next.exported_at_ms, now, source, summary],
            )?;
            let _ = &tx;
            Ok(changes)
        })();
        let _ = set_suppressed(&tx, false);
        let changes = result?;
        tx.commit()?;
        Ok(changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Room;

    fn room(site: &str, id: &str, anchor: &str, title: &str) -> Room {
        Room {
            site: site.into(),
            id: id.into(),
            title: title.into(),
            anchor: anchor.into(),
            avatar: String::new(),
            cover: String::new(),
        }
    }

    #[test]
    fn triggers_track_changes_tombstones_and_skip_title_only_updates() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("sync.db"))?;
        assert_eq!(store.local_change_seq()?, 0);

        store.set_favorite(&room("huya", "100", "主播甲", "标题1"), true)?;
        let seq1 = store.local_change_seq()?;
        assert!(seq1 > 0);

        // 仅更新 title/cover 不应推进 local_change_seq 或 updated_at。
        let before = store.export_sync_bundle()?;
        assert_eq!(before.favorites.len(), 1);
        store.set_favorite(&room("huya", "100", "主播甲", "标题2"), true)?;
        assert_eq!(store.local_change_seq()?, seq1);
        let after_title = store.export_sync_bundle()?;
        assert_eq!(
            after_title.favorites[0].updated_at_ms,
            before.favorites[0].updated_at_ms
        );

        // 更新主播名应推进 updated_at。
        store.set_favorite(&room("huya", "100", "主播乙", "标题2"), true)?;
        let seq2 = store.local_change_seq()?;
        assert!(seq2 > seq1);
        let after_anchor = store.export_sync_bundle()?;
        assert!(after_anchor.favorites[0].updated_at_ms > before.favorites[0].updated_at_ms);

        // 取消关注应产生墓碑，重新关注应清除墓碑。
        store.set_favorite(&room("huya", "100", "", ""), false)?;
        let deleted = store.export_sync_bundle()?;
        assert!(deleted.favorites.is_empty());
        assert!(
            deleted
                .tombstones
                .iter()
                .any(|t| t.kind == "favorite" && t.key == "huya_100")
        );

        store.set_favorite(&room("huya", "100", "主播丙", "标题3"), true)?;
        let readded = store.export_sync_bundle()?;
        assert_eq!(readded.favorites.len(), 1);
        assert!(
            !readded
                .tombstones
                .iter()
                .any(|t| t.kind == "favorite" && t.key == "huya_100")
        );

        // 清空历史应推进 history_cleared_at。
        store.record_watch(&room("douyu", "42", "主播D", "标题D"))?;
        store.remove_history("douyu", "42")?;
        let removed_hist = store.export_sync_bundle()?;
        assert!(
            removed_hist
                .tombstones
                .iter()
                .any(|t| t.kind == "history" && t.key == "douyu_42")
        );
        store.clear_history()?;
        let cleared = store.export_sync_bundle()?;
        assert!(cleared.history_cleared_at_ms > 0);
        assert!(!cleared.tombstones.iter().any(|t| t.kind == "history"));
        Ok(())
    }

    #[test]
    fn apply_sync_bundle_is_atomic_suppresses_change_seq_and_undoes_completely() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path().join("bundle.db"))?;
        store.set_favorite(&room("huya", "1", "原甲", "本地标题"), true)?;
        store.record_watch(&room("huya", "1", "原甲", "历史标题"))?;
        let plan = store.preview_list(r#"["旧词"]"#.as_bytes(), crate::List::Keywords)?;
        store.apply_exchange(plan, true)?;
        let seq_before = store.local_change_seq()?;
        let before = store.export_sync_bundle()?;

        let mut incoming = before.clone();
        incoming.exported_at_ms += 1000;
        incoming.favorites[0].anchor = "新甲".into();
        incoming.favorites[0].updated_at_ms += 1000;
        incoming.favorites.push(SyncFavorite {
            site: "douyu".into(),
            room_id: "2".into(),
            anchor: "新乙".into(),
            avatar: String::new(),
            added_at: "2026-01-01T00:00:00Z".into(),
            tag: Some("分组A".into()),
            updated_at_ms: incoming.exported_at_ms,
            tag_updated_at_ms: incoming.exported_at_ms,
        });
        incoming.tags.push(SyncTag {
            id: "tag-a".into(),
            tag: "分组A".into(),
            members: vec!["douyu_2".into()],
            updated_at_ms: incoming.exported_at_ms,
        });
        incoming.keywords = vec![SyncKeyword {
            word: "新词".into(),
            updated_at_ms: incoming.exported_at_ms,
        }];
        incoming.tombstones.push(SyncTombstone {
            kind: "keyword".into(),
            key: "旧词".into(),
            deleted_at_ms: incoming.exported_at_ms,
        });

        let changed = store.apply_sync_bundle(
            &incoming,
            SyncScope::ALL,
            "WebDAV 同步",
            "本机 +1 关注、~1 关注",
        )?;
        assert!(changed > 0);
        // 同步写入不触发 local_change_seq 自增。
        assert_eq!(store.local_change_seq()?, seq_before);
        // 保留本地 title。
        assert_eq!(
            store
                .favorites(0, 10)?
                .iter()
                .find(|r| r.id == "1")
                .unwrap()
                .title,
            "本地标题"
        );
        assert!(store.last_undo_info()?.is_some());

        // 整批撤销还原所有表与墓碑。
        store.undo_exchange()?;
        let restored = store.export_sync_bundle()?;
        assert_eq!(restored.favorites.len(), 1);
        assert_eq!(restored.favorites[0].anchor, "原甲");
        assert_eq!(restored.tags.len(), 0);
        assert_eq!(restored.keywords.len(), 1);
        assert_eq!(restored.keywords[0].word, "旧词");
        assert!(restored.tombstones.is_empty());
        assert!(store.last_undo_info()?.is_none());
        Ok(())
    }

    #[test]
    fn player_defaults_keyword_edits_update_sync_meta_and_tombstones() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("kw.db"))?;
        let d0 = store.player_defaults()?;
        let mut d1 = d0.clone();
        d1.keywords = vec!["屏蔽A".into(), "屏蔽B".into()];
        let d1 = store.edit_player_defaults(&d0, &d1)?;
        let b1 = store.export_sync_bundle()?;
        assert_eq!(b1.keywords.len(), 2);

        let mut d2 = d1.clone();
        d2.keywords = vec!["屏蔽B".into()];
        store.edit_player_defaults(&d1, &d2)?;
        let b2 = store.export_sync_bundle()?;
        assert_eq!(b2.keywords.len(), 1);
        assert!(
            b2.tombstones
                .iter()
                .any(|t| t.kind == "keyword" && t.key == "屏蔽A")
        );
        Ok(())
    }
}
