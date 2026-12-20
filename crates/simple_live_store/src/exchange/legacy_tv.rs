//! 旧 Flutter TV 私有目录的只读快照。确认只接受原连接生成的一次性计划。
use super::*;
use chrono::SecondsFormat;
use simple_live_exchange::{MAX_KEYWORDS, valid_keyword};

mod hive;
#[cfg(test)]
mod tests;

#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
pub struct LegacyTvCounts {
    pub favorites: usize,
    pub history: usize,
    pub updated_history: usize,
    pub keywords: usize,
    pub skipped: usize,
    pub conflicts: usize,
    pub unsupported: usize,
}

impl LegacyTvCounts {
    fn changes(self) -> usize {
        self.favorites + self.history + self.updated_history + self.keywords
    }
}

pub struct LegacyTvPreview {
    directory: PathBuf,
    files: hive::Fingerprints,
    session: Arc<()>,
    revision: Revision,
    changes: Vec<Change>,
    words: Option<keywords::Plan>,
    counts: LegacyTvCounts,
}

impl LegacyTvPreview {
    pub fn counts(&self) -> LegacyTvCounts {
        self.counts
    }

    fn rooms(&mut self, db: &Connection, bytes: &[u8], history: bool) -> Result<()> {
        for record in hive::rooms(bytes, history)? {
            // 与列表交换共用房间校验、头像脱敏和键规范。磁盘键已与模型中的 id 核对。
            let mut item = json!({
                "siteId": record.site, "roomId": record.room,
                "userName": record.anchor, "face": record.avatar,
            });
            item[if history { "updateTime" } else { "addTime" }] = record
                .stamp
                .to_rfc3339_opts(SecondsFormat::Millis, true)
                .into();
            let Some(mut change) = parse(&item, history) else {
                self.counts.unsupported += 1;
                continue;
            };
            change.old = current(db, &change)?;
            if let Some(old) = &change.old {
                change.fields.tag.clone_from(&old.tag);
                if *old == change.fields {
                    self.counts.skipped += 1;
                    continue;
                }
                self.counts.conflicts += 1;
                let Some(time) = &old.watched_at else {
                    // 同键关注的名称、头像、时间和分组一律不动。
                    self.counts.skipped += 1;
                    continue;
                };
                let Ok(before) = DateTime::parse_from_rfc3339(time) else {
                    // 本地旧时间没有明确时区，无法断定先后。
                    self.counts.unsupported += 1;
                    continue;
                };
                if record.stamp <= before {
                    self.counts.skipped += 1;
                    continue;
                }
                // 仅更新更晚的观看时间，保留本地房间资料。
                change.fields.anchor.clone_from(&old.anchor);
                change.fields.avatar.clone_from(&old.avatar);
                self.counts.updated_history += 1;
            } else if history {
                self.counts.history += 1;
            } else {
                self.counts.favorites += 1;
            }
            self.changes.push(change);
        }
        Ok(())
    }

    fn words(&mut self, db: &Connection, bytes: &[u8]) -> Result<()> {
        let mut incoming = vec![];
        let local = keywords::local(db)?;
        for word in hive::words(bytes)? {
            // 旧 TV Utils.isRegexFormat。不能把正则或去空格后会变义的词当作普通屏蔽词。
            if !valid_keyword(word)
                || word != word.trim()
                || (word.len() > 2 && word.starts_with('/') && word.ends_with('/'))
            {
                self.counts.unsupported += 1;
            } else if local.iter().any(|s| s == word) {
                self.counts.skipped += 1;
            } else {
                incoming.push(word.to_owned());
            }
        }
        // 不按字典序擅自截断超限词表。整组新增词保留在旧盒子里，在预览中报告。
        if local.len() + incoming.len() > MAX_KEYWORDS {
            self.counts.unsupported += incoming.len();
        } else if !incoming.is_empty() {
            self.counts.keywords = incoming.len();
            self.words = Some(keywords::Plan { local, incoming });
        }
        Ok(())
    }
}

impl Store {
    /// None 表示三个盒子均不存在。任一现有盒子损坏则拒绝整批。
    pub fn preview_legacy_tv(&self, directory: &Path) -> Result<Option<LegacyTvPreview>> {
        let tx = self.db.unchecked_transaction()?;
        let mut preview = LegacyTvPreview {
            directory: directory.to_owned(),
            files: [None; 3],
            session: self.session.clone(),
            revision: revision(&tx)?,
            changes: vec![],
            words: None,
            counts: LegacyTvCounts::default(),
        };
        preview.files = hive::scan(directory, |name, data| match name {
            hive::SHIELD => preview.words(&tx, data),
            _ => preview.rooms(&tx, data, name == hive::HISTORY),
        })?;
        tx.commit()?;
        Ok(preview.files.iter().any(Option::is_some).then_some(preview))
    }

    pub fn merge_legacy_tv(&mut self, preview: LegacyTvPreview) -> Result<usize> {
        ensure!(
            Arc::ptr_eq(&self.session, &preview.session),
            "预览属于另一数据库"
        );
        let source = hive::scan(&preview.directory, |_, _| Ok(()))?;
        ensure!(source == preview.files, "源文件已改变，请重新预览");
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            revision(&tx)? == preview.revision,
            "数据库已改变，请重新预览"
        );
        if preview.counts.changes() == 0 {
            // 重复导入同一批数据时，上一批的撤销点仍有效。
            return Ok(0);
        }
        reset_log(&tx)?;
        if preview.counts.favorites > 0 {
            tags::snapshot(&tx)?;
        }
        let mut written = 0;
        for change in &preview.changes {
            ensure!(
                current(&tx, change)? == change.old,
                "记录已变化，请重新预览"
            );
            apply_change(&tx, change, change.fields.watched_at.is_some())?;
            written += 1;
        }
        if preview.counts.favorites > 0 {
            tags::apply(&tx, None, Policy::Add)?;
        }
        if let Some(plan) = preview.words {
            written += keywords::apply(&tx, plan, false)?;
        }
        ensure!(written == preview.counts.changes(), "迁移数量与预览不符");
        tx.commit()?;
        Ok(written)
    }
}
