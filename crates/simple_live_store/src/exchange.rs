//! Simple Live / UWP 关注和历史 JSON。网络、账户和原数据库均不参与交换。
use crate::{List, Store, validate};
mod keywords;
mod legacy_tv;
mod preview;
mod tags;
use anyhow::{Result, ensure};
use chrono::{DateTime, Datelike, NaiveDateTime};
pub use keywords::{PREFERENCE_BYTES, PREFERENCES, read_keywords};
pub(crate) use keywords::{
    local as local_keywords, save_with_undo as save_keywords_with_undo, set_words,
};
pub use legacy_tv::{LegacyTvCounts, LegacyTvPreview};
use preview::Breakdown;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::de::{Deserializer, SeqAccess, Visitor};
use serde_json::{Value, json, value::RawValue};
use sha2::{Digest, Sha256};
use simple_live_exchange::{MISSING_ROOM_TEXT, exchange_photo as photo, export_photo};
use std::{
    collections::HashMap,
    fmt,
    fs::{self, File},
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
pub(crate) use tags::snapshot as snapshot_tags;
use tempfile::NamedTempFile;

#[cfg(test)]
mod tests;

const LIMIT: u64 = 8 * 1024 * 1024;
const MAX_ROWS: usize = 50_000;
const MAX_ROW_BYTES: usize = 64 * 1024;

// 先给原始 JSON 数组建立有界的切片索引，再逐条解码。
// 避免海量小条目或嵌套的未知字段在检查行数前就展开为整个 Value 树。
struct Rows;

impl<'de> Visitor<'de> for Rows {
    type Value = Vec<&'de RawValue>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("关注或历史记录数组")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut rows = Vec::new();
        while let Some(row) = seq.next_element::<&RawValue>()? {
            if rows.len() == MAX_ROWS {
                return Err(serde::de::Error::custom("交换文件超过 5 万条"));
            }
            rows.push(row);
        }
        Ok(rows)
    }
}

fn read_rows(bytes: &[u8]) -> Result<Vec<&RawValue>> {
    ensure!(
        (2..=LIMIT).contains(&(bytes.len() as u64)),
        "交换数据为空或超过 8 MiB"
    );
    let data = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut de = serde_json::Deserializer::from_slice(data);
    let rows = de
        .deserialize_seq(Rows)
        .map_err(|_| anyhow::anyhow!("JSON 数组无效或超过 5 万条"))?;
    de.end()
        .map_err(|_| anyhow::anyhow!("JSON 数组后有多余内容"))?;
    Ok(rows)
}

/// 同一数据库的短期预览。调用方取消时直接丢弃，确认时按值传入 apply_exchange。
pub struct Preview {
    pub added: usize,
    pub conflicts: usize,
    pub skipped: usize,
    breakdown: Breakdown,
    // 反向整份替换时会消失的源行数，含重复键的多余行。存在无法识别的行时不允许估算。
    upload_removals: Option<usize>,
    history: bool,
    source: Source,
    session: Arc<()>,
    revision: Revision,
    changes: Vec<Change>,
    keywords: Option<keywords::Plan>,
    tags: Option<tags::Plan>,
    overlay_removals: Option<usize>,
    keep: Vec<(String, String)>,
}

impl Preview {
    /// 整表覆盖会移除的本地键数（联合覆盖含标签）。空来源、无法识别或重复键的数据不能覆盖。
    pub fn overlay_removals(&self) -> Option<usize> {
        let rows = self.overlay_removals?;
        let removed_tags = self
            .tags
            .as_ref()
            .filter(|p| !p.standalone && !p.groups.is_empty())
            .map_or(0, |p| p.removals);
        Some(rows + removed_tags)
    }

    /// 联合预览和独立标签预览都包含空标签。
    pub fn tag_count(&self) -> Option<usize> {
        self.tags.as_ref().map(|plan| plan.groups.len())
    }
}

enum Source {
    Snapshot,
    File { path: PathBuf, digest: [u8; 32] },
}

impl fmt::Debug for Preview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Preview")
            .field("added", &self.added)
            .field("conflicts", &self.conflicts)
            .field("skipped", &self.skipped)
            .finish_non_exhaustive()
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct Revision {
    local: u64,
    external: i64,
}

pub(crate) fn revision(db: &Connection) -> Result<Revision> {
    // data_version 只跟踪其他连接，total_changes 补上同连接内的写入。
    Ok(Revision {
        local: db.total_changes(),
        external: db.query_row("PRAGMA data_version", [], |row| row.get(0))?,
    })
}

#[derive(PartialEq, Eq)]
struct Fields {
    anchor: String,
    avatar: String,
    watched_at: Option<String>,
    added_at: Option<String>,
    tag: Option<String>,
}

struct Change {
    site: String,
    room_id: String,
    fields: Fields,
    old: Option<Fields>,
    missing_name: bool,
    missing_face: bool,
    merge: bool,
}

fn read_file(path: &Path) -> Result<Vec<u8>> {
    ensure!(
        fs::symlink_metadata(path)?.is_file(),
        "请选择普通 JSON 文件"
    );
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    ensure!((2..=LIMIT).contains(&size), "交换文件为空或超过 8 MiB");
    let mut data = Vec::with_capacity(size as usize);
    (&mut file).take(LIMIT + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 == size, "读取时交换文件已改变");
    Ok(data)
}

fn valid_time(value: &str) -> bool {
    if !(19..=35).contains(&value.len()) || !value.is_ascii() {
        return false;
    }
    // 旧客户端使用 yyyy-MM-dd HH:mm:ss.M，末尾大写 M 是月份。
    // 只校验日期、时间和尾缀，不给本地时间猜时区，不重新格式化原始文字。
    if DateTime::parse_from_rfc3339(value).is_ok_and(|t| t.year() > 0) {
        return true;
    }
    let (stamp, suffix) = value.split_at(19);
    if !suffix.is_empty()
        && !(suffix.starts_with('.')
            && suffix.len() <= 10
            && suffix.len() > 1
            && suffix[1..].bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    let format = match value.as_bytes()[10] {
        b' ' => "%Y-%m-%d %H:%M:%S",
        b'T' => "%Y-%m-%dT%H:%M:%S",
        _ => return false,
    };
    NaiveDateTime::parse_from_str(stamp, format)
        .is_ok_and(|t| t.year() > 0 && t.format(format).to_string() == stamp)
}

// Dart 无时区的 DateTime 字符串按本地时间理解。SQLite 只换算整秒，
// 避免不同记录在毫秒取整时丢失微秒精度。
fn moment(db: &Connection, value: &str) -> Result<(i64, u32)> {
    if let Ok(stamp) = DateTime::parse_from_rfc3339(value) {
        return Ok((stamp.timestamp(), stamp.timestamp_subsec_nanos()));
    }
    ensure!(valid_time(value), "历史时间无效");
    let seconds = db
        .prepare_cached("SELECT unixepoch(?, 'utc')")?
        .query_row([&value[..19]], |r| r.get(0))?;
    let nanos = match value.get(20..) {
        Some(digits) => digits.parse::<u32>()? * 10_u32.pow((9 - digits.len()) as u32),
        None => 0,
    };
    Ok((seconds, nanos))
}

fn field(value: &Value, limit: usize) -> Option<&str> {
    let s = if value.is_null() { "" } else { value.as_str()? };
    (s.len() <= limit && !s.chars().any(char::is_control)).then_some(s)
}

fn parse(item: &Value, history: bool) -> Option<Change> {
    let site = item["siteId"].as_str()?;
    let room_id = match &item["roomId"] {
        Value::String(s) => s.clone(),
        n => n.as_u64()?.to_string(),
    };
    validate(site, &room_id).ok()?;
    if !room_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return None;
    }
    if let Some(id) = item.get("id")
        && !id.is_null()
        && id.as_str()? != format!("{site}_{room_id}")
    {
        return None;
    }
    let watched_at = if history {
        let time = item["updateTime"].as_str()?;
        if !valid_time(time) {
            return None;
        }
        Some(time.to_owned())
    } else {
        // 历史记录误选为关注文件时不能静默加入关注。
        if item.get("updateTime").is_some() && item.get("addTime").is_none() {
            return None;
        }
        None
    };
    let added_at = if !history && !item["addTime"].is_null() {
        Some(
            item["addTime"]
                .as_str()
                .filter(|v| valid_time(v))?
                .to_owned(),
        )
    } else {
        None
    };
    let tag = if !history && !item["tag"].is_null() {
        Some(
            item["tag"]
                .as_str()
                .filter(|v| simple_live_exchange::valid_tag_name(v))?
                .to_owned(),
        )
    } else {
        None
    };
    let raw_name = &item["userName"];
    let name = field(raw_name, 512)?;
    let missing_name = raw_name.is_null() || name == MISSING_ROOM_TEXT;
    let raw_face = &item["face"];
    let avatar = photo(field(raw_face, 4096)?).filter(|_| !raw_face.is_null());
    Some(Change {
        site: site.to_owned(),
        room_id,
        fields: Fields {
            anchor: if missing_name {
                String::new()
            } else {
                name.to_owned()
            },
            avatar: avatar.unwrap_or_default().to_owned(),
            watched_at,
            added_at,
            tag,
        },
        old: None,
        missing_name,
        missing_face: avatar.is_none(),
        merge: true,
    })
}

fn current(db: &Connection, change: &Change) -> Result<Option<Fields>> {
    let sql = if change.fields.watched_at.is_some() {
        "SELECT anchor,avatar,watched_at,NULL,NULL FROM history WHERE site=? AND room_id=?"
    } else {
        "SELECT anchor,avatar,NULL,added_at,coalesce(m.tag,'全部') FROM favorites
         LEFT JOIN favorite_members m ON m.user_id=site||'_'||room_id
         WHERE site=? AND room_id=?"
    };
    Ok(db
        .prepare_cached(sql)?
        .query_row([&change.site, &change.room_id], |row| {
            Ok(Fields {
                anchor: row.get(0)?,
                avatar: row.get(1)?,
                watched_at: row.get(2)?,
                added_at: row.get(3)?,
                tag: row.get(4)?,
            })
        })
        .optional()?)
}

impl Store {
    /// 导出到新 JSON 文件。保留 Simple Live 的原始关注时间和标签。
    pub fn export_favorites(&self, path: &Path) -> Result<usize> {
        self.export_rows(path, false)
    }

    /// 导出到新 JSON 文件，updateTime 保留原始精度与时区信息。
    pub fn export_history(&self, path: &Path) -> Result<usize> {
        self.export_rows(path, true)
    }

    /// 供远程同步使用的 UTF-8 JSON 数组。history 为 true 时导出历史，否则导出关注。
    pub fn export_data(&self, history: bool) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        self.write_rows(&mut data, history)?;
        Ok(data)
    }

    fn export_rows(&self, path: &Path, history: bool) -> Result<usize> {
        ensure!(!path.try_exists()?, "目标文件已存在，请选择新文件");
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut tmp = NamedTempFile::new_in(parent)?;
        let count = self.write_rows(BufWriter::new(tmp.as_file_mut()), history)?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(path).map_err(|e| e.error)?;
        Ok(count)
    }

    fn write_rows(&self, mut output: impl Write, history: bool) -> Result<usize> {
        let sql = if history {
            "SELECT site,room_id,anchor,avatar,watched_at FROM history
             ORDER BY (imported_by IS NULL) DESC, watched_at DESC,seq DESC"
        } else {
            "SELECT site,room_id,anchor,avatar,added_at,coalesce(m.tag,'全部') FROM favorites f
             LEFT JOIN favorite_members m ON m.user_id=site||'_'||room_id ORDER BY f.seq DESC"
        };
        let mut stmt = self.db.prepare(sql)?;
        let mut rows = stmt.query([])?;
        let mut count = 0;
        let mut size = 2;
        output.write_all(b"[")?;
        while let Some(row) = rows.next()? {
            let site: String = row.get(0)?;
            let room: String = row.get(1)?;
            let anchor: String = row.get(2)?;
            let avatar: String = row.get(3)?;
            let time: String = row.get(4)?;
            let mut item = json!({
                "siteId": site, "id":format!("{site}_{room}"), "roomId":room,
                "userName":anchor, "face":export_photo(Some(&avatar))
            });
            item[if history { "updateTime" } else { "addTime" }] = time.into();
            if !history {
                item["tag"] = row.get::<_, String>(5)?.into();
            }
            ensure!(
                parse(&item, history).is_some(),
                "发现无法无损交换的房间标识、名称或时间"
            );
            let bytes = serde_json::to_vec(&item)?;
            size += bytes.len() as u64 + u64::from(count != 0);
            ensure!(count < MAX_ROWS && size <= LIMIT, "导出超过 5 万条或 8 MiB");
            if count != 0 {
                output.write_all(b",")?;
            }
            output.write_all(&bytes)?;
            count += 1;
        }
        output.write_all(b"]")?;
        output.flush()?;
        Ok(count)
    }

    /// 重复关注使用第一条有效记录，历史保留时间较新的记录。未知站点、坏时间、重复项和内容相同的记录均计入 skipped。
    pub fn preview_exchange(&self, path: &Path, history: bool) -> Result<Preview> {
        let data = read_file(path)?;
        let source = Source::File {
            path: path.to_path_buf(),
            digest: Sha256::digest(&data).into(),
        };
        self.preview_rows(&data, history, source)
    }

    /// 预览已接收的同步快照，history 为 true 时解析历史，否则解析关注。
    /// 仅保留解析后的变更，确认时不再读取来源，但仍校验本地数据库版本。
    pub fn preview_data(&self, data: &[u8], history: bool) -> Result<Preview> {
        self.preview_rows(data, history, Source::Snapshot)
    }

    fn preview_rows(&self, data: &[u8], history: bool, source: Source) -> Result<Preview> {
        let items = read_rows(data)?;
        let tx = self.db.unchecked_transaction()?;
        let mut preview = Preview {
            added: 0,
            conflicts: 0,
            skipped: items.len(),
            breakdown: Breakdown::default(),
            upload_removals: Some(items.len()),
            history,
            source,
            session: self.session.clone(),
            revision: revision(&tx)?,
            changes: Vec::new(),
            keywords: None,
            tags: None,
            keep: Vec::new(),
            overlay_removals: None,
        };
        let mut indices = HashMap::new();
        let mut unique: Vec<Change> = Vec::new();
        let mut complete = !items.is_empty();
        for (index, raw) in items.into_iter().enumerate() {
            let Some((change, strict)) = preview.breakdown.decode(index + 1, raw, history) else {
                preview.upload_removals = None;
                complete = false;
                continue;
            };
            // 早期 UWP 文件允许缺字段。经过别名、链接转换的记录也只能合并。
            complete &= strict;
            let key = (change.site.clone(), change.room_id.clone());
            if let Some(&index) = indices.get(&key) {
                preview.breakdown.duplicates += 1;
                complete = false;
                let previous: &mut Change = &mut unique[index];
                if let (Some(new), Some(old)) =
                    (&change.fields.watched_at, &previous.fields.watched_at)
                    && moment(&tx, new)? > moment(&tx, old)?
                {
                    *previous = change;
                }
            } else {
                indices.insert(key, unique.len());
                unique.push(change);
            }
        }
        let mut matched = 0;
        for mut change in unique {
            change.old = current(&tx, &change)?;
            if let Some(old) = &change.old {
                matched += 1;
                if let Some(removed) = &mut preview.upload_removals {
                    *removed -= 1;
                }
                // 旧文件和仅有链接的来源可能省略展示字段。显式提供的空字符串仍可清空原值。
                if change.missing_name {
                    change.fields.anchor.clone_from(&old.anchor);
                }
                if change.missing_face {
                    change.fields.avatar.clone_from(&old.avatar);
                }
                preview.breakdown.note_local_comparison(old, &change.fields);
                // 旧 UWP 关注文件没有标签。更新昵称时不要连带清空本地分组。
                if change.fields.tag.is_none() {
                    change.fields.tag.clone_from(&old.tag);
                }
                if change.fields.added_at.is_none() {
                    change.fields.added_at.clone_from(&old.added_at);
                }
            }
            match &change.old {
                Some(old) if old == &change.fields => {
                    preview.breakdown.unchanged += 1;
                    continue;
                }
                Some(old) => {
                    preview.conflicts += 1;
                    change.merge = preview::updates(&tx, old, &change.fields)?;
                }
                None => preview.added += 1,
            }
            preview.skipped -= 1;
            preview.changes.push(change);
        }
        if preview.normalized() > 0 {
            preview.upload_removals = None;
        }
        if complete {
            let table = if history { "history" } else { "favorites" };
            let count: usize =
                tx.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
            preview.overlay_removals = Some(count - matched);
            if count > matched {
                preview.keep = indices.into_keys().collect();
            }
        }
        tx.commit()?;
        Ok(preview)
    }
}

pub(crate) fn migrate(db: &Connection) -> Result<()> {
    // 旧版没有保存关注时间，只在升级时补一次。升级写入不应使上一次撤销失效。
    if !db.column_exists(None, "favorites", "added_at")? {
        db.execute_batch(
            "DROP TRIGGER IF EXISTS exchange_favorites_UPDATE;
             ALTER TABLE favorites ADD COLUMN added_at TEXT NOT NULL DEFAULT '';
             UPDATE favorites SET added_at=strftime('%Y-%m-%dT%H:%M:%fZ','now');",
        )?;
        if db.table_exists(None, "exchange_undo")? {
            ensure_log(db)?;
        }
    }
    db.execute_batch(include_str!("favorite_tags.sql"))?;
    Ok(())
}

// 兼容已有 v1 库。仅第一次确认导入才在同一事务内建立撤销表。
// 后续删除、重新插入或修改会使同一键的撤销记录失效，包括删除后重新关注同一房间。
fn ensure_log(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS exchange_undo (
            history INTEGER NOT NULL, site TEXT NOT NULL, room_id TEXT NOT NULL,
            added INTEGER NOT NULL, anchor TEXT, avatar TEXT, watched_at TEXT, imported_by INTEGER,
            added_at TEXT, seq INTEGER, title TEXT, cover TEXT,
            PRIMARY KEY(history,site,room_id)
        ) STRICT, WITHOUT ROWID;",
    )?;
    if !db.column_exists(None, "exchange_undo", "added_at")? {
        db.execute_batch(
            "ALTER TABLE exchange_undo ADD COLUMN added_at TEXT;
             ALTER TABLE exchange_undo ADD COLUMN seq INTEGER;
             ALTER TABLE exchange_undo ADD COLUMN title TEXT;
             ALTER TABLE exchange_undo ADD COLUMN cover TEXT;",
        )?;
    }
    for (table, history) in [("favorites", 0), ("history", 1)] {
        for (event, row) in [("INSERT", "NEW"), ("UPDATE", "OLD"), ("DELETE", "OLD")] {
            let clause = if table == "favorites" && event == "UPDATE" {
                "UPDATE OF site, room_id, anchor, avatar, added_at, title, cover"
            } else {
                event
            };
            db.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS exchange_{table}_{event} AFTER {clause} ON {table}
                 BEGIN DELETE FROM exchange_undo
                 WHERE history={history} AND site={row}.site AND room_id={row}.room_id; END;"
            ))?;
        }
    }
    Ok(())
}

pub(crate) fn reset_log(db: &Connection) -> Result<()> {
    ensure_log(db)?;
    keywords::ensure_log(db)?;
    db.execute("DELETE FROM exchange_undo", [])?;
    db.execute("DELETE FROM keyword_undo", [])?;
    if db.table_exists(None, "sync_meta_undo")? {
        db.execute("DELETE FROM sync_meta_undo", [])?;
    }
    tags::clear_log(db)
}

fn apply_change(db: &Connection, change: &Change, history: bool) -> Result<()> {
    let values = &change.fields;
    let key = [&change.site, &change.room_id];
    let old_batch: Option<i64> = if history && change.old.is_some() {
        db.prepare_cached("SELECT imported_by FROM history WHERE site=? AND room_id=?")?
            .query_row(key, |r| r.get(0))?
    } else {
        None
    };
    if history {
        db.prepare_cached(
            "INSERT INTO history(site,room_id,title,anchor,avatar,cover,watched_at)
             VALUES(?,?,'',?,?,'',?)
             ON CONFLICT(site,room_id) DO UPDATE SET anchor=excluded.anchor,avatar=excluded.avatar,
                imported_by=CASE WHEN watched_at=excluded.watched_at THEN imported_by ELSE NULL END,
                watched_at=excluded.watched_at",
        )?
        .execute(params![
            change.site,
            change.room_id,
            values.anchor,
            values.avatar,
            values.watched_at
        ])?;
    } else {
        db.prepare_cached(
            "INSERT INTO favorites(site,room_id,title,anchor,avatar,cover,added_at)
             VALUES(?,?,'',?,?,'',coalesce(?,''))
             ON CONFLICT(site,room_id) DO UPDATE SET anchor=excluded.anchor,avatar=excluded.avatar,added_at=excluded.added_at",
        )?
        .execute(params![
            change.site,
            change.room_id,
            values.anchor,
            values.avatar,
            values.added_at
        ])?;
        if let Some(tag) = &values.tag {
            tags::assign(db, &format!("{}_{}", change.site, change.room_id), tag)?;
        }
    }
    let old = change.old.as_ref();
    db.prepare_cached(
        "INSERT INTO exchange_undo(history,site,room_id,added,anchor,avatar,watched_at,imported_by,added_at)
         VALUES(?,?,?,?,?,?,?,?,?)",
    )?
    .execute(params![
        history,
        change.site,
        change.room_id,
        old.is_none(),
        old.map(|v| &v.anchor),
        old.map(|v| &v.avatar),
        old.and_then(|v| v.watched_at.as_deref()),
        old_batch,
        old.and_then(|v| v.added_at.as_deref()),
    ])?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Policy {
    Add,
    ReplaceConflicts,
    Merge,
    Overlay,
}

// 先写新增，再移除旧行，避免新关注复用刚删除的 seq。快照在删除后加入撤销表，
// 否则常规的删除触发器会立即使其失效。
fn remove_absent(db: &Connection, preview: &Preview) -> Result<usize> {
    if preview.keep.is_empty() {
        return Ok(0);
    }
    let (table, extra) = if preview.history {
        ("history", "watched_at, imported_by, NULL")
    } else {
        ("favorites", "NULL, NULL, added_at")
    };
    db.execute_batch("CREATE TEMP TABLE exchange_keep(site TEXT, room_id TEXT, PRIMARY KEY(site,room_id)) WITHOUT ROWID;")?;
    {
        let mut insert = db.prepare("INSERT INTO exchange_keep VALUES(?,?)")?;
        for (site, room) in &preview.keep {
            insert.execute([site, room])?;
        }
    }
    db.execute_batch(&format!(
        "CREATE TEMP TABLE exchange_removed AS
         SELECT * FROM {table} WHERE (site,room_id) NOT IN (SELECT site,room_id FROM exchange_keep);
         DELETE FROM {table} WHERE seq IN (SELECT seq FROM exchange_removed);"
    ))?;
    let removed = db.execute(&format!(
        "INSERT INTO exchange_undo(history,site,room_id,added,anchor,avatar,watched_at,imported_by,added_at,seq,title,cover)
         SELECT ?,site,room_id,0,anchor,avatar,{extra},seq,title,cover FROM exchange_removed"
    ),[preview.history])?;
    ensure!(
        Some(removed) == preview.overlay_removals,
        "覆盖数量已改变，请重新预览"
    );
    db.execute_batch("DROP TABLE exchange_removed; DROP TABLE exchange_keep;")?;
    Ok(removed)
}

impl Store {
    /// 仅更新预览中的键。replace 为 false 时保留已存在的条目。
    /// 已确认的空批次也会结束前一次撤销资格，避免误撤销其他导入。
    pub fn apply_exchange(&mut self, preview: Preview, replace: bool) -> Result<usize> {
        self.apply_plan(
            preview,
            if replace {
                Policy::ReplaceConflicts
            } else {
                Policy::Add
            },
        )
    }

    /// Flutter 的合并保留未涉及的键和较新的本地历史。整表覆盖必须有完整、非空的来源。
    pub fn apply_sync(&mut self, preview: Preview, overlay: bool) -> Result<usize> {
        self.apply_plan(
            preview,
            if overlay {
                Policy::Overlay
            } else {
                Policy::Merge
            },
        )
    }

    fn apply_plan(&mut self, mut preview: Preview, policy: Policy) -> Result<usize> {
        let overlay = policy == Policy::Overlay;
        ensure!(
            !overlay || preview.overlay_removals().is_some(),
            "来源不完整或为空，不能覆盖"
        );
        ensure!(
            Arc::ptr_eq(&self.session, &preview.session),
            "预览与当前数据库不匹配"
        );
        if let Source::File { path, digest } = &preview.source {
            let current: [u8; 32] = Sha256::digest(read_file(path)?).into();
            ensure!(*digest == current, "源文件已改变，请重新预览");
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            revision(&tx)? == preview.revision,
            "数据库已改变，请重新预览"
        );
        // 同步确认仍须校验来源和快照，但没有实际变更时不消耗上次撤销记录。
        // 桌面 apply_exchange 的空确认沿用原有批次语义。
        if (policy == Policy::Merge && !preview.has_merge_changes())
            || (overlay && !preview.has_overlay_changes())
        {
            tx.commit()?;
            return Ok(0);
        }
        reset_log(&tx)?;
        if let Some(plan) = preview.keywords {
            let written =
                keywords::apply(&tx, plan, overlay || policy == Policy::ReplaceConflicts)?;
            tx.commit()?;
            return Ok(written);
        }
        if !preview.history {
            tags::snapshot(&tx)?;
            if policy == Policy::Add
                && let Some(plan) = &preview.tags
            {
                plan.add_missing_groups(&tx)?;
            }
        }
        let mut written = 0;
        // 导出顺序最新在前，反向插入以保留关注列表和相同时间历史的显示顺序。
        for change in preview.changes.iter_mut().rev() {
            ensure!(
                current(&tx, change)? == change.old,
                "记录已改变，请重新预览"
            );
            if let Some(old) = &change.old {
                if policy == Policy::Add || (policy == Policy::Merge && !change.merge) {
                    continue;
                }
                if policy == Policy::Merge {
                    change.fields.added_at.clone_from(&old.added_at);
                }
            }
            apply_change(&tx, change, preview.history)?;
            written += 1;
        }
        if overlay {
            written += remove_absent(&tx, &preview)?;
        }
        if !preview.history {
            let tags = tags::apply(&tx, preview.tags, policy)?;
            written += tags;
        }
        tx.commit()?;
        Ok(written)
    }

    /// 回退最近一次确认的交换或双向同步。未参与交换、随后编辑、删除或重新添加的记录保持不变。
    pub fn undo_exchange(&mut self) -> Result<usize> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let has_suppress = tx.table_exists(None, "sync_suppress")?;
        if has_suppress {
            crate::sync_state::set_suppressed(&tx, true)?;
        }
        let result: Result<usize> = (|| {
            let present: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema
                 WHERE type='table' AND name='exchange_undo')",
                [],
                |r| r.get(0),
            )?;
            if !present {
                return Ok(0);
            }
            keywords::ensure_log(&tx)?;
            // 旧 TV 一次确认可同时包含两张房间表和词表，三者必须在同一事务中撤销。
            let restored_words = keywords::undo(&tx)?.unwrap_or(0);
            let groups = tags::start_undo(&tx)?;
            let expected: usize =
                tx.query_row("SELECT count(*) FROM exchange_undo", [], |r| r.get(0))?;
            let mut restored = 0;
            for (table, history) in [("favorites", 0), ("history", 1)] {
                restored += tx.execute(
                    &format!(
                        "DELETE FROM {table} WHERE (site,room_id) IN
                     (SELECT site,room_id FROM exchange_undo WHERE history={history} AND added=1)"
                    ),
                    [],
                )?;
                let time = if history == 1 {
                    ", watched_at=u.watched_at, imported_by=u.imported_by"
                } else {
                    ", added_at=coalesce(u.added_at,target.added_at)"
                };
                restored += tx.execute(
                    &format!(
                        "UPDATE {table} AS target SET anchor=u.anchor,avatar=u.avatar{time}
                     FROM exchange_undo AS u WHERE u.history={history} AND u.added=0 AND u.seq IS NULL
                     AND target.site=u.site AND target.room_id=u.room_id"
                    ),
                    [],
                )?;
                // 后续手动新增记录可能占用 seq，优先原位恢复，其余由 SQLite 分配新序号。
                let extra = if history == 1 {
                    "watched_at,imported_by"
                } else {
                    "added_at"
                };
                let available = format!("AND NOT EXISTS(SELECT 1 FROM {table} WHERE seq=u.seq)");
                for (seq, filter) in [("u.seq", available.as_str()), ("NULL", "")] {
                    restored += tx.execute(
                        &format!("INSERT INTO {table}(seq,site,room_id,title,anchor,avatar,cover,{extra})
                            SELECT {seq},site,room_id,title,anchor,avatar,cover,{extra} FROM exchange_undo u
                            WHERE u.history={history} AND u.seq IS NOT NULL {filter} ORDER BY u.seq"),
                        [],
                    )?;
                }
            }
            ensure!(restored == expected, "撤销数据已改变，未写入");
            tx.execute("DELETE FROM exchange_undo", [])?;
            if let Some(tag_changes) = groups {
                tags::undo(&tx)?;
                restored += tag_changes;
            }
            if tx.table_exists(None, "sync_meta_undo")? {
                crate::sync_state::restore_meta_undo(&tx)?;
            }
            Ok(restored + restored_words)
        })();
        if has_suppress {
            let _ = crate::sync_state::set_suppressed(&tx, false);
        }
        let total = result?;
        tx.commit()?;
        Ok(total)
    }
}
