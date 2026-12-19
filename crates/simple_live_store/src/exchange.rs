//! Simple Live / UWP 关注和历史 JSON。网络、账户和原数据库均不参与交换。
use crate::{List, Store, validate};
mod keywords;
use anyhow::{Result, ensure};
use chrono::{DateTime, Datelike, NaiveDateTime};
pub(crate) use keywords::set_words;
pub use keywords::{PREFERENCE_BYTES, PREFERENCES, read_keywords};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::de::{Deserializer, SeqAccess, Visitor};
use serde_json::{Value, json, value::RawValue};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fmt,
    fs::{self, File},
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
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
    // 反向整份替换时会消失的源行数，含重复键的多余行。存在无法识别的行时不允许估算。
    upload_removals: Option<usize>,
    history: bool,
    source: Source,
    session: Arc<()>,
    revision: Revision,
    changes: Vec<Change>,
    keywords: Option<keywords::Plan>,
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
}

struct Change {
    site: String,
    room_id: String,
    fields: Fields,
    old: Option<Fields>,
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

fn photo(raw: &str) -> &str {
    // 交换头像路径即可，不落盘查询串、片段或 HTTP 身份信息。
    let value = raw.split(['?', '#']).next().unwrap_or_default();
    let authority = value
        .split_once("://")
        .map_or_else(|| value.trim_start_matches('/'), |(_, tail)| tail)
        .split('/')
        .next()
        .unwrap_or_default();
    if authority.contains('@') || value.len() > 2048 || value.chars().any(char::is_control) {
        return "";
    }
    value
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
    Some(Change {
        site: site.to_owned(),
        room_id,
        fields: Fields {
            anchor: field(&item["userName"], 512)?.to_owned(),
            avatar: photo(field(&item["face"], 4096)?).to_owned(),
            watched_at,
        },
        old: None,
    })
}

fn current(db: &Connection, change: &Change) -> Result<Option<Fields>> {
    let sql = if change.fields.watched_at.is_some() {
        "SELECT anchor,avatar,watched_at FROM history WHERE site=? AND room_id=?"
    } else {
        "SELECT anchor,avatar,NULL FROM favorites WHERE site=? AND room_id=?"
    };
    Ok(db
        .prepare_cached(sql)?
        .query_row([&change.site, &change.room_id], |row| {
            Ok(Fields {
                anchor: row.get(0)?,
                avatar: row.get(1)?,
                watched_at: row.get(2)?,
            })
        })
        .optional()?)
}

impl Store {
    /// 导出到新 JSON 文件。使用与 UWP 相同的字段，addTime 为导出时的本地时间。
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
            "SELECT site,room_id,anchor,avatar,
             strftime('%Y-%m-%d %H:%M:%S','now','localtime') || '.' ||
             CAST(strftime('%m','now','localtime') AS INTEGER) FROM favorites ORDER BY seq DESC"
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
                "userName":anchor, "face":photo(&avatar)
            });
            item[if history { "updateTime" } else { "addTime" }] = time.into();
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

    /// 同文件的重复键使用第一条有效记录。未知站点、坏时间、重复项和内容相同的记录均计入 skipped。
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
            upload_removals: Some(items.len()),
            history,
            source,
            session: self.session.clone(),
            revision: revision(&tx)?,
            changes: Vec::new(),
            keywords: None,
        };
        let mut seen = HashSet::new();
        for raw in items {
            let change = (raw.get().len() <= MAX_ROW_BYTES)
                .then(|| serde_json::from_str::<Value>(raw.get()).ok())
                .flatten()
                .and_then(|item| parse(&item, history));
            let Some(mut change) = change else {
                preview.upload_removals = None;
                continue;
            };
            if !seen.insert((change.site.clone(), change.room_id.clone())) {
                continue;
            }
            change.old = current(&tx, &change)?;
            if change.old.is_some()
                && let Some(removed) = &mut preview.upload_removals
            {
                *removed -= 1;
            }
            match &change.old {
                Some(old) if old == &change.fields => continue,
                Some(_) => preview.conflicts += 1,
                None => preview.added += 1,
            }
            preview.skipped -= 1;
            preview.changes.push(change);
        }
        tx.commit()?;
        Ok(preview)
    }
}

// 兼容已有 v1 库。仅第一次确认导入才在同一事务内建立撤销表。
// 后续删除、重新插入或修改会使同一键的撤销记录失效，包括删除后重新关注同一房间。
fn ensure_log(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS exchange_undo (
            history INTEGER NOT NULL, site TEXT NOT NULL, room_id TEXT NOT NULL,
            added INTEGER NOT NULL, anchor TEXT, avatar TEXT, watched_at TEXT, imported_by INTEGER,
            PRIMARY KEY(history,site,room_id)
        ) STRICT, WITHOUT ROWID;",
    )?;
    for (table, history) in [("favorites", 0), ("history", 1)] {
        for (event, row) in [("INSERT", "NEW"), ("UPDATE", "OLD"), ("DELETE", "OLD")] {
            db.execute_batch(&format!(
                "CREATE TRIGGER IF NOT EXISTS exchange_{table}_{event} AFTER {event} ON {table}
                 BEGIN DELETE FROM exchange_undo
                 WHERE history={history} AND site={row}.site AND room_id={row}.room_id; END;"
            ))?;
        }
    }
    Ok(())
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
            "INSERT INTO favorites(site,room_id,title,anchor,avatar,cover)
             VALUES(?,?,'',?,?,'')
             ON CONFLICT(site,room_id) DO UPDATE SET anchor=excluded.anchor,avatar=excluded.avatar",
        )?
        .execute(params![
            change.site,
            change.room_id,
            values.anchor,
            values.avatar
        ])?;
    }
    let old = change.old.as_ref();
    db.prepare_cached(
        "INSERT INTO exchange_undo(history,site,room_id,added,anchor,avatar,watched_at,imported_by)
         VALUES(?,?,?,?,?,?,?,?)",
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
    ])?;
    Ok(())
}

impl Store {
    /// 仅更新预览中的键。replace 为 false 时保留已存在的条目。
    /// 已确认的空批次也会结束前一次撤销资格，避免误撤销其他导入。
    pub fn apply_exchange(&mut self, preview: Preview, replace: bool) -> Result<usize> {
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
        ensure_log(&tx)?;
        keywords::ensure_log(&tx)?;
        tx.execute("DELETE FROM exchange_undo", [])?;
        tx.execute("DELETE FROM keyword_undo", [])?;
        if let Some(plan) = preview.keywords {
            let written = keywords::apply(&tx, plan, replace)?;
            tx.commit()?;
            return Ok(written);
        }
        let mut written = 0;
        // 导出顺序最新在前，反向插入以保留关注列表和相同时间历史的显示顺序。
        for change in preview.changes.iter().rev() {
            ensure!(
                current(&tx, change)? == change.old,
                "记录已改变，请重新预览"
            );
            if change.old.is_some() && !replace {
                continue;
            }
            apply_change(&tx, change, preview.history)?;
            written += 1;
        }
        tx.commit()?;
        Ok(written)
    }

    /// 回退最近一次确认的交换。未参与交换、随后编辑、删除或重新添加的记录保持不变。
    pub fn undo_exchange(&mut self) -> Result<usize> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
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
        if let Some(restored) = keywords::undo(&tx)? {
            tx.commit()?;
            return Ok(restored);
        }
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
                ""
            };
            restored += tx.execute(
                &format!(
                    "UPDATE {table} AS target SET anchor=u.anchor,avatar=u.avatar{time}
                 FROM exchange_undo AS u WHERE u.history={history} AND u.added=0
                 AND target.site=u.site AND target.room_id=u.room_id"
                ),
                [],
            )?;
        }
        ensure!(restored == expected, "撤销数据已改变，未写入");
        tx.execute("DELETE FROM exchange_undo", [])?;
        tx.commit()?;
        Ok(restored)
    }
}
