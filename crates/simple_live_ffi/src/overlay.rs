//! 每个房间和布局代拥有独立句柄。宿主串行提交批次，原生画布本地插值。
use crate::ChatItem;
use simple_live_danmaku::{
    Engine, Kind, MAX_BATCH, Message, Settings, Style, Viewport, sample_message,
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(uniffi::Record)]
pub struct OverlayConfig {
    pub width_dp: f32,
    pub height_dp: f32,
    pub font_dp: i32,
    pub area_percent: i32,
    pub blocked: Vec<String>,
    pub patterns: Vec<String>,
}

/// 索引仅在本批次中有效，避免重复跨语言传输正文。
#[derive(uniffi::Record)]
pub struct OverlayMotion {
    pub index: i32,
    pub from_x: f32,
    pub to_x: f32,
    pub center_y: f32,
    pub duration_ms: i64,
}

#[derive(uniffi::Record)]
pub struct OverlayFrame {
    pub added: Vec<OverlayMotion>,
    pub received: i64,
    pub blocked: i64,
    pub invalid: i64,
    pub expired: i64,
    pub limited: i64,
    pub displayed: i64,
}

struct State {
    engine: Engine,
    batch_id: i64,
    now_ms: i64,
    waiting: Option<usize>,
    received: i64,
    displayed: i64,
}

#[derive(uniffi::Object)]
pub struct OverlayLayout {
    viewport: Viewport,
    settings: Settings,
    state: Mutex<State>,
}

#[uniffi::export]
pub fn valid_overlay_patterns(patterns: Vec<String>) -> bool {
    Engine::default().set_patterns(&patterns)
}

#[uniffi::export]
pub fn overlay_samples(seed: i64, first: i64, count: i32) -> Vec<ChatItem> {
    (0..count.clamp(0, MAX_BATCH as i32))
        .map(|i| {
            let m = sample_message(seed as u64, first.max(0) as u64 + i as u64);
            ChatItem {
                text: m.text.to_string(),
                color: (0xff00_0000 | m.style.rgb) as i32,
                placement: match m.kind {
                    Kind::Scroll => "scroll",
                    Kind::Top => "top",
                    Kind::Bottom => "bottom",
                }
                .into(),
            }
        })
        .collect()
}

#[uniffi::export]
pub fn create_overlay_layout(config: OverlayConfig) -> Option<Arc<OverlayLayout>> {
    if !(2.0..=16384.0).contains(&config.width_dp) || !(1.0..=16384.0).contains(&config.height_dp) {
        return None;
    }
    let mut engine = Engine::default();
    engine.select(1);
    engine.set_chat_limit(1);
    engine.block_many(&config.blocked);
    if !engine.set_patterns(&config.patterns) {
        return None;
    }
    Some(Arc::new(OverlayLayout {
        viewport: Viewport {
            width: config.width_dp,
            height: config.height_dp,
            scale: 1.,
        },
        settings: Settings {
            area: config.area_percent.clamp(10, 100) as u16,
            scale: config.font_dp.clamp(8, 50) as u16 * 4,
            ..Default::default()
        },
        state: Mutex::new(State {
            engine,
            batch_id: 0,
            now_ms: 0,
            waiting: None,
            received: 0,
            displayed: 0,
        }),
    }))
}

#[uniffi::export]
impl OverlayLayout {
    /// 返回通过过滤、需要测量的原始索引。单批超限、旧批次或时钟回退均拒绝。
    pub fn prepare(&self, batch_id: i64, now_ms: i64, items: Vec<ChatItem>) -> Option<Vec<i32>> {
        let mut state = self.state.lock().ok()?;
        if batch_id <= state.batch_id
            || now_ms < state.now_ms
            || state.waiting.is_some()
            || items.is_empty()
            || items.len() > MAX_BATCH
        {
            return None;
        }
        let first = (batch_id as u64).checked_mul(MAX_BATCH as u64)?;
        let now = Duration::from_millis(now_ms as u64);
        let mut messages = Vec::with_capacity(items.len());
        for (index, item) in items.into_iter().enumerate() {
            let kind = match item.placement.as_str() {
                "top" => Kind::Top,
                "bottom" => Kind::Bottom,
                "scroll" => Kind::Scroll,
                _ => return None,
            };
            messages.push(Message {
                images: None,
                user: None,
                id: first + index as u64,
                generation: 1,
                at: now,
                text: item.text.into(),
                kind,
                style: Style {
                    rgb: item.color as u32 & 0xffffff,
                    ..Default::default()
                },
                priority: u8::from(kind != Kind::Scroll),
            });
        }
        let count = state.engine.ingest(now, &messages);
        state.received += count as i64;
        state.waiting = Some(count);
        state.batch_id = batch_id;
        state.now_ms = now_ms;
        Some(
            state
                .engine
                .pending_messages()
                .map(|m| (m.id - first) as i32)
                .collect(),
        )
    }

    /// 宽度数组与原批次一一对应，未测量的位置填零。上一批的迟到测量不能影响当前轨道。
    pub fn place(&self, batch_id: i64, now_ms: i64, widths_dp: Vec<f32>) -> Option<OverlayFrame> {
        let mut state = self.state.lock().ok()?;
        if batch_id != state.batch_id
            || now_ms < state.now_ms
            || state.waiting != Some(widths_dp.len())
        {
            return None;
        }
        let first = batch_id as u64 * MAX_BATCH as u64;
        let added: Vec<_> = state
            .engine
            .frame(
                Duration::from_millis(now_ms as u64),
                1,
                self.viewport,
                self.settings,
                |m, _| {
                    let width = widths_dp[(m.id - first) as usize];
                    if width <= 32768. { width } else { 0. }
                },
            )
            .iter()
            .filter(|d| d.message.id >= first)
            .map(|d| {
                let (to_x, duration) = d.trajectory();
                OverlayMotion {
                    index: (d.message.id - first) as i32,
                    from_x: d.x,
                    to_x,
                    center_y: d.y + d.line_height * 0.5,
                    duration_ms: duration.as_millis() as i64,
                }
            })
            .collect();
        state.waiting = None;
        state.now_ms = now_ms;
        state.displayed += added.len() as i64;
        let counts = state.engine.counts();
        Some(OverlayFrame {
            added,
            received: state.received,
            displayed: state.displayed,
            blocked: counts.blocked as i64,
            invalid: counts.invalid as i64,
            expired: counts.expired as i64,
            limited: counts.limited() as i64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(blocked: Vec<String>) -> Arc<OverlayLayout> {
        create_overlay_layout(OverlayConfig {
            width_dp: 960.,
            height_dp: 540.,
            area_percent: 50,
            font_dp: 20,
            blocked,
            patterns: vec!["^666+$".into()],
        })
        .unwrap()
    }

    #[test]
    fn measure_filtered_batch_only_and_reject_late_or_truncated_measurements() {
        let layout = layout(vec!["🌅".into()]);
        let mut items = overlay_samples(42, 0, 5);
        for (item, text) in items
            .iter_mut()
            .zip(["🌅", "6666", "", "Cafe\u{301}", "你好"])
        {
            item.text = text.into();
        }
        assert_eq!(layout.prepare(1, 0, items).unwrap(), [3, 4]);
        assert!(layout.prepare(2, 0, overlay_samples(42, 0, 1)).is_none());
        assert!(layout.place(1, 0, vec![30.; 4]).is_none());
        let first = layout.place(1, 0, vec![30.; 5]).unwrap();
        assert_eq!((first.received, first.blocked, first.invalid), (5, 2, 1));
        assert_eq!(first.added.len(), 2);
        assert_eq!(first.added[0].index, 3);
        assert_ne!(first.added[0].center_y, first.added[1].center_y);
        assert!(layout.prepare(1, 1, overlay_samples(42, 0, 1)).is_none());
        layout.prepare(2, 1, overlay_samples(42, 0, 1)).unwrap();
        assert!(layout.place(1, 2, vec![50.]).is_none());
        assert!(layout.place(2, 0, vec![50.]).is_none());
        let frame = layout.place(2, 2002, vec![50.]).unwrap();
        assert_eq!(frame.expired, 1);
        assert!(frame.added.is_empty());
    }

    #[test]
    fn replay_does_not_depend_on_batch_boundaries_and_returns_only_new_motion() {
        let a = overlay_samples(7, 0, 16);
        let b = overlay_samples(7, 9, 7);
        for (i, j) in a[9..].iter().zip(&b) {
            assert_eq!(
                (&i.text, i.color, &i.placement),
                (&j.text, j.color, &j.placement)
            );
        }
        let layout = layout(vec![]);
        let mut invalid = overlay_samples(7, 0, 1);
        invalid[0].placement = "unknown".into();
        assert!(layout.prepare(1, 0, invalid).is_none());
        layout.prepare(1, 0, overlay_samples(7, 0, 2)).unwrap();
        let frame = layout.place(1, 0, vec![90.; 2]).unwrap();
        assert_eq!(frame.added.len(), 2);
        let top = &frame.added[0];
        assert_eq!((top.from_x, top.to_x, top.duration_ms), (435., 435., 4000));
        let moving = &frame.added[1];
        assert_eq!(
            (moving.from_x, moving.to_x, moving.duration_ms),
            (959., -89., 10000)
        );
        layout.prepare(2, 10, overlay_samples(7, 8, 1)).unwrap();
        let frame = layout.place(2, 10, vec![60.]).unwrap();
        assert_eq!(frame.added.len(), 1);
        assert!(frame.added[0].center_y > moving.center_y);
    }

    #[test]
    fn burst_accounting_and_recovery_after_idle() {
        let layout = layout(vec![]);
        let mut batch = 0;
        let mut first = 0;
        for rate in [0, 5, 20, 50, 100, 200, 1000] {
            let mut remaining = rate;
            while remaining > 0 {
                batch += 1;
                let items = overlay_samples(42, first, remaining);
                let count = items.len();
                assert!(count <= MAX_BATCH);
                first += count as i64;
                remaining -= count as i32;
                layout.prepare(batch, 0, items).unwrap();
                let frame = layout.place(batch, 0, vec![140.; count]).unwrap();
                assert_eq!(frame.received, first);
                assert_eq!(
                    frame.received,
                    frame.displayed + frame.limited + frame.invalid + frame.expired + frame.blocked
                );
            }
        }
        layout
            .prepare(batch + 1, 30000, overlay_samples(42, first, 1))
            .unwrap();
        assert_eq!(
            layout
                .place(batch + 1, 30000, vec![80.])
                .unwrap()
                .added
                .len(),
            1
        );
    }
}
