//! 屏蔽词是用户偏好中的一个字段。导入、撤销都只修改词表，绝不导出整行设置。
use super::*;
use simple_live_exchange::{MAX_KEYWORDS, decode_keywords, valid_keyword};

pub const PREFERENCES: &str = "player.preferences.v1";
pub const PREFERENCE_BYTES: usize = 64 * 1024;

pub(super) struct Plan {
    pub(super) local: Vec<String>,
    pub(super) incoming: Vec<String>,
}

pub(crate) fn local(db: &Connection) -> Result<Vec<String>> {
    Ok(read_keywords(&settings(db)?))
}

pub(crate) fn save_with_undo(db: &Connection, before: &[String], next: &[String]) -> Result<()> {
    let prefs = settings(db)?;
    save(db, prefs, next)?;
    db.execute(
        "INSERT OR REPLACE INTO keyword_undo VALUES(1,?,?)",
        params![serde_json::to_string(before)?, serde_json::to_string(next)?],
    )?;
    Ok(())
}

pub fn read_keywords(settings: &Value) -> Vec<String> {
    let entries = settings["keywords"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(&settings["keyword"]));
    let mut result = Vec::new();
    for word in entries
        .iter()
        .filter_map(Value::as_str)
        .filter(|w| valid_keyword(w))
    {
        let word = word.trim();
        if !result.iter().any(|w| w == word) {
            result.push(word.to_owned());
            if result.len() == MAX_KEYWORDS {
                break;
            }
        }
    }
    result
}

fn raw_settings(db: &Connection) -> Result<Option<String>> {
    let raw: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE key=?",
            [PREFERENCES],
            |row| row.get(0),
        )
        .optional()?;
    Ok(raw)
}

fn settings(db: &Connection) -> Result<Value> {
    let Some(raw) = raw_settings(db)? else {
        return Ok(json!({}));
    };
    ensure!(raw.len() <= PREFERENCE_BYTES, "本地播放设置过大");
    let value: Value =
        serde_json::from_str(&raw).map_err(|_| anyhow::anyhow!("本地播放设置损坏"))?;
    ensure!(value.is_object(), "本地播放设置损坏");
    // 导入时不能悄悄截断别人写入的词表。兼容旧版单个关键词。
    if let Some(words) = value.get("keywords") {
        ensure!(
            decode_keywords(&serde_json::to_vec(words)?).is_some(),
            "本地词表无效"
        );
    } else if let Some(legacy) = value.get("keyword").filter(|s| !s.is_null()) {
        ensure!(
            legacy
                .as_str()
                .is_some_and(|s| s.trim().is_empty() || valid_keyword(s)),
            "本地词表无效"
        );
    }
    Ok(value)
}

pub(crate) fn set_words(value: &mut Value, words: &[String]) {
    value["keywords"] = json!(words);
    value["keyword"] = json!(words.first());
}

fn save(db: &Connection, mut value: Value, words: &[String]) -> Result<()> {
    let before = read_keywords(&value);
    set_words(&mut value, words);
    let bytes = serde_json::to_string(&value)?;
    ensure!(bytes.len() <= PREFERENCE_BYTES, "合并后的播放设置过大");
    db.execute("INSERT INTO settings(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
               params![PREFERENCES, bytes])?;
    crate::sync_state::record_keyword_diff(db, &before, words)?;
    Ok(())
}

impl Store {
    /// 仅供本地编辑器明确删除最后一个词。导入和同步仍须通过非空覆盖检查。
    pub fn clear_keywords(&mut self, expected: &[String]) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let prefs = settings(&tx)?;
        ensure!(read_keywords(&prefs) == expected, "本地词表已更改");
        if !expected.is_empty() {
            reset_log(&tx)?;
            save_with_undo_prefs(&tx, prefs, expected, &[])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// 对照同一版本的本地列表生成上传副本和将被移除的远端行数。None 表示不能完整核对。
    pub fn export_for_preview(&self, preview: &Preview) -> Result<(Vec<u8>, Option<usize>)> {
        ensure!(
            Arc::ptr_eq(&self.session, &preview.session),
            "预览来自另一数据库连接"
        );
        let list = if preview.keywords.is_some() {
            List::Keywords
        } else if preview.history {
            List::History
        } else {
            List::Favorites
        };
        let bytes = if preview.tags.as_ref().is_some_and(|p| p.standalone) {
            self.export_tags()?
        } else {
            self.export_list(list)?
        };
        ensure!(revision(&self.db)? == preview.revision, "本地列表已更改");
        Ok((bytes, preview.upload_removals))
    }

    pub fn export_list(&self, list: List) -> Result<Vec<u8>> {
        match list {
            List::Keywords => Ok(serde_json::to_vec(&read_keywords(&settings(&self.db)?))?),
            _ => self.export_data(list == List::History),
        }
    }

    pub fn export_list_file(&self, path: &Path, list: List) -> Result<usize> {
        if list != List::Keywords {
            return self.export_rows(path, list == List::History);
        }
        let words = read_keywords(&settings(&self.db)?);
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut tmp = NamedTempFile::new_in(parent)?;
        serde_json::to_writer(tmp.as_file_mut(), &words)?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(path).map_err(|error| error.error)?;
        Ok(words.len())
    }

    pub fn preview_list_file(&self, path: &Path, list: List) -> Result<Preview> {
        if list != List::Keywords {
            return self.preview_exchange(path, list == List::History);
        }
        let data = read_file(path)?;
        let mut preview = self.preview_list(&data, list)?;
        preview.source = Source::File {
            path: path.to_owned(),
            digest: Sha256::digest(data).into(),
        };
        Ok(preview)
    }

    pub fn preview_list(&self, data: &[u8], list: List) -> Result<Preview> {
        if list != List::Keywords {
            return self.preview_data(data, list == List::History);
        }
        let parsed = decode_keywords(data)
            .ok_or_else(|| anyhow::anyhow!("要求不超过 {MAX_KEYWORDS} 个有效屏蔽词"))?;
        let tx = self.db.unchecked_transaction()?;
        let local = local(&tx)?;
        let incoming = parsed.words;
        let added = incoming.iter().filter(|w| !local.contains(w)).count();
        let conflicts = local.iter().filter(|w| !incoming.contains(w)).count();
        let preview = Preview {
            added,
            conflicts,
            skipped: parsed.duplicates + incoming.len() - added,
            breakdown: Breakdown {
                duplicates: parsed.duplicates,
                unchanged: incoming.len() - added,
                ..Breakdown::default()
            },
            upload_removals: Some(parsed.duplicates + added),
            history: false,
            source: Source::Snapshot,
            session: self.session.clone(),
            revision: revision(&tx)?,
            changes: vec![],
            keep: vec![],
            tags: None,
            overlay_removals: (!incoming.is_empty()).then_some(conflicts),
            keywords: Some(Plan { local, incoming }),
        };
        tx.commit()?;
        Ok(preview)
    }
}

impl Preview {
    /// None 表示普通房间列表。Some 内为本地和传入词数，词本身仅用于用户选择的预览。
    pub fn keyword_lists(&self) -> Option<(&[String], &[String])> {
        self.keywords
            .as_ref()
            .map(|plan| (plan.local.as_slice(), plan.incoming.as_slice()))
    }

    pub fn can_merge(&self) -> bool {
        self.keywords
            .as_ref()
            .is_none_or(|p| p.local.len() + self.added <= MAX_KEYWORDS)
    }
}

pub(super) fn ensure_log(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS keyword_undo(
            singleton INTEGER PRIMARY KEY CHECK(singleton = 1), before TEXT NOT NULL, applied TEXT NOT NULL
         ) STRICT;
         CREATE TRIGGER IF NOT EXISTS keyword_change AFTER UPDATE OF value ON settings
         WHEN OLD.key='player.preferences.v1'
         BEGIN
            DELETE FROM keyword_undo WHERE CASE
              WHEN json_valid(NEW.value) THEN json_extract(NEW.value,'$.keywords') IS NOT applied
              ELSE 1 END;
         END;
         CREATE TRIGGER IF NOT EXISTS keyword_removed AFTER DELETE ON settings
         WHEN OLD.key='player.preferences.v1'
         BEGIN DELETE FROM keyword_undo; END;"
    )?;
    Ok(())
}

pub(super) fn apply(db: &Connection, plan: Plan, replace: bool) -> Result<usize> {
    let prefs = settings(db)?;
    ensure!(read_keywords(&prefs) == plan.local, "本地词表已更改");
    let mut next = plan.local.clone();
    if replace {
        ensure!(!plan.incoming.is_empty(), "不接受空词表覆盖");
        next = plan.incoming;
    } else {
        next.extend(
            plan.incoming
                .into_iter()
                .filter(|w| !plan.local.contains(w)),
        );
    }
    ensure!(next.len() <= MAX_KEYWORDS, "合并超过屏蔽词上限");
    let changes = next.iter().filter(|w| !plan.local.contains(w)).count()
        + plan.local.iter().filter(|w| !next.contains(w)).count();
    if changes != 0 {
        save_with_undo_prefs(db, prefs, &plan.local, &next)?;
    }
    Ok(changes)
}

fn save_with_undo_prefs(
    db: &Connection,
    prefs: Value,
    before: &[String],
    next: &[String],
) -> Result<()> {
    save(db, prefs, next)?;
    db.execute(
        "INSERT INTO keyword_undo VALUES(1,?,?)",
        params![serde_json::to_string(before)?, serde_json::to_string(next)?],
    )?;
    Ok(())
}

pub(super) fn undo(db: &Connection) -> Result<Option<usize>> {
    let pair: Option<(String, String)> = db
        .query_row(
            "SELECT before,applied FROM keyword_undo WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((before, applied)) = pair else {
        return Ok(None);
    };
    let prefs = settings(db)?;
    let current = read_keywords(&prefs);
    ensure!(
        serde_json::to_string(&current)? == applied,
        "导入后词表已更改"
    );
    let before = decode_keywords(before.as_bytes())
        .ok_or_else(|| anyhow::anyhow!("撤销记录损坏"))?
        .words;
    let restored = before.iter().filter(|w| !current.contains(w)).count()
        + current.iter().filter(|w| !before.contains(w)).count();
    save(db, prefs, &before)?;
    db.execute("DELETE FROM keyword_undo", [])?;
    Ok(Some(restored))
}
