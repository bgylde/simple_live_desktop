//! 文件与同步共用一份按来源顺序计数的预览。只保留行号，绝不保存待确认的链接或文案。
use super::{
    Change, Connection, Fields, List, MAX_ROW_BYTES, Policy, Preview, RawValue, Value, moment,
    parse,
};
use crate::import::site_id;
use chrono::DateTime;
use simple_live_exchange::share::{self, Target};

#[derive(Default)]
pub(super) struct Breakdown {
    pub(super) duplicates: usize,
    pub(super) unchanged: usize,
    pub(super) invalid: usize,
    pub(super) normalized: usize,
    pub(super) local_times: usize,
    pub(super) review_rows: Vec<usize>,
}

enum Rejection {
    Invalid,
    Review,
}

impl Breakdown {
    // 来源的无时区记录已在解码时计算。若只有本机记录无时区，也要提示此次比较受本机时区影响。
    pub(super) fn note_local_comparison(&mut self, old: &Fields, incoming: &Fields) {
        if let (Some(before), Some(after)) = (&old.watched_at, &incoming.watched_at)
            && DateTime::parse_from_rfc3339(after).is_ok()
            && DateTime::parse_from_rfc3339(before).is_err()
        {
            self.local_times += 1;
        }
    }

    pub(super) fn decode(
        &mut self,
        row: usize,
        raw: &RawValue,
        history: bool,
    ) -> Option<(Change, bool)> {
        let (change, strict, normalized) = match decode_row(raw, history) {
            Ok(decoded) => decoded,
            Err(Rejection::Invalid) => {
                self.invalid += 1;
                return None;
            }
            Err(Rejection::Review) => {
                self.review_rows.push(row);
                return None;
            }
        };
        self.normalized += usize::from(normalized);
        if let Some(time) = &change.fields.watched_at
            && DateTime::parse_from_rfc3339(time).is_err()
        {
            self.local_times += 1;
        }
        Some((change, strict))
    }
}

fn decode_row(raw: &RawValue, history: bool) -> Result<(Change, bool, bool), Rejection> {
    if raw.get().len() > MAX_ROW_BYTES {
        return Err(Rejection::Invalid);
    }
    let mut item = simple_live_exchange::decode_room_row(raw.get()).ok_or(Rejection::Invalid)?;
    let list = if history {
        List::History
    } else {
        List::Favorites
    };
    let strict = simple_live_exchange::valid_room_item(&item, list);
    let normalized = !strict && normalize(&mut item)?;
    let change = parse(&item, history).ok_or(Rejection::Invalid)?;
    Ok((change, strict, normalized))
}

/// 只识别已支持的站点名称和四站直接房间链接。短链和抖音单场号需要站点查询，
/// 文件导入不发起网络请求。显式复合键必须与原始身份或规范身份一致。
fn normalize(item: &mut Value) -> Result<bool, Rejection> {
    let raw_site = item["siteId"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 64 && !s.chars().any(char::is_control))
        .ok_or(Rejection::Invalid)?;
    let site = site_id(&raw_site.to_ascii_lowercase()).ok_or(Rejection::Review)?;
    let number;
    let raw_room = match &item["roomId"] {
        Value::String(s) => s.as_str(),
        n if n.is_u64() => {
            number = n.to_string();
            &number
        }
        _ => return Err(Rejection::Invalid),
    };
    let room = if raw_room.contains("://") || (raw_room.contains('.') && raw_room.contains('/')) {
        let link = share::room_link(raw_room).map_err(|_| Rejection::Review)?;
        if link.site != site {
            return Err(Rejection::Review);
        }
        match link.target {
            Target::Room(id) => id,
            Target::Reflow(_) | Target::Short(_) => return Err(Rejection::Review),
        }
    } else if raw_site != site {
        raw_room.to_owned()
    } else {
        return Ok(false);
    };
    let old_key = format!("{raw_site}_{raw_room}");
    if !item["id"].is_null() {
        let key = format!("{site}_{room}");
        if item["id"] != old_key && item["id"] != key {
            return Err(Rejection::Invalid);
        }
        item["id"] = Value::String(key);
    }
    item["siteId"] = Value::String(site.into());
    item["roomId"] = Value::String(room);
    Ok(true)
}

/// 同步确认时按预览时的决定执行，避免预览与确认之间系统时区发生变化。
pub(super) fn updates(db: &Connection, old: &Fields, incoming: &Fields) -> anyhow::Result<bool> {
    if let (Some(before), Some(after)) = (&old.watched_at, &incoming.watched_at) {
        return Ok(moment(db, after)? > moment(db, before)?);
    }
    // 添加时间只在首次添加、桌面显式替换冲突或整表覆盖时采用来源值。
    Ok(old.anchor != incoming.anchor || old.avatar != incoming.avatar || old.tag != incoming.tag)
}

impl Preview {
    pub fn duplicates(&self) -> usize {
        self.breakdown.duplicates
    }

    pub fn unchanged(&self) -> usize {
        self.breakdown.unchanged
    }

    pub fn invalid(&self) -> usize {
        self.breakdown.invalid
    }

    pub fn unsupported(&self) -> usize {
        self.review_rows().len()
    }

    /// 从 1 开始的来源记录序号，不是 JSON 文件的文本行号。
    pub fn review_rows(&self) -> &[usize] {
        &self.breakdown.review_rows
    }

    pub fn normalized(&self) -> usize {
        self.breakdown.normalized
    }

    pub fn local_times(&self) -> usize {
        self.breakdown.local_times
    }

    /// 属于原有 conflicts 的子集。联合预览仍按房间计，独立分组才按分组计。
    pub fn merge_updates(&self) -> usize {
        if let Some(plan) = &self.tags
            && plan.standalone
        {
            return plan.merge_updates();
        }
        self.changes
            .iter()
            .filter(|c| c.old.is_some() && c.merge)
            .count()
    }

    /// 与 can_merge 的容量检查分开，空操作和超限分别提示。
    pub fn has_merge_changes(&self) -> bool {
        self.changes.iter().any(|change| change.merge)
            || (self.keywords.is_some() && self.added > 0)
            || self
                .tags
                .as_ref()
                .is_some_and(|plan| plan.has_changes(Policy::Merge))
    }

    pub fn has_overlay_changes(&self) -> bool {
        self.overlay_removals().is_some_and(|removed| {
            removed > 0
                || !self.changes.is_empty()
                || (self.keywords.is_some() && self.added > 0)
                || self
                    .tags
                    .as_ref()
                    .is_some_and(|plan| plan.has_changes(Policy::Overlay))
        })
    }
}
