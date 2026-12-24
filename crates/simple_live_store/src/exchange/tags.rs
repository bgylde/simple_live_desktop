//! Flutter 的关注条目带单个 tag，独立标签列表还包含稳定 ID、用户 ID 和空分组。
use super::*;
use std::collections::HashSet;

#[cfg(test)]
mod tests;

#[derive(PartialEq, Eq)]
pub(super) struct Group {
    id: String,
    name: String,
    members: Vec<String>,
}

pub(super) struct Plan {
    pub(super) groups: Vec<Group>,
    pub(super) standalone: bool,
    additions: usize,
    merge_updates: usize,
    insertable: usize,
    extendable: usize,
    overlay_updates: usize,
    pub(super) removals: usize,
}

impl Plan {
    pub(super) fn merge_updates(&self) -> usize {
        self.merge_updates
    }

    pub(super) fn has_changes(&self, policy: Policy) -> bool {
        self.changes(policy) != 0
    }

    fn changes(&self, policy: Policy) -> usize {
        match policy {
            // 联合导入只给本次新增的关注分组，这些关注已在主列表计数。
            Policy::Add if self.standalone => self.insertable + self.extendable,
            Policy::Add => self.insertable,
            Policy::Overlay if self.groups.is_empty() => 0,
            Policy::Overlay => self.additions + self.overlay_updates + self.removals,
            Policy::Merge | Policy::ReplaceConflicts => self.additions + self.merge_updates,
        }
    }

    fn combine(
        &mut self,
        db: &Connection,
        rows: &mut Preview,
        mut local: Vec<Group>,
    ) -> Result<()> {
        self.standalone = false;
        if self.groups.is_empty() {
            return Ok(());
        }
        // 显式成员优先。不能先用冲突的内嵌标签写入再改回，否则重放同一份数据会
        // 生成多余的空组、挪动成员顺序并消耗撤销。未列出的成员仍沿用内嵌标签。
        let explicit: HashMap<_, _> = self
            .groups
            .iter()
            .flat_map(|g| g.members.iter().map(move |user| (user, &g.name)))
            .collect();
        for change in &mut rows.changes {
            let user = format!("{}_{}", change.site, change.room_id);
            if let Some(&tag) = explicit.get(&user) {
                change.fields.tag = Some(tag.clone());
                if let Some(old) = &change.old {
                    change.merge = preview::updates(db, old, &change.fields)?;
                }
            }
        }
        let count = rows.changes.len();
        rows.changes.retain(|c| c.old.as_ref() != Some(&c.fields));
        let unchanged = count - rows.changes.len();
        rows.conflicts -= unchanged;
        rows.skipped += unchanged;
        rows.breakdown.unchanged += unchanged;

        // 关注表不变时，联合覆盖会补回仍在关注、但分组文件未列出的成员。
        // 只在比较时排除这些成员及仅由它们形成的组，带空组的来源仍能正常覆盖。
        if rows.overlay_removals != Some(0)
            || !rows.changes.is_empty()
            || !self.has_changes(Policy::Overlay)
        {
            return Ok(());
        }
        let favorites = db.prepare(
            "SELECT user_id FROM favorite_members m JOIN favorites f ON m.user_id=f.site||'_'||f.room_id",
        )?.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<HashSet<_>>>()?;
        let names: HashSet<_> = self.groups.iter().map(|g| &g.name).collect();
        local.retain_mut(|g| {
            let was_empty = g.members.is_empty();
            g.members
                .retain(|user| explicit.contains_key(user) || !favorites.contains(user));
            was_empty || !g.members.is_empty() || names.contains(&g.name)
        });
        if local == self.groups {
            self.overlay_updates = 0;
            self.removals = 0;
        }
        Ok(())
    }

    // 仅新增时先写标签，避免导入关注时为同名分组生成另一枚 ID。
    pub(super) fn add_missing_groups(&self, db: &Connection) -> Result<()> {
        let mut insert = db.prepare("INSERT OR IGNORE INTO favorite_tags(id,tag) VALUES(?,?)")?;
        for group in &self.groups {
            insert.execute([&group.id, &group.name])?;
        }
        Ok(())
    }
}

fn groups(db: &Connection) -> Result<Vec<Group>> {
    let mut query = db.prepare(
        "SELECT t.id,t.tag,m.user_id FROM favorite_tags t
         LEFT JOIN favorite_members m USING(tag) ORDER BY t.seq,m.seq",
    )?;
    let mut rows = query.query([])?;
    let mut result: Vec<Group> = vec![];
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        if result.last().is_none_or(|group| group.id != id) {
            result.push(Group {
                id,
                name: row.get(1)?,
                members: vec![],
            });
        }
        if let Some(member) = row.get::<_, Option<String>>(2)? {
            result.last_mut().unwrap().members.push(member);
        }
    }
    Ok(result)
}

fn parse_groups(data: &[u8]) -> Result<(Vec<Group>, usize)> {
    let mut groups: Vec<Group> = vec![];
    let mut names = HashMap::new();
    let mut ids = HashSet::new();
    let mut assignments = HashMap::new();
    let mut count = 0;
    for raw in read_rows(data)? {
        let item = simple_live_exchange::decode_tag(raw.get())
            .ok_or_else(|| anyhow::anyhow!("无效的关注标签"))?;
        ensure!(ids.insert(item.id.clone()), "重复的标签标识");
        // 旧版导入关注时可能为同一名称生成多个 UUID，合并同名标签的成员。
        let index = *names.entry(item.tag.clone()).or_insert_with(|| {
            groups.push(Group {
                id: item.id,
                name: item.tag,
                members: vec![],
            });
            groups.len() - 1
        });
        count += item.user_id.len();
        ensure!(count <= MAX_ROWS, "标签成员超过 5 万条");
        for user in item.user_id {
            if let Some(old) = assignments.insert(user.clone(), index) {
                ensure!(old == index, "同一关注对应多个标签");
            } else {
                groups[index].members.push(user);
            }
        }
    }
    let duplicates = ids.len() - groups.len();
    Ok((groups, duplicates))
}

impl Store {
    /// 关注页按当前批次查询，未分组时返回 None。
    pub fn favorite_tag(&self, site: &str, id: &str) -> Result<Option<String>> {
        validate(site, id)?;
        Ok(self
            .db
            .prepare_cached("SELECT tag FROM favorite_members WHERE user_id=?")?
            .query_row([format!("{site}_{id}")], |row| row.get(0))
            .optional()?)
    }

    pub fn favorite_tags(&self) -> Result<Vec<(String, Vec<String>)>> {
        Ok(groups(&self.db)?
            .into_iter()
            .map(|group| (group.name, group.members))
            .collect())
    }

    pub fn export_tags(&self) -> Result<Vec<u8>> {
        let mut bytes = vec![b'['];
        let mut members = 0;
        for (n, group) in groups(&self.db)?.into_iter().enumerate() {
            members += group.members.len();
            ensure!(n < MAX_ROWS && members <= MAX_ROWS, "标签或成员超过 5 万条");
            if n > 0 {
                bytes.push(b',');
            }
            serde_json::to_writer(
                &mut bytes,
                &json!({
                    "id":group.id,"tag":group.name,"userId":group.members
                }),
            )?;
            ensure!((bytes.len() as u64) < LIMIT, "标签导出超过 8 MiB");
        }
        bytes.push(b']');
        Ok(bytes)
    }

    pub fn preview_tags(&self, data: &[u8]) -> Result<Preview> {
        self.preview_groups(data, None)
    }

    /// 本机标签编辑器保存完整顺序。只允许基于当前快照的编辑，不能用旧页面覆盖同步结果。
    pub fn save_local_tags(&mut self, expected: &[u8], data: &[u8]) -> Result<()> {
        let plan = self.preview_tags(data)?;
        ensure!(plan.duplicates() == 0, "标签名重复");
        ensure!(
            self.export_for_preview(&plan)?.0 == expected,
            "本地标签已更改"
        );
        if data != b"[]" {
            self.apply_sync(plan, true)?;
            return Ok(());
        }

        // 只有明确编辑到空数组才允许删除最后一组。同步和文件导入继续拒绝空覆盖。
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(revision(&tx)? == plan.revision, "本地标签已更改");
        if expected != b"[]" {
            reset_log(&tx)?;
            snapshot(&tx)?;
            let changes = tx.execute("DELETE FROM favorite_tags", [])?;
            tx.execute("INSERT INTO undo_tags_ready VALUES(1,?)", [changes])?;
        }
        tx.commit()?;
        Ok(())
    }

    fn preview_groups(&self, data: &[u8], favorites: Option<&mut Preview>) -> Result<Preview> {
        let (groups, duplicates) = parse_groups(data)?;
        let tx = self.db.unchecked_transaction()?;
        let local = self::groups(&tx)?;
        let names: HashMap<_, _> = local.iter().map(|g| (g.name.as_str(), g)).collect();
        let ids: HashSet<_> = local.iter().map(|g| g.id.as_str()).collect();
        let owners: HashMap<_, _> = local
            .iter()
            .flat_map(|g| g.members.iter().map(move |user| (user, g.name.as_str())))
            .collect();
        let mut added = 0;
        let mut skipped = 0;
        let mut merge_updates = 0;
        let mut insertable = 0;
        let mut extendable = 0;
        for group in &groups {
            let Some(&before) = names.get(group.name.as_str()) else {
                added += 1;
                // 仅新增不抢占已有 ID。普通合并会给重键的本地组重新分配 ID。
                if !ids.contains(group.id.as_str()) {
                    insertable += 1;
                }
                continue;
            };
            if before == group {
                skipped += 1;
                continue;
            }
            // 合并按来源指定的成员逐一分配，既不排序也不删除未提及的成员。
            // “全部”与 assign 一致，代表取消分组。
            let target = (group.name != "全部").then_some(group.name.as_str());
            if before.id != group.id
                || group
                    .members
                    .iter()
                    .any(|u| owners.get(u).copied() != target)
            {
                merge_updates += 1;
            }
            if group.members.iter().any(|u| !owners.contains_key(u)) {
                extendable += 1;
            }
        }
        let conflicts = groups.len() - added - skipped;
        let removals = local.len() - (groups.len() - added);
        // 仅分组顺序不同时，显式覆盖仍会按来源重建顺序。
        let overlay_updates = if added == 0 && conflicts == 0 && removals == 0 {
            groups.iter().zip(&local).filter(|(a, b)| a != b).count()
        } else {
            conflicts
        };
        let mut plan = Plan {
            groups,
            standalone: true,
            additions: added,
            merge_updates,
            insertable,
            extendable,
            overlay_updates,
            removals,
        };
        if let Some(rows) = favorites {
            ensure!(rows.revision == revision(&tx)?, "数据库已改变，请重新预览");
            plan.combine(&tx, rows, local)?;
        }
        let preview = Preview {
            added,
            conflicts,
            skipped: skipped + duplicates,
            breakdown: Breakdown {
                duplicates,
                unchanged: skipped,
                ..Breakdown::default()
            },
            upload_removals: Some(added + duplicates),
            history: false,
            source: Source::Snapshot,
            session: self.session.clone(),
            revision: revision(&tx)?,
            changes: vec![],
            keywords: None,
            overlay_removals: (!plan.groups.is_empty()).then_some(removals),
            keep: vec![],
            tags: Some(plan),
        };
        tx.commit()?;
        Ok(preview)
    }

    /// 对同时收到的关注和标签只生成一次确认和一个撤销点。
    pub fn preview_favorites_with_tags(&self, favorites: &[u8], tags: &[u8]) -> Result<Preview> {
        let mut preview = self.preview_data(favorites, false)?;
        let tag_preview = self.preview_groups(tags, Some(&mut preview))?;
        preview.tags = tag_preview.tags;
        Ok(preview)
    }
}

pub(super) fn assign(db: &Connection, user: &str, tag: &str) -> Result<()> {
    if tag == "全部" {
        db.prepare_cached("DELETE FROM favorite_members WHERE user_id=?")?
            .execute([user])?;
    } else {
        db.prepare_cached(
            "INSERT INTO favorite_tags(tag, updated_at)
             VALUES(?, (SELECT max(CAST(unixepoch('subsec') * 1000 AS INTEGER), clock_ms + 1) FROM sync_state WHERE id = 1))
             ON CONFLICT(tag) DO NOTHING",
        )?
        .execute([tag])?;
        db.prepare_cached(
            "INSERT INTO favorite_members(user_id,tag) VALUES(?,?)
            ON CONFLICT(user_id) DO UPDATE SET tag=excluded.tag
            WHERE favorite_members.tag!=excluded.tag",
        )?
        .execute([user, tag])?;
    }
    Ok(())
}

pub(super) fn clear_log(db: &Connection) -> Result<()> {
    db.execute_batch(
        "DELETE FROM undo_tags_ready; DELETE FROM undo_members; DELETE FROM undo_tags;",
    )?;
    Ok(())
}

pub(crate) fn snapshot(db: &Connection) -> Result<()> {
    db.execute_batch(
        "INSERT INTO undo_tags SELECT * FROM favorite_tags;
                      INSERT INTO undo_members SELECT * FROM favorite_members;",
    )?;
    Ok(())
}

pub(super) fn apply(db: &Connection, plan: Option<Plan>, policy: Policy) -> Result<usize> {
    let mut changes = 0;
    if let Some(plan) = plan {
        let overlay = policy == Policy::Overlay && !plan.groups.is_empty();
        changes = plan.changes(policy);
        // 标签快照有时只有空标签或缺失部分成员。联合覆盖时保留随关注传来的内嵌标签。
        let fallback = if overlay && !plan.standalone {
            db.prepare("SELECT user_id,tag FROM favorite_members m JOIN favorites f ON m.user_id=f.site||'_'||f.room_id")?
                .query_map([], |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            vec![]
        };
        if overlay {
            db.execute("DELETE FROM favorite_tags", [])?;
        }
        for group in plan.groups {
            if policy != Policy::Add {
                // 同名标签复用来源 ID，重名和重键不得删除本地其他关注。
                db.prepare_cached(
                    "UPDATE favorite_tags SET id=lower(hex(randomblob(16))) WHERE id=? AND tag!=?",
                )?
                .execute([&group.id, &group.name])?;
                db.prepare_cached(
                    "INSERT INTO favorite_tags(id,tag,updated_at)
                     VALUES(?,?,(SELECT max(CAST(unixepoch('subsec') * 1000 AS INTEGER), clock_ms + 1) FROM sync_state WHERE id = 1))
                     ON CONFLICT(tag) DO UPDATE SET id=excluded.id
                     WHERE favorite_tags.id!=excluded.id",
                )?
                .execute([&group.id, &group.name])?;
            }
            for member in group.members {
                if policy == Policy::Add {
                    // 联合导入时只允许给本次新增的关注设置标签，未分组的本地关注也应保持原样。
                    if !plan.standalone {
                        let (site, room) = member.split_once('_').unwrap();
                        if !db.prepare_cached("SELECT EXISTS(SELECT 1 FROM exchange_undo WHERE history=0 AND added=1 AND site=? AND room_id=?)")?
                              .query_row([site,room], |r| r.get::<_,bool>(0))? {
                            continue;
                        }
                    }
                    db.prepare_cached(
                        "INSERT OR IGNORE INTO favorite_members(user_id,tag)
                        SELECT ?,tag FROM favorite_tags WHERE tag=?",
                    )?
                    .execute([&member, &group.name])?;
                } else {
                    assign(db, &member, &group.name)?;
                }
            }
        }
        for (user, tag) in fallback {
            if !db
                .prepare_cached("SELECT EXISTS(SELECT 1 FROM favorite_members WHERE user_id=?)")?
                .query_row([&user], |r| r.get::<_, bool>(0))?
            {
                assign(db, &user, &tag)?;
            }
        }
    }
    db.execute("INSERT INTO undo_tags_ready VALUES(1,?)", [changes])?;
    Ok(changes)
}

pub(super) fn start_undo(db: &Connection) -> Result<Option<usize>> {
    let changes = db
        .query_row("SELECT changes FROM undo_tags_ready", [], |r| r.get(0))
        .optional()?;
    db.execute("DELETE FROM undo_tags_ready", [])?;
    Ok(changes)
}

pub(super) fn undo(db: &Connection) -> Result<()> {
    db.execute_batch(
        "DELETE FROM favorite_tags;
                      INSERT INTO favorite_tags SELECT * FROM undo_tags;
                      INSERT INTO favorite_members SELECT * FROM undo_members;",
    )?;
    clear_log(db)
}
