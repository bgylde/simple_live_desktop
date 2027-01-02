//! 同一站点房间的 WSS 和消息序号跨视频换线保持不变。
//! 仅侧栏副本沿用原列表标识，绝不将旧行重新提交给弹幕引擎。
use super::{Context, Message, Panel, Room};

// 与 simple_live_danmaku::Engine 的互动正文 + 昵称上限一致。二代合计受同一个预算约束。
const CHAT_BYTES: usize = 192 * 1024;

impl Panel {
    // 真实互动序号从 1 开始。第 0 行仅供侧栏显示，不进入视频弹幕、接收计数和换线记录。
    pub(in crate::room) fn start_receiving(&mut self, generation: u64) {
        self.intro = Some(Message {
            id: 0,
            generation,
            images: None,
            user: Some("系统".into()),
            text: "开始接收弹幕".into(),
            at: std::time::Duration::ZERO,
            kind: simple_live_danmaku::Kind::Scroll,
            style: Default::default(),
            priority: 0,
        });
    }
}

fn station_rows(rows: &[Message]) -> &[Message] {
    match rows {
        [first, rest @ ..] if first.id == 0 => rest,
        _ => rows,
    }
}

pub(super) fn prepend_intro(intro: &mut Option<Message>, rows: &mut Vec<Message>, limit: usize) {
    let Some(start) = intro else { return };
    let body = station_rows(rows);
    if body.len() >= limit {
        // 首行被挤出后即使调大上限也不重新显示。
        *intro = None;
    } else if body.len() == rows.len() {
        if let Some(first) = rows.first() {
            start.generation = first.generation;
        }
        rows.insert(0, start.clone());
    }
}

fn bytes(m: &Message) -> usize {
    m.payload_bytes()
}

/// 不持有额外消息列表。旧行仅来自本房间上一次实际显示的侧栏，淘汰后不会复活。
pub(in crate::room) struct Handoff {
    serial: u64,
    generation: u64,
    list_id: u64,
    through: u64,
    remaining: usize,
    checked: Option<u64>,
}

impl Handoff {
    fn begin(
        old: Option<&Self>,
        serial: u64,
        previous: u64,
        generation: u64,
        rows: &[Message],
    ) -> Option<Self> {
        let (list_id, remaining) = match old {
            Some(h) if h.serial != serial => return None,
            Some(h) if h.generation == previous => {
                let prefix = rows.partition_point(|m| m.id <= h.through);
                (h.list_id, rows.len() - prefix + prefix.min(h.remaining))
            }
            _ => (previous, rows.len()),
        };
        let tail = rows.last()?;
        if generation <= previous || tail.generation != list_id {
            return None;
        }
        Some(Self {
            serial,
            generation,
            list_id,
            through: tail.id,
            remaining,
            checked: None,
        })
    }

    /// 未展开互动列表时也要扣除新行占用的名额，旧行的可保留数量只减不增。
    pub(in crate::room) fn trim(&mut self, limit: usize, current: usize) {
        self.remaining = self.remaining.min(limit.saturating_sub(current));
    }

    fn merge(
        &mut self,
        rows: &[Message],
        current: &mut Vec<Message>,
        limit: usize,
        revision: u64,
        keywords: &[String],
    ) -> usize {
        // 只改面板快照中的标识。相同列表内的 id 单调递增，保留滚动锚点与仍有效的选区。
        current.retain(|m| m.generation == self.generation && m.id > self.through);
        for m in current.iter_mut() {
            m.generation = self.list_id;
        }
        let limit = limit.min(simple_live_danmaku::MAX_CHAT);
        current.drain(..current.len().saturating_sub(limit));
        self.trim(limit, current.len());
        let check = self.checked.replace(revision) != Some(revision);
        let first = rows.partition_point(|m| m.id <= self.through);
        let available = first.min(self.remaining);
        if available == 0 {
            return 0;
        }
        let mut left = CHAT_BYTES.saturating_sub(current.iter().map(bytes).sum());
        let start = current.len();
        current.reserve(available);
        for old in rows[first - available..first].iter().rev() {
            if old.generation != self.list_id {
                break;
            }
            if check && keywords.iter().any(|word| old.text.contains(word.as_str())) {
                continue;
            }
            let Some(next) = left.checked_sub(bytes(old)) else {
                break;
            };
            left = next;
            current.push(old.clone());
        }
        let kept = current.len() - start;
        self.remaining = kept;
        current[start..].reverse();
        current.rotate_right(kept);
        kept
    }
}

impl Room {
    pub(in crate::room) fn handoff_station_chat(&mut self, previous: u64, cx: &Context<Self>) {
        let Some(p) = self.station.as_mut() else {
            return;
        };
        let generation = self.session.generation();
        // 立即推进引擎代号，即使关闭了画面弹幕、侧栏隐藏或新视频尚无首帧。
        self.comments
            .advance_chat(self.session.position(), generation);
        self.comments.clear_visible();
        p.history = Handoff::begin(
            p.history.as_ref(),
            p.serial,
            previous,
            generation,
            station_rows(&self.panel.read(cx).messages),
        );
    }

    pub(super) fn merge_station_chat(&mut self, current: &mut Vec<Message>, cx: &Context<Self>) {
        let Some(p) = self.station.as_mut() else {
            return;
        };
        let Some(history) = &mut p.history else {
            return;
        };
        if history.serial != p.serial || history.generation != self.session.generation() {
            p.history = None;
            return;
        }
        let panel = self.panel.read(cx);
        let previous = station_rows(&panel.messages);
        let first = history.checked.is_none();
        let kept = history.merge(
            previous,
            current,
            panel.limit,
            panel.input.revision,
            &panel.input.active,
        );
        if first {
            println!(
                "station_chat_handoff generation={} before={} retained={} total={}",
                history.generation,
                previous.len(),
                kept,
                current.len(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use simple_live_danmaku::{Engine, Kind, Settings, Viewport};
    use std::time::Duration;

    fn msg(generation: u64, id: u64) -> Message {
        Message {
            images: None,
            user: Some("昵称".into()),
            id,
            generation,
            text: format!("消息{id}").into(),
            at: Duration::ZERO,
            kind: Kind::Scroll,
            style: Default::default(),
            priority: 0,
        }
    }

    #[test]
    fn system_row_scrolls_with_chat_without_becoming_a_station_message() {
        let mut intro = Some(msg(1, 0));
        let mut rows = vec![];
        prepend_intro(&mut intro, &mut rows, 3);
        assert!(station_rows(&rows).is_empty());
        let mut rows = vec![msg(2, 1), msg(2, 2)];
        prepend_intro(&mut intro, &mut rows, 3);
        prepend_intro(&mut intro, &mut rows, 3);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].generation, 2);
        assert_eq!(station_rows(&rows), &[msg(2, 1), msg(2, 2)]);
        let mut full = vec![msg(2, 1), msg(2, 2), msg(2, 3)];
        prepend_intro(&mut intro, &mut full, 3);
        prepend_intro(&mut intro, &mut full, 10);
        assert_eq!(full.len(), 3);
        assert!(intro.is_none());
    }

    #[test]
    fn live_pause_does_not_enqueue_a_frozen_screen_or_reset_the_same_room_selection() {
        use crate::room::{client, live};
        use player_core::{Command, DecoderMode, Session, Signal, Source};

        let mut session = Session::default();
        session
            .send(Command::Open(Source::Live, DecoderMode::Auto))
            .unwrap();
        let first = session.generation();
        session.report(first, Signal::Tracks).unwrap();
        session.report(first, Signal::Presented).unwrap();
        let mut e = Engine::default();
        e.select(first);
        let now = Duration::ZERO;
        assert_eq!(e.ingest(now, &[msg(first, 1), msg(first, 2)]), 2);
        let selected: Vec<_> = e.chat().iter().cloned().collect();
        assert_eq!(live::toggle_pause(&mut session).unwrap(), None);
        let screen = client::station_screen(session.state(), true, true);
        // 播放位置在暂停期间恒定。新互动只进右栏，不能在队列里积压到下一代。
        for id in 3..=50 {
            assert_eq!(e.ingest_with_overlay(now, &[msg(first, id)], screen), 1);
        }
        assert_eq!(e.queued(), 2);
        let rows: Vec<_> = e.chat().iter().cloned().collect();
        assert_eq!(rows.len(), 50);
        let previous = live::toggle_pause(&mut session).unwrap().unwrap();
        assert_eq!(previous, first);
        let next = session.generation();
        e.advance_chat(now, next);
        assert!(e.active().is_empty() && e.queued() == 0);
        let mut h = Handoff::begin(None, 1, previous, next, &rows).unwrap();
        let mut after = vec![msg(next, 51)];
        assert_eq!(h.merge(&rows, &mut after, 200, 0, &[]), 50);
        assert_eq!(&after[..selected.len()], selected);
        assert_eq!(after.last(), Some(&msg(first, 51)));
        assert_eq!(super::super::retained_rows(&rows, &after), (0, 50));
    }

    #[test]
    fn station_switch_keeps_only_displayed_rows_and_clears_both_overlay_queues() {
        let now = Duration::ZERO;
        let mut e = Engine::default();
        e.select(1);
        assert_eq!(e.ingest(now, &[msg(1, 1)]), 1);
        let view = Viewport {
            width: 600.,
            height: 300.,
            scale: 1.,
        };
        assert_eq!(
            e.frame(now, 1, view, Settings::default(), |_, _| 72.).len(),
            1
        );
        let shown: Vec<_> = e.chat().iter().cloned().collect();
        assert_eq!(e.ingest(now, &[msg(1, 2)]), 1);
        assert_eq!(e.queued(), 1);
        e.advance_chat(now, 2);
        assert!(e.active().is_empty() && e.queued() == 0 && e.chat().is_empty());
        let mut h = Handoff::begin(None, 10, 1, 2, &shown).unwrap();
        // 关闭弹幕仍收互动，未显示过的旧代尾部不能随列表转移。
        assert_eq!(
            e.ingest_with_overlay(now, &[msg(2, 3)], simple_live_danmaku::Screen::Hidden),
            1
        );
        let mut next = e.chat().iter().cloned().collect();
        assert_eq!(h.merge(&shown, &mut next, 40, 0, &[]), 1);
        assert_eq!(next, [msg(1, 1), msg(1, 3)]);
        assert_eq!(e.chat().front(), Some(&msg(2, 3)));
        assert!(e.active().is_empty() && e.queued() == 0);
    }

    #[test]
    fn repeated_switches_keep_selection_keys_and_never_revive_filtered_or_old_room_rows() {
        let shown = vec![msg(1, 1), msg(1, 2)];
        let mut h = Handoff::begin(None, 6, 1, 2, &shown).unwrap();
        let mut b = vec![msg(2, 3)];
        h.merge(&shown, &mut b, 40, 0, &[]);
        let mut refresh = vec![msg(2, 3), msg(2, 4)];
        h.merge(&b, &mut refresh, 40, 1, &["消息2".into()]);
        assert_eq!(refresh, [msg(1, 1), msg(1, 3), msg(1, 4)]);
        assert!(Handoff::begin(Some(&h), 7, 2, 3, &refresh).is_none());
        assert!(Handoff::begin(Some(&h), 6, 8, 9, &refresh).is_none());
        assert!(Handoff::begin(None, 7, 1, 2, &[]).is_none());
        let mut h = Handoff::begin(Some(&h), 6, 2, 3, &refresh).unwrap();
        let mut next = vec![msg(2, 5), msg(3, 6)];
        assert_eq!(h.merge(&refresh, &mut next, 40, 2, &[]), 3);
        assert_eq!(next, [msg(1, 1), msg(1, 3), msg(1, 4), msg(1, 6)]);
        let mut unchanged = vec![msg(3, 6)];
        h.merge(&next, &mut unchanged, 40, 2, &[]);
        assert_eq!(unchanged, next);
    }

    #[test]
    fn chat_limit_increase_never_restores_an_older_handoff_snapshot() {
        // 右栏停在设置页。变更限额时，上一份可见快照可能尚未被更新。
        let old: Vec<_> = (1..=40).map(|id| msg(1, id)).collect();
        let mut history = Handoff::begin(None, 1, 1, 2, &old).unwrap();
        let current = || (41..=70).map(|id| msg(2, id)).collect::<Vec<_>>();
        let mut limited = current();
        assert_eq!(history.merge(&old, &mut limited, 40, 0, &[]), 10);
        let mut raised = current();
        assert_eq!(history.merge(&old, &mut raised, 200, 0, &[]), 10);
        assert_eq!(raised, limited);
        // 切到设置后仍收取消息，此时没有触发列表重排。
        history.trim(40, 40);
        assert_eq!(history.merge(&old, &mut current(), 200, 0, &[]), 0);
        let mut third = Handoff::begin(Some(&history), 1, 2, 3, &old).unwrap();
        assert_eq!(third.merge(&old, &mut vec![], 200, 0, &[]), 0);
    }

    #[test]
    fn oldest_rows_leave_first_under_the_combined_count_and_utf8_budget() {
        let mut shown: Vec<_> = (1..=300).map(|i| msg(1, i)).collect();
        let mut h = Handoff::begin(None, 2, 1, 2, &shown).unwrap();
        let mut incoming = vec![msg(2, 301)];
        assert_eq!(h.merge(&shown, &mut incoming, 40, 0, &[]), 39);
        assert_eq!(incoming.first().unwrap().id, 262);
        let mut full: Vec<_> = (301..=600).map(|i| msg(2, i)).collect();
        for m in shown.iter_mut().chain(&mut full) {
            m.text = "测".repeat(128).into();
        }
        // 另起一组未被 40 条限额裁剪的长文本，独立检查字节上限。
        let mut h = Handoff::begin(None, 2, 1, 2, &shown).unwrap();
        let capacity = CHAT_BYTES / bytes(&full[0]);
        assert_eq!(h.merge(&shown, &mut full, 1000, 0, &[]), capacity - 300);
        assert_eq!(full.first().unwrap().id, 601 - capacity as u64);
        assert_eq!(full.last().unwrap().id, 600);
        assert!(full.iter().map(bytes).sum::<usize>() <= CHAT_BYTES);
    }
}
