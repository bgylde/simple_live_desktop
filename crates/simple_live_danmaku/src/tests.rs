use super::*;
const FULL: Viewport = Viewport {
    width: 992.,
    height: 624.,
    scale: 1.,
};
const ONE: Viewport = Viewport {
    width: 400.,
    height: 45.,
    scale: 1.,
};

fn msg(id: u64, text: &str) -> Message {
    Message {
        images: None,
        user: None,
        id,
        generation: 1,
        at: Duration::ZERO,
        text: text.into(),
        kind: Kind::Scroll,
        style: Style::default(),
        priority: 0,
    }
}
fn width(m: &Message, size: u16) -> f32 {
    m.text.chars().count() as f32 * f32::from(size)
}

#[test]
fn live_defaults_duration_and_temporary_mini_override() {
    let prefs = Settings::default();
    assert_eq!(prefs.effect, Effect::Outline);
    assert_eq!((prefs.scale, prefs.duration, prefs.top), (100, 10, 0));
    assert!(!prefs.bold && prefs.colored);
    let small = prefs.for_mini(true);
    assert_eq!((small.scale, small.duration), (50, 6));
    assert_eq!(prefs.for_mini(false), prefs);
    for seconds in [1, 6, 10, 25] {
        let mut engine = Engine::default();
        engine.select(1);
        assert_eq!(engine.ingest(Duration::ZERO, &[msg(1, "直播")]), 1);
        let settings = Settings {
            duration: seconds,
            top: 8,
            ..prefs
        };
        let draw = engine.frame(Duration::ZERO, 1, FULL, settings, width);
        assert_eq!((draw[0].size, draw[0].y), (25, 8.));
        let at = Duration::from_millis(u64::from(seconds) * 500);
        let draw = engine.frame(at, 1, FULL, settings, width);
        assert!((draw[0].x - (FULL.width - draw[0].width) / 2.).abs() < 0.01);
        for effect in Effect::ALL {
            let changed = Settings {
                effect,
                opacity: 20,
                colored: false,
                ..settings
            };
            assert_eq!(
                engine
                    .frame(at, 1, FULL, changed, |_, _| unreachable!())
                    .len(),
                1
            );
        }
        assert!(engine.frame(at * 2, 1, FULL, settings, width).is_empty());
    }
}

#[test]
fn stable_target_without_intersections_through_wrap() {
    for density in [0, 50, 200] {
        let mut engine = Engine::replay(density, 42);
        for i in 0..=720 {
            let batch = engine.frame(
                Duration::from_secs_f64(i as f64 / 60.),
                1,
                FULL,
                Settings::default(),
                width,
            );
            assert_eq!(batch.len(), density);
            let mut items: Vec<_> = batch.iter().collect();
            items.sort_unstable_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
            for d in &items {
                assert!(d.x < FULL.width && d.x + d.width > 0.);
                assert!(d.y >= 0. && d.y + d.line_height <= FULL.height);
            }
            for pair in items.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                if a.y == b.y {
                    assert!(a.x + a.width + tracks::GAP <= b.x + 0.01);
                } else {
                    assert!(a.y + a.line_height <= b.y);
                }
            }
        }
        assert_eq!(engine.counts().limited(), 0);
    }
}

#[test]
fn same_seed_and_clock_ignore_refresh_rate() {
    let snapshot = |seed, steps: u64| {
        let mut engine = Engine::replay(50, seed);
        for i in 1..=steps {
            engine.frame(
                Duration::from_millis(3100 * i / steps),
                7,
                FULL,
                Settings::default(),
                width,
            );
        }
        engine
            .active()
            .iter()
            .map(|d| (d.message.text.clone(), (d.x * 100.).round() as i32))
            .collect::<Vec<_>>()
    };
    assert_eq!(snapshot(7, 1), snapshot(7, 100));
    assert_ne!(snapshot(7, 1), snapshot(8, 1));
}

#[test]
fn reject_early_entry_and_future_catchup() {
    let mut e = Engine::default();
    e.select(1);
    let post = |e: &mut Engine, id, time, speed| {
        let now = Duration::from_millis(time);
        let mut m = msg(id, "滚动");
        m.style.speed = speed;
        m.at = now;
        assert_eq!(e.ingest(now, &[m]), 1);
        e.frame(now, 1, ONE, Settings::default(), |_, _| 50.).len()
    };
    assert_eq!(post(&mut e, 1, 0, 100), 1);
    assert_eq!(post(&mut e, 2, 500, 100), 1);
    assert_eq!(post(&mut e, 3, 2000, 200), 1);
    assert_eq!(post(&mut e, 4, 2000, 100), 2);
    assert_eq!(e.counts().no_track, 2);
}

// ONE 宽 400 DIP，首尾各留 1 DIP。1198 DIP 正好走两倍满屏宽弹幕的距离。
const WIDE: f32 = 1198.;

#[test]
fn live_wide_scroll_passes_at_full_viewport_speed_and_exits_once() {
    for speed in [50, 100, 200] {
        let mut e = Engine::default();
        e.select(1);
        let mut m = msg(1, &"风".repeat(128));
        m.style.speed = speed;
        assert_eq!(e.ingest(Duration::ZERO, &[m]), 1);
        let prefs = Settings::default();
        let full_time = Duration::from_secs(1000 / u64::from(speed));
        let first = e.frame(Duration::ZERO, 1, ONE, prefs, |_, _| WIDE);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].width, WIDE);
        assert_eq!(first[0].message.text.chars().count(), 128);
        assert_eq!(first[0].x, ONE.width - 1.);
        let mut at = |t| {
            e.frame(t, 1, ONE, prefs, |_, _| unreachable!())
                .first()
                .map(|d| d.x)
        };
        let middle = at(full_time).unwrap();
        assert_eq!(middle, (ONE.width - WIDE) / 2.);
        assert!(middle < 0. && middle + WIDE > ONE.width);
        assert_eq!(at(full_time), Some(middle));
        let exit = full_time * 2;
        let tail = at(exit - Duration::from_micros(15_625)).unwrap() + WIDE;
        assert!((1.0..4.0).contains(&tail));
        assert_eq!(at(exit), None);
        assert_eq!(at(exit * 2), None);
        assert_eq!(e.counts().limited(), 0);
    }
}

#[test]
fn live_wide_reflow_preserves_progress_and_rechecks_overlapping_rows() {
    let large = Viewport {
        width: 1200.,
        ..ONE
    };
    let prefs = Settings::default();
    let t = Duration::from_secs(6);
    for rows in [1, 2] {
        let mut e = Engine::default();
        e.select(1);
        let second = Message {
            at: t,
            ..msg(2, "后")
        };
        assert_eq!(e.ingest(Duration::ZERO, &[msg(1, "前"), second]), 2);
        e.frame(Duration::ZERO, 1, large, prefs, |_, _| WIDE);
        let before = e.frame(t, 1, large, prefs, |_, _| WIDE);
        assert_eq!(before.len(), 2);
        assert_eq!(before[0].y, before[1].y);
        assert!(before[0].x + WIDE + tracks::GAP <= before[1].x);

        let narrow = Viewport {
            height: ONE.height * rows as f32,
            ..ONE
        };
        let after = e.frame(t, 1, narrow, prefs, |_, _| WIDE);
        assert_eq!(after.len(), rows);
        assert!((after[0].x - (399. - 0.6 * 1596.)).abs() < 0.01);
        if rows == 2 {
            assert_eq!(after[1].x, 399.);
            assert!(after[0].y + after[0].line_height <= after[1].y);
        }
        assert_eq!(e.counts().no_track, (2 - rows) as u64);
        assert_eq!(e.counts().too_wide, 0);
        let later = t + Duration::from_secs(2);
        let after = e.frame(later, 1, narrow, prefs, |_, _| unreachable!());
        assert!((after[0].x - (399. - 0.7 * 1596.)).abs() < 0.01);

        // 改字体与 DPI 时重新测量，恢复为不到一屏宽后还剩标准周期的 30%。
        let smaller = Settings { scale: 50, ..prefs };
        let view = Viewport {
            scale: 1.75,
            ..narrow
        };
        let after = e.frame(later, 1, view, smaller, |_, _| 200.);
        assert!((after[0].x - (399. - 0.7 * 598.)).abs() < 0.01);
        let end = e.frame(
            later + Duration::from_millis(3001),
            1,
            view,
            smaller,
            |_, _| unreachable!(),
        );
        assert!(end.iter().all(|d| d.message.id != 1));
    }
}

#[test]
fn live_wide_follower_checks_future_catchup_at_the_capped_speed() {
    let mut e = Engine::default();
    e.select(1);
    let prefs = Settings::default();
    let post = |e: &mut Engine, id, seconds, measured| {
        let at = Duration::from_secs(seconds);
        assert_eq!(
            e.ingest(
                at,
                &[Message {
                    at,
                    ..msg(id, "滚动")
                }]
            ),
            1
        );
        e.frame(at, 1, ONE, prefs, |_, _| measured).len()
    };
    assert_eq!(post(&mut e, 1, 0, 50.), 1);
    // 已有入场间距，但在前一条退出前会追上。
    assert_eq!(post(&mut e, 2, 2, WIDE), 1);
    assert!(e.active()[0].x + 50. + tracks::GAP < ONE.width - 1.);
    // 按满屏速度可以入场；若按未封顶的线速度计算则会误拒。
    assert_eq!(post(&mut e, 3, 6, WIDE), 2);
    assert_eq!(e.counts().no_track, 1);
    for tick in 60..100 {
        let d = e.frame(
            Duration::from_millis(tick * 100),
            1,
            ONE,
            prefs,
            |_, _| unreachable!(),
        );
        assert!(d[0].x + d[0].width + tracks::GAP <= d[1].x);
    }
}

#[test]
fn live_wide_keeps_invalid_measurement_fixed_and_batch_limits() {
    let mut e = Engine::default();
    e.select(1);
    let prefs = Settings::default();
    let invalid = [0., -1., f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
    let mut batch: Vec<_> = (0..invalid.len()).map(|i| msg(i as u64, "宽度")).collect();
    for kind in [Kind::Top, Kind::Bottom] {
        batch.push(Message {
            kind,
            ..msg(batch.len() as u64, "固定")
        });
    }
    assert_eq!(e.ingest(Duration::ZERO, &batch), batch.len());
    assert!(
        e.frame(Duration::ZERO, 1, ONE, prefs, |m, _| {
            invalid.get(m.id as usize).copied().unwrap_or(WIDE)
        })
        .is_empty()
    );
    assert_eq!(e.counts().too_wide, batch.len() as u64);
    let burst: Vec<_> = (0..=MAX_BATCH)
        .map(|i| msg(i as u64 + 10, "长消息"))
        .collect();
    assert_eq!(e.ingest(Duration::ZERO, &burst), MAX_BATCH);
    assert_eq!(e.frame(Duration::ZERO, 1, ONE, prefs, |_, _| WIDE).len(), 1);
    assert_eq!(e.counts().no_track, (MAX_BATCH - 1) as u64);
    assert_eq!(e.counts().too_wide, batch.len() as u64);
    assert_eq!(e.queued(), 0);
    let resized = Viewport { scale: 2., ..ONE };
    assert!(
        e.frame(Duration::ZERO, 1, resized, prefs, |_, _| f32::NAN)
            .is_empty()
    );
    assert_eq!(e.counts().too_wide, batch.len() as u64 + 1);
}

#[test]
fn area_uses_whole_rows_and_keeps_fixed_tracks_separate() {
    // 扣除 16 DIP 顶距后刚好 9 条普通轨道。四舍五入或先截断像素都会漏行。
    let view = Viewport {
        height: 16. + 9. * 37.,
        ..FULL
    };
    let mut messages: Vec<_> = (0..10).map(|i| msg(i, "合成消息")).collect();
    messages[0].kind = Kind::Top;
    messages[1].kind = Kind::Bottom;
    for (area, count) in [(10, 1), (20, 2), (25, 3), (50, 5), (75, 7), (100, 9)] {
        let mut engine = Engine::default();
        engine.select(1);
        assert_eq!(engine.ingest(Duration::ZERO, &messages), messages.len());
        let prefs = Settings {
            top: 16,
            area,
            ..Default::default()
        };
        let batch = engine.frame(Duration::ZERO, 1, view, prefs, width);
        assert_eq!(batch.len(), count, "area={area}");
        assert_eq!(batch[0].y, 16.);
        if count > 1 {
            assert_eq!(batch[1].message.kind, Kind::Bottom);
            assert_eq!(batch[1].y, 16. + (count - 1) as f32 * 37.);
        }
        for (i, item) in batch.iter().enumerate() {
            assert!(item.y + item.line_height <= view.height);
            for other in &batch[..i] {
                assert!((item.y - other.y).abs() >= item.line_height);
            }
        }
        assert_eq!(engine.counts().no_track, (messages.len() - count) as u64);
    }
}

#[test]
fn area_rounding_never_escapes_the_track_and_replay_cap() {
    let mut engine = Engine::replay(MAX_PENDING + 1, 42);
    let prefs = Settings {
        area: 10,
        ..Default::default()
    };
    for height in [f32::MAX, f32::INFINITY, f32::NAN, -1., 0.] {
        let view = Viewport { height, ..FULL };
        let batch = engine.frame(Duration::ZERO, 1, view, prefs, width);
        let expected = if height == f32::MAX { MAX_PENDING } else { 0 };
        assert_eq!(batch.len(), expected);
        assert_eq!(engine.geometry.unwrap().rows, expected);
    }
}

#[test]
fn area_resizing_preserves_motion_and_never_forces_a_clipped_row() {
    let mut engine = Engine::default();
    engine.select(1);
    let mut prefs = Settings {
        top: 8,
        ..Default::default()
    };
    let mut view = Viewport {
        height: 120.,
        ..ONE
    };
    assert_eq!(
        engine.ingest(Duration::ZERO, &[msg(1, "前"), msg(2, "后")]),
        2
    );
    let at = Duration::from_secs(2);
    assert_eq!(engine.frame(Duration::ZERO, 1, view, prefs, width).len(), 2);
    let x = engine.frame(at, 1, view, prefs, width)[0].x;
    prefs.area = 10;
    view.scale = 2.;
    let batch = engine.frame(at, 1, view, prefs, width);
    assert_eq!(batch.len(), 1);
    assert_eq!((batch[0].x, batch[0].message.id), (x, 1));
    assert_eq!(engine.counts().no_track, 1);
    view.height = 45.;
    assert_eq!(engine.frame(at, 1, view, prefs, width).len(), 1);
    view.height = 44.;
    assert!(engine.frame(at, 1, view, prefs, width).is_empty());
    assert_eq!(engine.counts().no_track, 2);
    assert!(engine.frame(at, 1, FULL, prefs, width).is_empty());
    assert_eq!(engine.chat().len(), 2);
}

#[test]
fn real_fixed_tracks_pause_and_speed() {
    let mut e = Engine::default();
    e.select(1);
    let mut top = msg(1, "顶");
    top.kind = Kind::Top;
    let mut bottom = msg(2, "底");
    bottom.kind = Kind::Bottom;
    assert_eq!(e.ingest(Duration::ZERO, &[top, bottom, msg(3, "行进")]), 3);
    let mut prefs = Settings::default();
    let draw = e.frame(Duration::ZERO, 1, FULL, prefs, width);
    assert_eq!(draw[0].y, 0.);
    assert!(draw[1].y >= FULL.height - 2. * draw[1].line_height);
    let t = Duration::from_secs(1);
    let x = e.frame(t, 1, FULL, prefs, width)[2].x;
    prefs.duration = 7;
    assert_eq!(e.frame(t, 1, FULL, prefs, |_, _| unreachable!())[2].x, x);
    assert!(e.frame(Duration::from_secs(2), 1, FULL, prefs, width)[2].x < x);
    let d = e.frame(Duration::from_secs(4), 1, FULL, prefs, width);
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].message.kind, Kind::Scroll);
}

#[test]
fn reflow_uses_measured_width_and_honors_dip() {
    let mut e = Engine::replay(200, 17);
    let settings = Settings::default();
    let first = e.frame(Duration::ZERO, 1, FULL, settings, width)[1].x;
    for scale in [1.25, 1.5, 2.] {
        let batch = e.frame(
            Duration::ZERO,
            1,
            Viewport { scale, ..FULL },
            settings,
            width,
        );
        assert_eq!(batch.len(), 200);
        assert_eq!(batch[1].x, first);
    }
    let large = Settings {
        scale: 200,
        bold: false,
        ..settings
    };
    assert!(e.frame(Duration::ZERO, 1, ONE, large, width).is_empty());
    assert_eq!(e.counts().no_track, 200);
    let count = e.frame(Duration::ZERO, 1, FULL, large, |_, _| 190.).len();
    assert!(count > 0 && count < 200);
    assert_eq!(e.counts().limited(), 200);
}

#[test]
fn replay_counts_each_limited_slot_once_per_generation() {
    let mut e = Engine::replay(200, 42);
    let prefs = Settings::default();
    let small = Viewport {
        height: 20.,
        ..FULL
    };
    for w in [992., 991.] {
        let view = Viewport { width: w, ..small };
        assert!(e.frame(Duration::ZERO, 1, view, prefs, width).is_empty());
        assert_eq!(e.counts().no_track, 200);
    }
    assert_eq!(e.frame(Duration::ZERO, 1, FULL, prefs, width).len(), 200);
    e.frame(Duration::ZERO, 1, ONE, prefs, |_, _| 500.);
    assert_eq!(e.counts().limited(), 200);
    assert_eq!(e.counts().too_wide, 0);
    e.frame(Duration::ZERO, 2, ONE, prefs, |_, _| 500.);
    assert_eq!(e.counts().too_wide, 200);
    assert_eq!(e.counts().limited(), 400);
}

#[test]
fn chat_limit_release_is_permanent_and_does_not_drop_video_or_pending_messages() {
    let mut engine = Engine::default();
    engine.select(1);
    let batch = |start| {
        (start..start + 10)
            .map(|i| msg(i, "互动"))
            .collect::<Vec<_>>()
    };
    assert_eq!(engine.ingest(Duration::ZERO, &batch(0)), 10);
    assert_eq!(
        engine
            .frame(Duration::ZERO, 1, FULL, Settings::default(), width)
            .len(),
        10
    );
    assert_eq!(engine.ingest(Duration::ZERO, &batch(10)), 10);
    let rev = engine.chat_revision();
    engine.set_chat_limit(5);
    assert!(engine.chat_revision() > rev);
    assert_eq!(engine.counts().chat_evicted, 15);
    assert_eq!(engine.chat().front().unwrap().id, 15);
    assert_eq!((engine.active().len(), engine.queued()), (10, 10));
    assert_eq!(engine.ingest(Duration::ZERO, &batch(20)), 10);
    let rev = engine.chat_revision();
    engine.set_chat_limit(200);
    assert_eq!(engine.chat_revision(), rev);
    assert_eq!(engine.chat().len(), 5);
    assert_eq!(engine.chat().front().unwrap().id, 25);
    assert_eq!(engine.counts().chat_evicted, 25);
    assert_eq!(engine.ingest(Duration::ZERO, &batch(30)), 10);
    assert_eq!(engine.chat().len(), 15);
    assert_eq!(engine.chat().front().unwrap().id, 25);
}

#[test]
fn chat_limit_follows_generation_and_replay_without_resurrecting_rows() {
    let mut engine = Engine::replay(8, 42);
    engine.set_chat_limit(40);
    for generation in [1, 2] {
        engine.advance_chat(Duration::from_secs(90), generation);
        assert_eq!(engine.chat().len(), 40);
        assert!(engine.chat().iter().all(|m| m.generation == generation));
    }
    let first = engine.chat().front().unwrap().id;
    engine.set_chat_limit(usize::MAX);
    engine.advance_chat(Duration::from_secs(91), 2);
    assert!(engine.chat().len() > 40);
    assert_eq!(engine.chat().front().unwrap().id, first);
    for i in 1..=20 {
        engine.advance_chat(Duration::from_secs(91 + i * 60), 2);
    }
    assert_eq!(engine.chat().len(), MAX_CHAT);
}

#[test]
fn hidden_live_messages_are_filtered_and_stay_in_chat_only() {
    let mut e = Engine::default();
    e.select(1);
    e.block("屏蔽");
    let messages = [
        msg(1, "正常消息"),
        msg(2, "被屏蔽"),
        Message {
            generation: 0,
            ..msg(3, "上一代")
        },
    ];
    assert_eq!(
        e.ingest_with_overlay(Duration::ZERO, &messages, Screen::Hidden),
        3
    );
    assert_eq!((e.counts().blocked, e.counts().stale), (1, 1));
    assert_eq!((e.chat().len(), e.queued()), (1, 0));
    assert_eq!(e.chat()[0].id, 1);
    assert_eq!(e.ingest(Duration::ZERO, &[msg(4, "刚开启")]), 1);
    let batch = e.frame(Duration::ZERO, 1, FULL, Settings::default(), width);
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].message.id, 4);
    assert_eq!(e.chat().len(), 2);
}

#[test]
fn mini_transitions_clear_active_and_queued_without_resetting_history() {
    let mut e = Engine::default();
    e.select(1);
    e.block("屏蔽");
    for (id, mini) in [(1, true), (3, false)] {
        let prefs = Settings::default();
        let pending = Message {
            at: Duration::from_millis(20),
            ..msg(id + 1, "排队")
        };
        assert_eq!(e.ingest(Duration::ZERO, &[msg(id, "在屏"), pending]), 2);
        e.frame(Duration::ZERO, 1, FULL, prefs.for_mini(!mini), width);
        assert_eq!((e.active().len(), e.queued()), (1, 1));
        let revision = e.chat_revision();
        e.clear_screen();
        assert_eq!(e.pending.bytes, 0);
        assert_eq!(e.chat_revision(), revision);
        assert_eq!(e.ingest(Duration::ZERO, &[msg(5, "屏蔽")]), 1);
        assert_eq!(e.chat().len(), (id + 1) as usize);
        assert!(
            e.frame(
                Duration::from_millis(40),
                1,
                FULL,
                prefs.for_mini(mini),
                width
            )
            .is_empty()
        );
    }
}

#[test]
fn replay_blocked_id_shared_by_chat_and_overlay() {
    let mut e = Engine::replay(16, 42);
    e.block("Simple Live");
    for scale in [1., 1.25, 2.] {
        let view = Viewport { scale, ..FULL };
        let batch = e.frame(Duration::ZERO, 1, view, Settings::default(), width);
        assert_eq!(batch.len(), 15);
        assert_eq!(e.chat().len(), 15);
        assert_eq!(e.counts().blocked, 1);
        e.clear_screen();
    }
    e.advance_chat(Duration::ZERO, 2);
    e.frame(Duration::ZERO, 2, FULL, Settings::default(), width);
    assert_eq!(e.counts().blocked, 2);
}

#[test]
fn multiple_words_filter_existing_and_incoming_messages_once() {
    let mut e = Engine::default();
    e.select(1);
    let later = |id, text| Message {
        at: Duration::from_secs(1),
        ..msg(id, text)
    };
    let keep = Message {
        user: Some("晚霞".into()),
        ..msg(1, "蓝天")
    };
    let pending = later(4, "小舟");
    let batch = [
        keep.clone(),
        msg(2, "今天的晚霞"),
        later(3, "飞鸟和晚霞"),
        pending.clone(),
    ];
    assert_eq!(e.ingest(Duration::ZERO, &batch), batch.len());
    let settings = Settings::default();
    let x = e.frame(Duration::ZERO, 1, FULL, settings, width)[0].x;
    assert_eq!((e.active().len(), e.queued(), e.chat().len()), (2, 2, 4));
    let revision = e.chat_revision();
    e.block_many(&[" 晚霞 ".into(), "飞鸟".into()]);
    assert_eq!(e.chat_revision(), revision + 1);
    assert_eq!((e.active().len(), e.queued(), e.chat().len()), (1, 1, 2));
    assert_eq!(e.active()[0].message.id, keep.id);
    assert_eq!(e.pending.bytes, pending.payload_bytes());
    assert_eq!(e.chat.bytes, keep.payload_bytes() + pending.payload_bytes());
    assert_eq!(e.counts().blocked, 1); // 待处理的同一条消息只计一次。
    let frame = e.frame(Duration::ZERO, 1, FULL, settings, |_, _| unreachable!());
    assert_eq!(frame[0].x, x);
    let next = [msg(5, "飞鸟"), msg(6, "晚霞飞鸟")];
    assert_eq!(e.ingest(Duration::ZERO, &next), 2);
    assert_eq!(e.counts().blocked, 3);
    assert_eq!(e.chat().len(), 2);
    assert_eq!(
        e.frame(Duration::from_secs(1), 1, FULL, settings, width)
            .len(),
        2
    );
    assert_eq!(e.active()[1].message.id, pending.id);
}

#[test]
fn keywords_trim_deduplicate_and_count_utf16_without_splitting_pairs() {
    let mut e = Engine::default();
    e.select(1);
    let clipped = "甲".repeat(63);
    let prefix = "乙".repeat(62);
    let exact = format!("{prefix}🌅");
    let mut words = vec![
        "   ".into(),
        format!("  {clipped}🌅剩余"),
        clipped.clone(),
        format!("{exact}剩余"),
        format!(" {exact} "),
    ];
    words.extend((0..MAX_KEYWORDS).map(|id| format!("[{id}]")));
    e.block_many(&words);
    assert_eq!(e.keywords.words.len(), MAX_KEYWORDS);
    assert!(e.keywords.matcher.is_some());
    let last = format!("[{}]", MAX_KEYWORDS - 3);
    let excess = format!("[{}]", MAX_KEYWORDS - 2);
    let batch = [
        msg(1, &clipped),
        msg(2, &exact),
        msg(3, &prefix),
        msg(4, &last),
        msg(5, &excess),
    ];
    assert_eq!(e.ingest(Duration::ZERO, &batch), 5);
    assert_eq!(e.counts().blocked, 3);
    assert_eq!(e.chat().iter().map(|m| m.id).collect::<Vec<_>>(), [3, 5]);

    e.block(" 单词 ");
    let revision = e.chat_revision();
    e.block_many(&["单词".into(), "".into(), "单词 ".into()]);
    assert_eq!(e.chat_revision(), revision);
    assert_eq!(
        e.ingest(Duration::ZERO, &[msg(6, &clipped), msg(7, "单词")]),
        2
    );
    assert_eq!(e.counts().blocked, 4);
    e.block_many(&[]);
    assert_eq!(e.ingest(Duration::ZERO, &[msg(8, "单词")]), 1);
    assert_eq!(e.chat().back().unwrap().id, 8);
    let cleared = e.chat_revision();
    e.block("  ");
    assert_eq!(e.chat_revision(), cleared);
}

#[test]
fn replay_keywords_survive_generation_changes_and_reflow_without_double_counting() {
    let mut e = Engine::replay(16, 42);
    let settings = Settings::default();
    assert_eq!(e.frame(Duration::ZERO, 1, FULL, settings, width).len(), 16);
    let mut words = ["飞鸟", "晚霞", "Simple Live", "弹幕"].map(String::from);
    e.block_many(&words);
    assert_eq!((e.active().len(), e.chat().len()), (12, 12));
    let revision = e.chat_revision();
    words.reverse();
    e.block_many(&words);
    assert_eq!(e.chat_revision(), revision);
    for generation in 1..=2 {
        for scale in [1., 1.25, 2.] {
            let view = Viewport { scale, ..FULL };
            assert_eq!(
                e.frame(Duration::ZERO, generation, view, settings, width)
                    .len(),
                12
            );
            assert_eq!(e.chat().len(), 12);
            assert_eq!(e.counts().blocked, generation * 4);
        }
    }
    e.block("");
    assert_eq!(e.frame(Duration::ZERO, 2, FULL, settings, width).len(), 16);
}

#[test]
fn bound_batch_keep_priority_expire_chat_independently() {
    let mut e = Engine::default();
    e.select(1);
    let mut messages: Vec<_> = (0..1100).map(|id| msg(id, "测")).collect();
    messages[1099].priority = 10;
    let mut offset = 0;
    while offset < messages.len() {
        let n = e.ingest(Duration::ZERO, &messages[offset..]);
        assert!(n <= MAX_BATCH);
        offset += n;
    }
    assert_eq!(e.chat().len(), MAX_CHAT);
    assert_eq!(e.chat().front().unwrap().id, 100);
    assert_eq!(e.queued(), MAX_PENDING);
    assert_eq!(e.counts().overflow, 600);
    assert_eq!(
        e.frame(Duration::ZERO, 1, ONE, Settings::default(), width)[0]
            .message
            .id,
        1099
    );
    e.frame(Duration::from_secs(3), 1, ONE, Settings::default(), width);
    assert_eq!(e.counts().expired, (MAX_PENDING - MAX_BATCH) as u64);
    assert_eq!(e.chat().len(), MAX_CHAT);
}

#[test]
fn insufficient_evictable_bytes_leave_existing_queue_intact() {
    let mut e = Engine::default();
    e.select(1);
    let high = |id, text: &str| Message {
        priority: 2,
        ..msg(id, text)
    };
    let full = "湖".repeat(128);
    let mut items: Vec<_> = (0..255).map(|id| high(id, &full)).collect();
    items.push(high(255, &format!("{}é", "湖".repeat(127))));
    items.push(msg(256, "x"));
    for batch in items.chunks(MAX_BATCH) {
        assert_eq!(e.ingest(Duration::ZERO, batch), batch.len());
    }
    assert_eq!(e.pending.bytes, QUEUE_BYTES);
    let candidate = Message {
        priority: 1,
        ..msg(257, &full)
    };
    assert_eq!(e.ingest(Duration::ZERO, &[candidate]), 1);
    assert_eq!(e.counts().overflow, 1);
    assert_eq!(e.pending.bytes, QUEUE_BYTES);
    assert!(e.pending.entries.iter().eq(items.iter()));

    let replace = Message {
        priority: 1,
        ..msg(258, "y")
    };
    assert_eq!(e.ingest(Duration::ZERO, &[replace]), 1);
    assert_eq!(e.counts().overflow, 2);
    assert_eq!(e.pending.bytes, QUEUE_BYTES);
    assert_eq!(e.pending.entries.back().unwrap().id, 258);
    assert_eq!(e.queued(), items.len());
}

#[test]
fn untrusted_input_bytes_and_room_isolation() {
    let mut e = Engine::default();
    e.select(1);
    let messages = [
        msg(0, ""),
        msg(1, "xx\nyy"),
        msg(2, &"湖".repeat(129)),
        msg(3, "你好 Cafe\u{301} 🌅"),
    ];
    assert_eq!(e.ingest(Duration::ZERO, &messages), 4);
    assert_eq!(e.counts().invalid, 3);
    assert_eq!(e.chat().len(), 1);
    let long = vec![msg(4, &"湖".repeat(128)); 64];
    for _ in 0..16 {
        assert_eq!(e.ingest(Duration::ZERO, &long), 64);
    }
    assert!(e.chat.bytes <= CHAT_BYTES && e.pending.bytes <= QUEUE_BYTES);
    e.select(2);
    assert_eq!(e.ingest(Duration::ZERO, &messages), 4);
    assert_eq!(e.counts().stale, 4);
    assert_eq!(e.queued(), 0);
    assert!(e.chat().is_empty() && e.active().is_empty());
}

#[test]
fn blocking_and_chat_without_overlay() {
    let mut e = Engine::replay(0, 3);
    e.advance_chat(Duration::ZERO, 1);
    let start = e.chat_revision();
    e.advance_chat(Duration::from_secs(1), 1);
    assert!(e.chat_revision() > start);
    assert!(e.active().is_empty());
    let keyword = e.chat()[0].text.clone();
    e.block(&keyword);
    e.advance_chat(Duration::from_secs(330), 1);
    assert!(e.chat().iter().all(|m| m.text != keyword));
    e.advance_chat(Duration::ZERO, 2);
    assert!(e.chat().iter().all(|m| m.generation == 2));
}

#[test]
fn real_user_names_count_towards_payload_limits() {
    let mut engine = Engine::default();
    engine.select(1);
    for id in 0..650 {
        let mut item = msg(id, &"汉".repeat(64));
        item.user = Some("名".repeat(64).into());
        assert_eq!(engine.ingest(Duration::ZERO, &[item]), 1);
    }
    assert!(engine.pending.bytes <= QUEUE_BYTES && engine.chat.bytes <= CHAT_BYTES);
    assert_eq!(engine.chat.entries.len(), CHAT_BYTES / (192 + 192));
    assert_eq!(engine.queued(), QUEUE_BYTES / (192 + 192));
    let mut invalid = msg(801, "文本");
    invalid.user = Some("名".repeat(65).into());
    assert_eq!(engine.ingest(Duration::ZERO, &[invalid]), 1);
    assert_eq!(engine.counts().invalid, 1);
}

#[test]
fn idle_screen_wakes_only_for_the_right_generation_and_due_messages() {
    let mut engine = Engine::default();
    let now = Duration::ZERO;
    assert!(engine.screen_due(now, 1));
    engine.select(1);
    engine.block("过滤");
    assert_eq!(
        engine.ingest_with_overlay(now, &[msg(1, "仅互动")], Screen::Hidden),
        1
    );
    assert_eq!(engine.ingest(now, &[msg(2, "过滤")]), 1);
    assert_eq!(engine.chat().len(), 1);
    assert!(!engine.screen_due(now, 1));
    let mut later = msg(3, "待播");
    later.at = Duration::from_secs(1);
    let due = later.at;
    assert_eq!(engine.ingest(now, &[later]), 1);
    assert!(!engine.screen_due(due - Duration::from_nanos(1), 1));
    assert!(engine.screen_due(due, 1));
    let settings = Settings::default();
    assert_eq!(engine.frame(due, 1, FULL, settings, width).len(), 1);
    assert!(engine.screen_due(due, 1));
    assert!(engine.animation_due(due, 1, settings));
    assert!(!engine.screen_due(due, 0));
    let end = due + Duration::from_secs(12);
    assert!(engine.frame(end, 1, FULL, settings, width).is_empty());
    assert!(!engine.screen_due(end, 1));
    assert_eq!(
        engine.ingest(
            end,
            &[Message {
                at: end,
                ..msg(4, "重新入场")
            }]
        ),
        1
    );
    assert!(engine.screen_due(end, 1));
    assert_eq!(engine.frame(end, 1, FULL, settings, width).len(), 1);
    engine.clear_screen();
    assert!(!engine.screen_due(end, 1));
    assert!(engine.screen_due(end, 2));
    assert!(Engine::replay(200, 42).screen_due(now, 0));
    assert!(Engine::replay(200, 42).animation_due(now, 0, settings));
}

#[test]
fn fixed_overlay_reuses_the_frame_until_input_or_expiry_on_the_motion_clock() {
    let mut engine = Engine::default();
    engine.select(1);
    let ms = Duration::from_millis;
    let normal = Settings::default();
    let fast = Settings {
        duration: 5,
        ..normal
    };
    let top = Message {
        kind: Kind::Top,
        ..msg(1, "顶部")
    };
    let bottom = Message {
        kind: Kind::Bottom,
        at: ms(1000),
        ..msg(2, "底部")
    };
    assert_eq!(engine.ingest(ms(0), &[top, bottom]), 2);
    assert!(engine.animation_due(ms(0), 1, normal));
    assert_eq!(engine.frame(ms(0), 1, FULL, normal, width).len(), 1);
    assert!(engine.screen_due(ms(999), 1));
    assert!(!engine.animation_due(ms(999), 1, normal));
    assert!(!engine.animation_due(ms(1000), 0, normal));
    assert!(engine.animation_due(ms(1000), 2, normal));
    assert!(engine.animation_due(ms(1000), 1, normal));
    assert_eq!(engine.frame(ms(1000), 1, FULL, normal, width).len(), 2);
    assert!(!engine.animation_due(ms(2499), 1, fast));
    assert!(engine.animation_due(ms(2500), 1, fast));
    assert_eq!(engine.frame(ms(2500), 1, FULL, fast, width).len(), 1);
    assert!(!engine.animation_due(ms(2999), 1, fast));
    assert!(engine.animation_due(ms(3000), 1, fast));
    assert!(engine.frame(ms(3000), 1, FULL, fast, width).is_empty());
    assert!(!engine.animation_due(ms(3000), 1, fast));
}

#[test]
fn live_color_is_fixed_on_arrival_without_recoloring_history_or_active_text() {
    let mut engine = Engine::default();
    engine.select(1);
    let red = |id, at| Message {
        at,
        style: Style {
            rgb: 0xff2020,
            ..Style::default()
        },
        ..msg(id, "同一条红字")
    };
    let start = Duration::ZERO;
    let at = Duration::from_secs(1);
    let mut prefs = Settings::default();
    assert_eq!(
        engine.ingest_with_overlay(start, &[red(1, start)], Screen::new(true, prefs.colored)),
        1
    );
    let first = engine.frame(start, 1, FULL, prefs, width);
    assert_eq!(first[0].screen_rgb(&prefs), 0xff2020);

    prefs.colored = false;
    assert_eq!(
        engine.ingest_with_overlay(at, &[red(2, at)], Screen::new(true, prefs.colored)),
        1
    );
    assert_eq!(
        engine.ingest_with_overlay(at, &[red(3, at)], Screen::new(false, true)),
        1
    );
    // 队列尚未绘制就重新开启彩色，且缩放重排一次。
    for scale in [100, 125] {
        prefs.colored = scale == 100;
        prefs.scale = scale;
        let shown = engine.frame(at, 1, FULL, prefs, width);
        assert_eq!(shown.len(), 2);
        for item in shown {
            let expected = match item.message.id {
                1 => 0xff2020,
                2 => 0xffffff,
                _ => panic!("隐藏消息上屏"),
            };
            assert_eq!(item.screen_rgb(&prefs), expected);
        }
    }
    assert_eq!(engine.chat().len(), 3);
    assert!(engine.chat().iter().all(|m| m.style.rgb == 0xff2020));
}

#[test]
fn synthetic_loop_can_still_preview_white_text_on_pause() {
    let mut engine = Engine::replay(20, 42);
    let mut prefs = Settings::default();
    let batch = engine.frame(Duration::ZERO, 1, FULL, prefs, width);
    assert!(batch.iter().any(|d| d.screen_rgb(&prefs) != 0xffffff));
    prefs.colored = false;
    assert!(batch.iter().all(|d| d.screen_rgb(&prefs) == 0xffffff));
}

#[test]
fn tv_pattern_changes_are_atomic_and_distinct_from_plain_keywords() {
    let mut engine = Engine::default();
    engine.select(1);
    engine.block("a.b");
    assert_eq!(
        engine.ingest(
            Duration::ZERO,
            &[msg(1, "a.b"), msg(2, "axb"), msg(3, "666")]
        ),
        3
    );
    assert!(engine.set_patterns(&["^6{3,}$".into()]));
    assert_eq!(
        engine.pending_messages().map(|m| m.id).collect::<Vec<_>>(),
        [2]
    );
    assert_eq!(engine.counts().blocked, 2);

    for pattern in [
        "(?=abc)",
        "(a)\\1",
        "",
        &"文".repeat(KEYWORD_UNITS + 1),
        "a{6000000}",
    ] {
        assert!(!engine.set_patterns(&[pattern.into()]));
    }
    assert!(!engine.set_patterns(&vec!["x".into(); MAX_KEYWORDS + 1]));
    assert_eq!(
        engine.ingest(Duration::ZERO, &[msg(4, "6666"), msg(5, "a.b")]),
        2
    );
    assert_eq!(engine.counts().blocked, 4);
    assert!(engine.set_patterns(&[]));
    assert_eq!(engine.ingest(Duration::ZERO, &[msg(6, "6666")]), 1);
    assert_eq!(engine.queued(), 2);
}

#[test]
fn native_interpolation_agrees_with_track_motion_for_each_placement() {
    for kind in [Kind::Scroll, Kind::Top, Kind::Bottom] {
        for measured in [48., WIDE] {
            if kind != Kind::Scroll && measured == WIDE {
                continue;
            }
            let mut engine = Engine::default();
            engine.select(1);
            assert_eq!(
                engine.ingest(
                    Duration::ZERO,
                    &[Message {
                        kind,
                        ..msg(1, "测试")
                    }]
                ),
                1
            );
            let start =
                &engine.frame(Duration::ZERO, 1, ONE, Settings::default(), |_, _| measured)[0];
            let x0 = start.x;
            let (x1, duration) = start.trajectory();
            let mid = &engine.frame(duration / 2, 1, ONE, Settings::default(), width)[0];
            assert!((mid.x - (x0 + x1) * 0.5).abs() < 0.01);
            assert!(
                engine
                    .frame(duration, 1, ONE, Settings::default(), width)
                    .is_empty()
            );
        }
    }
}
