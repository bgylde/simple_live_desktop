//! 已离开的目录只短暂保留卡片。过期后在原槽位保存位置，不保存封面或房间文本。
use super::*;

pub(super) struct Saved {
    pub(super) route: Route,
    pub(super) data: Snapshot,
}

impl Saved {
    fn keep_at(&mut self, now: Instant) -> bool {
        if let Snapshot::Cards(cards) = &self.data
            && cards.expires <= now
        {
            // 本地库仍按原逻辑刷新。分类索引是分组网格，不能按房间的源批次还原。
            let Some(position) = cards.bookmark() else {
                return false;
            };
            self.data = Snapshot::Position(position);
        }
        true
    }
}

pub(super) enum Snapshot {
    Cards(Box<Cards>),
    Position(Bookmark),
}

pub(super) struct Cards {
    pub(super) expires: Instant,
    pub(super) first: u32,
    pub(super) entries: Entries,
    pub(super) selected: Option<usize>,
    pub(super) scroll: UniformListScrollHandle,
    pub(super) grid: Option<Grid>,
    pub(super) pending_top: Option<(usize, f32)>,
    pub(super) error: Option<String>,
    pub(super) retry: Option<(Load, Instant)>,
}

// 只属于同一平台、同一推荐/分区/关键词，不持久化或输出标识。
pub(crate) struct Bookmark {
    pub(super) page: u32,
    top: Identity,
    within: usize,
    pub(super) fraction: f32,
    selected: Option<Identity>,
}

struct Identity {
    site: usize,
    id: Box<str>,
}

impl Identity {
    fn at(entries: &Entries, index: usize) -> Option<Self> {
        let (site, id) = entries.room_key(index)?;
        if !(1..=512).contains(&id.len()) {
            return None;
        }
        Some(Self {
            site: platform(site)?,
            id: id.into(),
        })
    }

    fn find(&self, entries: &Entries) -> Option<usize> {
        entries
            .rooms
            .iter()
            .position(|room| room.site == SITES[self.site].0 && room.id == self.id.as_ref())
    }
}

impl Cards {
    pub(super) fn bookmark(&self) -> Option<Bookmark> {
        let rooms = &self.entries.rooms;
        // 远程会话断开或快速切换时，回复可能已经到达，但尚未执行目录的第一次布局。
        let (mut index, fraction) = self.pending_top.unwrap_or_else(|| {
            self.grid.map_or((0, 0.), |grid| {
                let top = -f32::from(self.scroll.0.borrow().base_handle.offset().y);
                let row = top.max(0.) / grid.pitch;
                (
                    (row as usize * grid.columns).min(rooms.len().saturating_sub(1)),
                    row.fract(),
                )
            })
        });
        let top = Identity::at(&self.entries, index)?;
        let selected = self.selected.and_then(|i| Identity::at(&self.entries, i));
        for batch in &self.entries.batches {
            if index < batch.count as usize {
                return Some(Bookmark {
                    page: batch.page,
                    top,
                    within: index,
                    fraction,
                    selected,
                });
            }
            index -= batch.count as usize;
        }
        None
    }
}

impl Bookmark {
    pub(super) fn locate(&self, entries: &Entries) -> Option<(usize, Option<usize>)> {
        let last = entries.rooms.len().checked_sub(1)?;
        // 排序变化时首先定位到同一个房间。若已离开本批则保留相对位置，绝不选中替代房间。
        let index = self.top.find(entries).unwrap_or(self.within.min(last));
        Some((
            index,
            self.selected.as_ref().and_then(|key| key.find(entries)),
        ))
    }
}

impl Catalog {
    pub(super) fn expire(&mut self, now: Instant) {
        self.saved.retain_mut(|slot| slot.keep_at(now));
    }

    /// 只在还有离页快照时挂一个最近到期的任务。无需定时刷新窗口。
    pub(super) fn schedule_expiry(&mut self, cx: &Context<Home>) {
        self.expire(Instant::now());
        let next = self
            .saved
            .iter()
            .filter_map(|slot| match &slot.data {
                Snapshot::Cards(cards) => Some(cards.expires),
                Snapshot::Position(_) => None,
            })
            .min();
        if next == self.expiry_task.as_ref().map(|(at, _)| *at) {
            return;
        }
        self.expiry_task = next.map(|deadline| {
            let job = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(deadline.saturating_duration_since(Instant::now()))
                    .await;
                let _ = this.update(cx, |h, cx| {
                    h.catalog.expiry_task = None;
                    h.catalog.schedule_expiry(cx);
                });
            });
            (deadline, job)
        });
    }

    pub(super) fn discard_query(&mut self, page: &Page) {
        // 取消同一关键词所有平台的旧快照，包括过期后只剩位置的条目。
        self.saved.retain(|slot| slot.route.page != *page);
    }

    pub(super) fn take(&mut self, route: &Route) -> Option<Snapshot> {
        self.expire(Instant::now());
        let i = self.saved.iter().position(|s| &s.route == route)?;
        self.saved.remove(i).map(|slot| slot.data)
    }

    pub(super) fn swap(&mut self, target: &Route, outgoing: Option<Saved>) -> Option<Snapshot> {
        // 在最近四个分区或搜索中打开最旧的一项时，先取走目标，避免被离开的页挤掉。
        let incoming = self.take(target);
        if let Some(mut saved) = outgoing {
            if &saved.route == target {
                return saved.keep_at(Instant::now()).then_some(saved.data);
            }
            self.store(saved);
        }
        incoming
    }

    pub(super) fn store(&mut self, saved: Saved) {
        // 每站各一份推荐和分类索引。搜索和分区详情另共用四个最近访问的位置。
        self.take(&saved.route);
        if saved.route.page.library() {
            self.saved.retain(|s| s.route.page != saved.route.page);
        }
        if saved.route.detail()
            && self.saved.iter().filter(|s| s.route.detail()).count() >= DETAIL_LIMIT
            && let Some(i) = self.saved.iter().position(|s| s.route.detail())
        {
            self.saved.remove(i);
        }
        self.saved.push_back(saved);
    }
}

impl Home {
    pub(crate) fn restore_position(&mut self, entries: &Entries) -> bool {
        if let Some(mark) = self.catalog.resume.take() {
            let Some((index, selected)) = mark.locate(entries) else {
                // 只有空的成功响应才允许回第一页一次，不追赶失效游标、不重试认证或网络错误。
                return mark.page == 1;
            };
            self.selected = selected;
            self.catalog.pending_top = Some((index, mark.fraction));
        }
        true
    }
}
