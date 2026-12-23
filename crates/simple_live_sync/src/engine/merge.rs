//! 确定性 LWW-Element-Set 双向合并引擎，兼容无元数据的旧版备份（自动降级为保守无损合并）。
use simple_live_exchange::MAX_KEYWORDS;
use simple_live_store::{
    SyncBundle, SyncFavorite, SyncHistory, SyncKeyword, SyncScope, SyncTag, SyncTombstone,
    TOMBSTONE_MAX_AGE_MS, TOMBSTONE_MAX_COUNT, parse_time_ms,
};
use std::collections::{HashMap, HashSet};

const MAX_FUTURE_SKEW_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SyncReport {
    pub local_added: usize,
    pub local_updated: usize,
    pub local_removed: usize,
    pub remote_added: usize,
    pub remote_updated: usize,
    pub remote_removed: usize,
    pub local_fav_added: usize,
    pub local_fav_removed: usize,
    pub local_hist_added: usize,
    pub local_kw_added: usize,
    pub local_kw_removed: usize,
    pub remote_fav_added: usize,
    pub remote_fav_removed: usize,
    pub remote_hist_added: usize,
    pub remote_kw_added: usize,
    pub remote_kw_removed: usize,
    pub trimmed_keywords: usize,
    pub local_changed: bool,
    pub remote_changed: bool,
    pub legacy_conservative: bool,
}

impl SyncReport {
    pub fn summary_text(&self) -> String {
        if !self.local_changed && !self.remote_changed {
            return "两端数据已一致".into();
        }
        let mut parts = Vec::new();
        if self.local_changed {
            let mut local_bits = Vec::new();
            if self.local_fav_added > 0 {
                local_bits.push(format!("+{} 关注", self.local_fav_added));
            }
            if self.local_fav_removed > 0 {
                local_bits.push(format!("-{} 关注", self.local_fav_removed));
            }
            if self.local_hist_added > 0 {
                local_bits.push(format!("+{} 历史", self.local_hist_added));
            }
            if self.local_kw_added > 0 {
                local_bits.push(format!("+{} 屏蔽词", self.local_kw_added));
            }
            if self.local_kw_removed > 0 {
                local_bits.push(format!("-{} 屏蔽词", self.local_kw_removed));
            }
            if local_bits.is_empty() {
                let total = self.local_added + self.local_updated + self.local_removed;
                if total > 0 {
                    local_bits.push(format!("更新 {total} 项"));
                } else {
                    local_bits.push("已更新".into());
                }
            }
            parts.push(format!("本机 {}", local_bits.join("、")));
        }
        if self.remote_changed {
            let mut remote_bits = Vec::new();
            if self.remote_fav_added > 0 {
                remote_bits.push(format!("+{} 关注", self.remote_fav_added));
            }
            if self.remote_fav_removed > 0 {
                remote_bits.push(format!("-{} 关注", self.remote_fav_removed));
            }
            if self.remote_hist_added > 0 {
                remote_bits.push(format!("+{} 历史", self.remote_hist_added));
            }
            if self.remote_kw_added > 0 {
                remote_bits.push(format!("+{} 屏蔽词", self.remote_kw_added));
            }
            if self.remote_kw_removed > 0 {
                remote_bits.push(format!("-{} 屏蔽词", self.remote_kw_removed));
            }
            if remote_bits.is_empty() {
                let total = self.remote_added + self.remote_updated + self.remote_removed;
                if total > 0 {
                    remote_bits.push(format!("更新 {total} 项"));
                } else {
                    remote_bits.push("已更新".into());
                }
            }
            parts.push(format!("远端 {}", remote_bits.join("、")));
        }
        let mut text = if parts.is_empty() {
            "已同步".into()
        } else {
            format!("已同步：{}", parts.join("；"))
        };
        if self.trimmed_keywords > 0 {
            text.push_str(&format!(
                "（屏蔽词超过上限，已按最新保留 {MAX_KEYWORDS} 条，裁剪 {} 条）",
                self.trimmed_keywords
            ));
        }
        text
    }
}

pub struct MergeOutput {
    pub merged: SyncBundle,
    pub report: SyncReport,
}

fn clamp_ts(ts: i64, now_ms: i64) -> i64 {
    if ts > now_ms.saturating_add(MAX_FUTURE_SKEW_MS) {
        now_ms
    } else {
        ts.max(0)
    }
}

fn fav_key(f: &SyncFavorite) -> String {
    format!("{}_{}", f.site, f.room_id)
}

fn hist_key(h: &SyncHistory) -> String {
    format!("{}_{}", h.site, h.room_id)
}

fn gc_tombstones(mut list: Vec<SyncTombstone>, now_ms: i64) -> Vec<SyncTombstone> {
    let cutoff = now_ms.saturating_sub(TOMBSTONE_MAX_AGE_MS);
    list.retain(|t| t.deleted_at_ms >= cutoff);
    if list.len() > TOMBSTONE_MAX_COUNT {
        list.sort_by_key(|b| std::cmp::Reverse(b.deleted_at_ms));
        list.truncate(TOMBSTONE_MAX_COUNT);
    }
    list.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.key.cmp(&b.key)));
    list
}

fn prefer_text(primary: &str, secondary: &str) -> String {
    let p = primary.trim();
    if !p.is_empty() {
        primary.to_owned()
    } else {
        secondary.to_owned()
    }
}

fn earlier_time(a: &str, b: &str) -> String {
    let ta = parse_time_ms(a);
    let tb = parse_time_ms(b);
    match (ta > 0, tb > 0) {
        (true, true) => {
            if ta <= tb {
                a.to_owned()
            } else {
                b.to_owned()
            }
        }
        (true, false) => a.to_owned(),
        (false, true) => b.to_owned(),
        (false, false) => {
            if !a.is_empty() {
                a.to_owned()
            } else {
                b.to_owned()
            }
        }
    }
}

fn merge_tombstone_maps(
    local: &[SyncTombstone],
    remote: &[SyncTombstone],
    use_remote: bool,
    now_ms: i64,
    scope: SyncScope,
) -> HashMap<(String, String), i64> {
    let mut map: HashMap<(String, String), i64> = HashMap::new();
    for t in local {
        map.insert((t.kind.clone(), t.key.clone()), t.deleted_at_ms);
    }
    if use_remote {
        for t in remote {
            let in_scope = match t.kind.as_str() {
                "favorite" | "tag" => scope.favorites,
                "history" => scope.history,
                "keyword" => scope.keywords,
                _ => false,
            };
            if !in_scope {
                continue;
            }
            let ts = clamp_ts(t.deleted_at_ms, now_ms);
            map.entry((t.kind.clone(), t.key.clone()))
                .and_modify(|old| *old = (*old).max(ts))
                .or_insert(ts);
        }
    }
    map
}

fn merge_two_favorites(
    l: &SyncFavorite,
    r: &SyncFavorite,
    use_meta: bool,
    now_ms: i64,
) -> SyncFavorite {
    let r_upd = clamp_ts(r.updated_at_ms, now_ms);
    let r_tupd = clamp_ts(r.tag_updated_at_ms, now_ms);
    let (anchor, avatar, updated_at_ms) = if use_meta && r_upd > l.updated_at_ms {
        (
            prefer_text(&r.anchor, &l.anchor),
            prefer_text(&r.avatar, &l.avatar),
            r_upd,
        )
    } else if !use_meta {
        (
            prefer_text(&l.anchor, &r.anchor),
            prefer_text(&l.avatar, &r.avatar),
            l.updated_at_ms.max(r_upd),
        )
    } else {
        (
            prefer_text(&l.anchor, &r.anchor),
            prefer_text(&l.avatar, &r.avatar),
            l.updated_at_ms,
        )
    };
    let (tag, tag_updated_at_ms) = if use_meta && r_tupd > l.tag_updated_at_ms {
        (r.tag.clone(), r_tupd)
    } else if !use_meta {
        (
            l.tag.clone().or_else(|| r.tag.clone()),
            l.tag_updated_at_ms.max(r_tupd),
        )
    } else {
        (l.tag.clone(), l.tag_updated_at_ms)
    };
    SyncFavorite {
        site: l.site.clone(),
        room_id: l.room_id.clone(),
        anchor,
        avatar,
        added_at: if use_meta {
            earlier_time(&l.added_at, &r.added_at)
        } else if !l.added_at.is_empty() {
            l.added_at.clone()
        } else {
            r.added_at.clone()
        },
        tag,
        updated_at_ms,
        tag_updated_at_ms,
    }
}

fn diff_favorites(before: &[SyncFavorite], after: &[SyncFavorite]) -> (usize, usize, usize) {
    let bmap: HashMap<String, &SyncFavorite> = before.iter().map(|f| (fav_key(f), f)).collect();
    let amap: HashMap<String, &SyncFavorite> = after.iter().map(|f| (fav_key(f), f)).collect();
    let mut added = 0;
    let mut updated = 0;
    let mut removed = 0;
    for (k, af) in &amap {
        match bmap.get(k) {
            None => added += 1,
            Some(bf)
                if bf.anchor != af.anchor
                    || bf.avatar != af.avatar
                    || bf.added_at != af.added_at
                    || bf.tag != af.tag =>
            {
                updated += 1;
            }
            Some(_) => {}
        }
    }
    for k in bmap.keys() {
        if !amap.contains_key(k) {
            removed += 1;
        }
    }
    (added, updated, removed)
}

fn diff_tags(before: &[SyncTag], after: &[SyncTag]) -> (usize, usize, usize) {
    let bmap: HashMap<&str, &SyncTag> = before.iter().map(|t| (t.tag.as_str(), t)).collect();
    let amap: HashMap<&str, &SyncTag> = after.iter().map(|t| (t.tag.as_str(), t)).collect();
    let mut added = 0;
    let mut updated = 0;
    let mut removed = 0;
    for (k, at) in &amap {
        match bmap.get(k) {
            None => added += 1,
            Some(bt) if bt.members != at.members => updated += 1,
            Some(_) => {}
        }
    }
    for k in bmap.keys() {
        if !amap.contains_key(k) {
            removed += 1;
        }
    }
    (added, updated, removed)
}

fn diff_history(before: &[SyncHistory], after: &[SyncHistory]) -> (usize, usize, usize) {
    let bmap: HashMap<String, &SyncHistory> = before.iter().map(|h| (hist_key(h), h)).collect();
    let amap: HashMap<String, &SyncHistory> = after.iter().map(|h| (hist_key(h), h)).collect();
    let mut added = 0;
    let mut updated = 0;
    let mut removed = 0;
    for (k, ah) in &amap {
        match bmap.get(k) {
            None => added += 1,
            Some(bh)
                if bh.watched_at != ah.watched_at
                    || bh.anchor != ah.anchor
                    || bh.avatar != ah.avatar =>
            {
                updated += 1;
            }
            Some(_) => {}
        }
    }
    for k in bmap.keys() {
        if !amap.contains_key(k) {
            removed += 1;
        }
    }
    (added, updated, removed)
}

fn diff_keywords(before: &[SyncKeyword], after: &[SyncKeyword]) -> (usize, usize) {
    let bset: HashSet<&str> = before.iter().map(|k| k.word.as_str()).collect();
    let aset: HashSet<&str> = after.iter().map(|k| k.word.as_str()).collect();
    let added = aset.difference(&bset).count();
    let removed = bset.difference(&aset).count();
    (added, removed)
}

fn tombstones_differ(a: &[SyncTombstone], b: &[SyncTombstone]) -> bool {
    let amap: HashMap<(&str, &str), i64> = a
        .iter()
        .map(|t| ((t.kind.as_str(), t.key.as_str()), t.deleted_at_ms))
        .collect();
    let bmap: HashMap<(&str, &str), i64> = b
        .iter()
        .map(|t| ((t.kind.as_str(), t.key.as_str()), t.deleted_at_ms))
        .collect();
    amap != bmap
}

/// 双向合并本地与远端 SyncBundle。
/// 当 `remote.has_meta == false`（旧版 Flutter 备份或 V1 局域网）时自动降级为保守无损并集合并，不应用墓碑删除。
pub fn merge_bundles(
    local: &SyncBundle,
    remote: &SyncBundle,
    scope: SyncScope,
    now_ms: i64,
) -> MergeOutput {
    let use_meta = remote.has_meta;
    let mut report = SyncReport {
        legacy_conservative: !use_meta,
        ..Default::default()
    };

    let mut tombstones = merge_tombstone_maps(
        &local.tombstones,
        &remote.tombstones,
        use_meta,
        now_ms,
        scope,
    );

    let history_cleared_at_ms = if scope.history && use_meta {
        local
            .history_cleared_at_ms
            .max(clamp_ts(remote.history_cleared_at_ms, now_ms))
    } else {
        local.history_cleared_at_ms
    };

    // --- 关注与分组 ---
    let (favorites, tags) = if scope.favorites {
        let lmap: HashMap<String, &SyncFavorite> =
            local.favorites.iter().map(|f| (fav_key(f), f)).collect();
        let rmap: HashMap<String, &SyncFavorite> =
            remote.favorites.iter().map(|f| (fav_key(f), f)).collect();

        let mut ordered_keys = Vec::new();
        let mut seen = HashSet::new();
        for f in local.favorites.iter().chain(remote.favorites.iter()) {
            let k = fav_key(f);
            if seen.insert(k.clone()) {
                ordered_keys.push(k);
            }
        }

        let mut merged_favs = Vec::new();
        for key in ordered_keys {
            let lf = lmap.get(&key).copied();
            let rf = rmap.get(&key).copied();
            let cand = match (lf, rf) {
                (Some(l), Some(r)) => merge_two_favorites(l, r, use_meta, now_ms),
                (Some(l), None) => l.clone(),
                (None, Some(r)) => {
                    let mut c = r.clone();
                    c.updated_at_ms = clamp_ts(c.updated_at_ms, now_ms);
                    c.tag_updated_at_ms = clamp_ts(c.tag_updated_at_ms, now_ms);
                    if c.added_at.is_empty() {
                        c.added_at = "2026-01-01T00:00:00Z".into();
                    }
                    c
                }
                (None, None) => continue,
            };
            if use_meta {
                let del_ts = tombstones
                    .get(&("favorite".into(), key.clone()))
                    .copied()
                    .unwrap_or(0);
                if del_ts > cand.updated_at_ms {
                    continue;
                }
                if del_ts > 0 {
                    tombstones.remove(&("favorite".into(), key));
                }
            }
            merged_favs.push(cand);
        }
        // 按添加/更新顺序排序，保持稳定（新关注在前）
        merged_favs.sort_by(|a, b| {
            let ta = parse_time_ms(&a.added_at).max(a.updated_at_ms);
            let tb = parse_time_ms(&b.added_at).max(b.updated_at_ms);
            tb.cmp(&ta)
        });

        // 合并分组
        let ltmap: HashMap<&str, &SyncTag> =
            local.tags.iter().map(|t| (t.tag.as_str(), t)).collect();
        let rtmap: HashMap<&str, &SyncTag> =
            remote.tags.iter().map(|t| (t.tag.as_str(), t)).collect();
        let mut tag_names = Vec::new();
        let mut seen_tags = HashSet::new();
        for t in local.tags.iter().chain(remote.tags.iter()) {
            if t.tag != "全部" && seen_tags.insert(t.tag.clone()) {
                tag_names.push(t.tag.clone());
            }
        }
        // 存活关注引用的分组也纳入集合
        let mut referenced_ts: HashMap<String, i64> = HashMap::new();
        for fav in &merged_favs {
            if let Some(tag) = fav.tag.as_deref().filter(|t| !t.is_empty() && *t != "全部") {
                referenced_ts
                    .entry(tag.to_owned())
                    .and_modify(|ts| *ts = (*ts).max(fav.tag_updated_at_ms))
                    .or_insert(fav.tag_updated_at_ms);
                if seen_tags.insert(tag.to_owned()) {
                    tag_names.push(tag.to_owned());
                }
            }
        }

        let mut merged_tags = Vec::new();
        let mut used_ids = HashSet::new();
        for name in tag_names {
            let lt = ltmap.get(name.as_str()).copied();
            let rt = rtmap.get(name.as_str()).copied();
            let ref_ts = referenced_ts.get(&name).copied().unwrap_or(0);
            let live_ts = lt
                .map(|t| t.updated_at_ms)
                .unwrap_or(0)
                .max(rt.map(|t| clamp_ts(t.updated_at_ms, now_ms)).unwrap_or(0))
                .max(ref_ts);
            if use_meta {
                let del_ts = tombstones
                    .get(&("tag".into(), name.clone()))
                    .copied()
                    .unwrap_or(0);
                if del_ts > live_ts {
                    // 该分组已删除，清空仍引用它的关注 tag 字段
                    for fav in &mut merged_favs {
                        if fav.tag.as_deref() == Some(name.as_str()) {
                            fav.tag = None;
                        }
                    }
                    continue;
                }
                if del_ts > 0 {
                    tombstones.remove(&("tag".into(), name.clone()));
                }
            }
            let id = lt
                .map(|t| t.id.clone())
                .or_else(|| rt.map(|t| t.id.clone()))
                .filter(|id| !id.is_empty() && used_ids.insert(id.clone()))
                .unwrap_or_else(|| {
                    let candidate = format!("tag_{}", used_ids.len() + 1);
                    used_ids.insert(candidate.clone());
                    candidate
                });
            merged_tags.push(SyncTag {
                id,
                tag: name,
                members: Vec::new(),
                updated_at_ms: live_ts.max(1),
            });
        }

        // 重建每组成员：优先存活关注自己的 tag；保留尚不在 favorites 的挂起成员（旧 Flutter 兼容）
        let fav_keys: HashSet<String> = merged_favs.iter().map(fav_key).collect();
        let mut tag_index: HashMap<String, usize> = merged_tags
            .iter()
            .enumerate()
            .map(|(i, t)| (t.tag.clone(), i))
            .collect();
        for fav in &merged_favs {
            if let Some(tag_name) = fav.tag.as_deref().filter(|t| !t.is_empty() && *t != "全部")
                && let Some(&idx) = tag_index.get(tag_name)
            {
                let uid = fav_key(fav);
                if !merged_tags[idx].members.iter().any(|m| m == &uid) {
                    merged_tags[idx].members.push(uid);
                }
            }
        }
        // 对于不在 merged_favs 中的成员（仅保留非墓碑删掉的挂起成员）
        if !use_meta {
            for src in [local.tags.as_slice(), remote.tags.as_slice()] {
                for t in src {
                    if let Some(&idx) = tag_index.get(&t.tag) {
                        for m in &t.members {
                            if !fav_keys.contains(m)
                                && !merged_tags[idx].members.iter().any(|e| e == m)
                            {
                                merged_tags[idx].members.push(m.clone());
                            }
                        }
                    }
                }
            }
        }
        let _ = &mut tag_index;
        (merged_favs, merged_tags)
    } else {
        (local.favorites.clone(), local.tags.clone())
    };

    // --- 观看历史 ---
    let history = if scope.history {
        let mut map: HashMap<String, SyncHistory> = HashMap::new();
        for h in local.history.iter().chain(remote.history.iter()) {
            let key = hist_key(h);
            let ts = clamp_ts(h.watched_at_ms, now_ms);
            let mut candidate = h.clone();
            candidate.watched_at_ms = ts;
            match map.get_mut(&key) {
                Some(existing) => {
                    if candidate.watched_at_ms > existing.watched_at_ms {
                        candidate.anchor = prefer_text(&candidate.anchor, &existing.anchor);
                        candidate.avatar = prefer_text(&candidate.avatar, &existing.avatar);
                        *existing = candidate;
                    } else if candidate.watched_at_ms == existing.watched_at_ms {
                        existing.anchor = prefer_text(&existing.anchor, &candidate.anchor);
                        existing.avatar = prefer_text(&existing.avatar, &candidate.avatar);
                    }
                }
                None => {
                    map.insert(key, candidate);
                }
            }
        }
        let mut merged_hist = Vec::new();
        for (key, item) in map {
            if use_meta {
                let del_ts = tombstones
                    .get(&("history".into(), key.clone()))
                    .copied()
                    .unwrap_or(0)
                    .max(history_cleared_at_ms);
                if del_ts > 0 && item.watched_at_ms <= del_ts {
                    continue;
                }
                if tombstones.contains_key(&("history".into(), key.clone())) {
                    tombstones.remove(&("history".into(), key));
                }
            }
            merged_hist.push(item);
        }
        merged_hist.sort_by_key(|a| std::cmp::Reverse(a.watched_at_ms));
        merged_hist
    } else {
        local.history.clone()
    };

    // --- 屏蔽词 ---
    let keywords = if scope.keywords {
        let mut map: HashMap<String, i64> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        for kw in local.keywords.iter().chain(remote.keywords.iter()) {
            let ts = clamp_ts(kw.updated_at_ms, now_ms);
            match map.get_mut(&kw.word) {
                Some(old) => {
                    *old = (*old).max(ts);
                }
                None => {
                    map.insert(kw.word.clone(), ts);
                    order.push(kw.word.clone());
                }
            }
        }
        let mut surviving = Vec::new();
        for word in order {
            let ts = map.get(&word).copied().unwrap_or(0);
            if use_meta {
                let del_ts = tombstones
                    .get(&("keyword".into(), word.clone()))
                    .copied()
                    .unwrap_or(0);
                if del_ts > ts {
                    continue;
                }
                if del_ts > 0 {
                    tombstones.remove(&("keyword".into(), word.clone()));
                }
            }
            surviving.push(SyncKeyword {
                word,
                updated_at_ms: ts.max(1),
            });
        }
        if surviving.len() > MAX_KEYWORDS {
            // 按最新更新时间保留 MAX_KEYWORDS 条
            let mut ranked = surviving;
            ranked.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));
            report.trimmed_keywords = ranked.len() - MAX_KEYWORDS;
            ranked.truncate(MAX_KEYWORDS);
            ranked
        } else {
            surviving
        }
    } else {
        local.keywords.clone()
    };

    let merged_tombstones = gc_tombstones(
        tombstones
            .into_iter()
            .map(|((kind, key), deleted_at_ms)| SyncTombstone {
                kind,
                key,
                deleted_at_ms,
            })
            .collect(),
        now_ms,
    );

    // 统计差异
    if scope.favorites {
        let (la, lu, lr) = diff_favorites(&local.favorites, &favorites);
        let (lta, ltu, ltr) = diff_tags(&local.tags, &tags);
        report.local_fav_added = la;
        report.local_fav_removed = lr;
        report.local_added += la + lta;
        report.local_updated += lu + ltu;
        report.local_removed += lr + ltr;

        let (ra, ru, rr) = diff_favorites(&remote.favorites, &favorites);
        let (rta, rtu, rtr) = diff_tags(&remote.tags, &tags);
        report.remote_fav_added = ra;
        report.remote_fav_removed = rr;
        report.remote_added += ra + rta;
        report.remote_updated += ru + rtu;
        report.remote_removed += rr + rtr;
    }
    if scope.history {
        let (la, lu, lr) = diff_history(&local.history, &history);
        report.local_hist_added = la;
        report.local_added += la;
        report.local_updated += lu;
        report.local_removed += lr;

        let (ra, ru, rr) = diff_history(&remote.history, &history);
        report.remote_hist_added = ra;
        report.remote_added += ra;
        report.remote_updated += ru;
        report.remote_removed += rr;
    }
    if scope.keywords {
        let (la, lr) = diff_keywords(&local.keywords, &keywords);
        report.local_kw_added = la;
        report.local_kw_removed = lr;
        report.local_added += la;
        report.local_removed += lr;

        let (ra, rr) = diff_keywords(&remote.keywords, &keywords);
        report.remote_kw_added = ra;
        report.remote_kw_removed = rr;
        report.remote_added += ra;
        report.remote_removed += rr;
    }

    report.local_changed = report.local_added > 0
        || report.local_updated > 0
        || report.local_removed > 0
        || history_cleared_at_ms > local.history_cleared_at_ms
        || tombstones_differ(&local.tombstones, &merged_tombstones);
    report.remote_changed = !use_meta
        || report.remote_added > 0
        || report.remote_updated > 0
        || report.remote_removed > 0
        || history_cleared_at_ms > remote.history_cleared_at_ms
        || tombstones_differ(&remote.tombstones, &merged_tombstones);

    let merged = SyncBundle {
        version: simple_live_store::SYNC_BUNDLE_VERSION,
        device_id: local.device_id.clone(),
        exported_at_ms: now_ms,
        history_cleared_at_ms,
        has_meta: true,
        favorites,
        tags,
        history,
        keywords,
        tombstones: merged_tombstones,
    };
    MergeOutput { merged, report }
}

/// 强制用 source 覆盖 target 的 scope 范围，同时为被移除项生成墓碑，避免下次双向同步复活。
pub fn overlay_bundle(
    target: &SyncBundle,
    source: &SyncBundle,
    scope: SyncScope,
    now_ms: i64,
) -> MergeOutput {
    let mut merged = target.clone();
    merged.exported_at_ms = now_ms;
    merged.has_meta = true;
    let mut report = SyncReport::default();

    let mut tombstones: HashMap<(String, String), i64> = target
        .tombstones
        .iter()
        .map(|t| ((t.kind.clone(), t.key.clone()), t.deleted_at_ms))
        .collect();

    if scope.favorites {
        let (la, lu, lr) = diff_favorites(&target.favorites, &source.favorites);
        let (lta, ltu, ltr) = diff_tags(&target.tags, &source.tags);
        report.local_fav_added = la;
        report.local_fav_removed = lr;
        report.local_added += la + lta;
        report.local_updated += lu + ltu;
        report.local_removed += lr + ltr;

        let new_fav_keys: HashSet<String> = source.favorites.iter().map(fav_key).collect();
        for f in &target.favorites {
            let k = fav_key(f);
            if !new_fav_keys.contains(&k) {
                tombstones.insert(("favorite".into(), k), now_ms);
            }
        }
        for k in &new_fav_keys {
            tombstones.remove(&("favorite".into(), k.clone()));
        }
        let new_tag_names: HashSet<&str> = source.tags.iter().map(|t| t.tag.as_str()).collect();
        for t in &target.tags {
            if !new_tag_names.contains(t.tag.as_str()) {
                tombstones.insert(("tag".into(), t.tag.clone()), now_ms);
            }
        }
        for name in &new_tag_names {
            tombstones.remove(&("tag".into(), (*name).to_owned()));
        }
        merged.favorites = source.favorites.clone();
        merged.tags = source.tags.clone();
    }

    if scope.history {
        let (la, lu, lr) = diff_history(&target.history, &source.history);
        report.local_hist_added = la;
        report.local_added += la;
        report.local_updated += lu;
        report.local_removed += lr;

        let new_hist_keys: HashSet<String> = source.history.iter().map(hist_key).collect();
        for h in &target.history {
            let k = hist_key(h);
            if !new_hist_keys.contains(&k) {
                tombstones.insert(("history".into(), k), now_ms);
            }
        }
        for k in &new_hist_keys {
            tombstones.remove(&("history".into(), k.clone()));
        }
        merged.history = source.history.clone();
        merged.history_cleared_at_ms = source
            .history_cleared_at_ms
            .max(target.history_cleared_at_ms);
    }

    if scope.keywords {
        let (la, lr) = diff_keywords(&target.keywords, &source.keywords);
        report.local_kw_added = la;
        report.local_kw_removed = lr;
        report.local_added += la;
        report.local_removed += lr;

        let new_words: HashSet<&str> = source.keywords.iter().map(|k| k.word.as_str()).collect();
        for kw in &target.keywords {
            if !new_words.contains(kw.word.as_str()) {
                tombstones.insert(("keyword".into(), kw.word.clone()), now_ms);
            }
        }
        for w in &new_words {
            tombstones.remove(&("keyword".into(), (*w).to_owned()));
        }
        merged.keywords = source.keywords.clone();
    }

    merged.tombstones = gc_tombstones(
        tombstones
            .into_iter()
            .map(|((kind, key), deleted_at_ms)| SyncTombstone {
                kind,
                key,
                deleted_at_ms,
            })
            .collect(),
        now_ms,
    );
    report.local_changed = report.local_added > 0
        || report.local_updated > 0
        || report.local_removed > 0
        || tombstones_differ(&target.tombstones, &merged.tombstones);
    report.remote_changed = false;
    MergeOutput { merged, report }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fav(
        site: &str,
        id: &str,
        anchor: &str,
        tag: Option<&str>,
        upd: i64,
        tupd: i64,
    ) -> SyncFavorite {
        SyncFavorite {
            site: site.into(),
            room_id: id.into(),
            anchor: anchor.into(),
            avatar: String::new(),
            added_at: "2026-01-01T00:00:00Z".into(),
            tag: tag.map(str::to_owned),
            updated_at_ms: upd,
            tag_updated_at_ms: tupd,
        }
    }

    #[test]
    fn bidirectional_merge_propagates_deletes_and_handles_field_lww() {
        let now = 1_770_000_000_000;
        let local = SyncBundle {
            has_meta: true,
            favorites: vec![
                fav("huya", "1", "旧主播", Some("旧组"), 1000, 3000),
                fav("douyu", "2", "将被删", None, 1000, 1000),
            ],
            keywords: vec![SyncKeyword {
                word: "保留词".into(),
                updated_at_ms: 2000,
            }],
            tombstones: vec![SyncTombstone {
                kind: "favorite".into(),
                key: "bilibili_3".into(),
                deleted_at_ms: 2000,
            }],
            ..Default::default()
        };
        let remote = SyncBundle {
            has_meta: true,
            favorites: vec![
                fav("huya", "1", "新主播", Some("远端旧组"), 2000, 1000),
                fav("bilibili", "3", "已删不应复活", None, 1500, 1500),
                fav("douyin", "4", "远端新增", None, 2500, 2500),
            ],
            keywords: vec![SyncKeyword {
                word: "远端词".into(),
                updated_at_ms: 3000,
            }],
            tombstones: vec![SyncTombstone {
                kind: "favorite".into(),
                key: "douyu_2".into(),
                deleted_at_ms: 2000,
            }],
            ..Default::default()
        };
        let out = merge_bundles(&local, &remote, SyncScope::ALL, now);
        assert_eq!(out.merged.favorites.len(), 2);
        let h1 = out
            .merged
            .favorites
            .iter()
            .find(|f| f.room_id == "1")
            .unwrap();
        assert_eq!(h1.anchor, "新主播");
        assert_eq!(h1.tag.as_deref(), Some("旧组"));
        assert!(out.merged.favorites.iter().any(|f| f.room_id == "4"));
        assert_eq!(out.merged.keywords.len(), 2);
        assert!(out.report.local_changed && out.report.remote_changed);
        assert_eq!(out.report.local_fav_added, 1);
        assert_eq!(out.report.local_fav_removed, 1);
    }

    #[test]
    fn legacy_bundle_without_meta_merges_conservatively_without_tombstone_deletes() {
        let now = 1_770_000_000_000;
        let local = SyncBundle {
            has_meta: true,
            favorites: vec![fav("huya", "1", "本机", None, 2000, 2000)],
            tombstones: vec![SyncTombstone {
                kind: "favorite".into(),
                key: "douyu_2".into(),
                deleted_at_ms: 5000,
            }],
            ..Default::default()
        };
        let legacy_remote = SyncBundle {
            has_meta: false,
            favorites: vec![fav("douyu", "2", "旧备份", None, 1000, 1000)],
            ..Default::default()
        };
        let out = merge_bundles(&local, &legacy_remote, SyncScope::ALL, now);
        assert!(out.report.legacy_conservative);
        assert_eq!(out.merged.favorites.len(), 2);
        assert!(out.report.remote_changed);
    }

    #[test]
    fn future_remote_timestamps_are_clamped_and_history_clear_watermark_wins() {
        let now = 1_770_000_000_000;
        let local = SyncBundle {
            has_meta: true,
            history_cleared_at_ms: 5000,
            ..Default::default()
        };
        let remote = SyncBundle {
            has_meta: true,
            history: vec![
                SyncHistory {
                    site: "huya".into(),
                    room_id: "old".into(),
                    anchor: "旧".into(),
                    avatar: String::new(),
                    watched_at: "2020-01-01T00:00:00Z".into(),
                    watched_at_ms: 4000,
                },
                SyncHistory {
                    site: "huya".into(),
                    room_id: "new".into(),
                    anchor: "新".into(),
                    avatar: String::new(),
                    watched_at: "2026-02-01T00:00:00Z".into(),
                    watched_at_ms: 6000,
                },
            ],
            favorites: vec![fav(
                "douyu",
                "clock_skew",
                "时钟异常",
                None,
                now + 365 * 24 * 60 * 60 * 1000,
                now + 365 * 24 * 60 * 60 * 1000,
            )],
            ..Default::default()
        };
        let out = merge_bundles(&local, &remote, SyncScope::ALL, now);
        assert_eq!(out.merged.history.len(), 1);
        assert_eq!(out.merged.history[0].room_id, "new");
        let skew = out
            .merged
            .favorites
            .iter()
            .find(|f| f.room_id == "clock_skew")
            .unwrap();
        assert_eq!(skew.updated_at_ms, now);
    }
}
