//! Flutter 的关注条目带单个 tag，独立标签列表还包含稳定 ID、用户 ID 和空分组。
use super::*;
use std::collections::HashSet;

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
    changes: usize,
    pub(super) removals: usize,
}

impl Plan {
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

fn parse_groups(data: &[u8]) -> Result<Vec<Group>> {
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
    Ok(groups)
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
        let groups = parse_groups(data)?;
        let tx = self.db.unchecked_transaction()?;
        let local: HashMap<_, _> = self::groups(&tx)?
            .into_iter()
            .map(|group| (group.name.clone(), group))
            .collect();
        let added = groups
            .iter()
            .filter(|g| !local.contains_key(&g.name))
            .count();
        let skipped = groups
            .iter()
            .filter(|g| local.get(&g.name) == Some(g))
            .count();
        let conflicts = groups.len() - added - skipped;
        let removals = local.len() - (groups.len() - added);
        let preview = Preview {
            added,
            conflicts,
            skipped,
            upload_removals: Some(added),
            history: false,
            source: Source::Snapshot,
            session: self.session.clone(),
            revision: revision(&tx)?,
            changes: vec![],
            keywords: None,
            overlay_removals: (!groups.is_empty()).then_some(removals),
            keep: vec![],
            tags: Some(Plan {
                groups,
                standalone: true,
                additions: added,
                changes: added + conflicts,
                removals,
            }),
        };
        tx.commit()?;
        Ok(preview)
    }

    /// 对同时收到的关注和标签只生成一次确认和一个撤销点。
    pub fn preview_favorites_with_tags(&self, favorites: &[u8], tags: &[u8]) -> Result<Preview> {
        let mut preview = self.preview_data(favorites, false)?;
        let tag_preview = self.preview_tags(tags)?;
        ensure!(
            preview.revision == tag_preview.revision,
            "数据库已改变，请重新预览"
        );
        preview.tags = tag_preview.tags.map(|plan| Plan {
            standalone: false,
            ..plan
        });
        Ok(preview)
    }
}

pub(super) fn assign(db: &Connection, user: &str, tag: &str) -> Result<()> {
    if tag == "全部" {
        db.prepare_cached("DELETE FROM favorite_members WHERE user_id=?")?
            .execute([user])?;
    } else {
        db.prepare_cached("INSERT INTO favorite_tags(tag) VALUES(?) ON CONFLICT(tag) DO NOTHING")?
            .execute([tag])?;
        db.prepare_cached(
            "INSERT INTO favorite_members(user_id,tag) VALUES(?,?)
            ON CONFLICT(user_id) DO UPDATE SET tag=excluded.tag",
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

pub(super) fn snapshot(db: &Connection) -> Result<()> {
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
        changes = match policy {
            Policy::Add => plan.additions,
            Policy::Overlay if overlay => plan.changes + plan.removals,
            _ => plan.changes,
        };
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
                db.prepare_cached("INSERT INTO favorite_tags(id,tag) VALUES(?,?) ON CONFLICT(tag) DO UPDATE SET id=excluded.id")?
                    .execute([&group.id,&group.name])?;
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
