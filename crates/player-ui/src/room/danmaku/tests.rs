use super::*;

#[test]
fn edge_color_uses_the_original_luminance_threshold() {
    assert_eq!(border_color(0x464646), 0xffffff);
    assert_eq!(border_color(0x474747), 0);
    assert_eq!(border_color(0x0000ff), 0xffffff);
    assert_eq!(border_color(0xff0000), 0);
    assert_eq!(border_color(0x00ff00), 0);
}

#[test]
fn four_effects_use_distinct_samples_and_independent_frame_counters() {
    let (outline, opaque) = edge_samples(Effect::Outline);
    assert_eq!(outline.len(), 4);
    assert_eq!(opaque, 1.);
    assert!(outline.iter().all(|&(x, y)| x.abs() + y.abs() == 1.));
    let (shadow, alpha) = edge_samples(Effect::Shadow);
    assert!(alpha > 0. && alpha < 1. && shadow.iter().all(|&(_, y)| y > 0.));
    assert_eq!(edge_samples(Effect::Projection).0, &[(1., 1.)]);
    assert!(edge_samples(Effect::None).0.is_empty());
    let overlay = Overlay::new(50, 42);
    let mut state = overlay.0.borrow_mut();
    for effect in Effect::ALL {
        state.stats.applied.effect = effect;
        state.record(1, Duration::from_micros(25), Duration::ZERO, 0);
    }
    assert_eq!(state.stats.effect_frames, [1; 4]);
    assert_eq!(state.stats.frames, 4);
}

#[cfg(feature = "client")]
#[test]
fn launch_override_is_not_saved_over_the_window_preference() {
    let overlay = Overlay::new(1, 42);
    assert!(!overlay.restore_enabled(false, true));
    assert!(overlay.saved_enabled(false));
    overlay.enable();
    assert!(!overlay.saved_enabled(false));
    assert!(!overlay.restore_enabled(true, false));
    assert!(!overlay.saved_enabled(false));
    assert!(overlay.restore_enabled(true, true));
    assert!(overlay.saved_enabled(true));
}

#[test]
fn peak_is_a_single_frame_not_the_sum_of_independent_maxima() {
    let overlay = Overlay::new(50, 42);
    let mut state = overlay.0.borrow_mut();
    state.record(
        20,
        Duration::from_micros(800),
        Duration::from_micros(750),
        4,
    );
    state.record(
        24,
        Duration::from_micros(1200),
        Duration::from_micros(200),
        1,
    );
    state.record(
        18,
        Duration::from_micros(650),
        Duration::from_micros(500),
        3,
    );
    let stats = state.snapshot();
    assert_eq!((stats.layout_max_us, stats.paint_max_us), (750, 1000));
    assert_eq!(
        (stats.peak_frame, stats.peak_layout_us, stats.max_us),
        (2, 200, 1200)
    );
    assert_eq!((stats.peak_misses, stats.peak_drawn), (1, 24));
}

#[test]
fn toggle_from_zero_preserves_chat_and_starts_default_replay() {
    let mut overlay = Overlay::new(0, 42);
    overlay.advance_chat(Duration::ZERO, 1);
    let revision = overlay.chat_revision();
    assert_eq!(overlay.stats().target, 0);
    overlay.enable();
    assert_eq!(overlay.stats().target, DEFAULT_DENSITY);
    assert_eq!(overlay.chat_revision(), revision);
    overlay.advance_chat(Duration::from_secs(3), 1);
    assert!(overlay.chat_revision() > revision);
}

#[test]
fn missing_glyphs_preserve_utf8_clusters_and_ignore_invalid_offsets() {
    let text = "湖Cafe\u{301}🌅\u{10ffff}x";
    let missing = text.find('\u{10ffff}').unwrap();
    let offsets = [
        (0, text.len()),
        (0, missing),
        (0, 1),
        (0, missing),
        (0, text.len() - 1),
    ];
    assert_eq!(
        fallback_text(text, offsets.into_iter()),
        Some(("湖Cafe\u{301}🌅□□".to_owned(), 2))
    );
    assert_eq!(fallback_text(text, [(8, 0), (17, 3)].into_iter()), None);
}

#[cfg(feature = "client")]
#[test]
fn idle_live_layer_wakes_for_a_batch_and_clears_the_last_visible_message() {
    let mut overlay = Overlay::new(0, 42);
    overlay.external();
    let at = Duration::from_secs(1);
    let batch = [Message {
        images: None,
        user: None,
        id: 1,
        generation: 1,
        at,
        text: "滚动".into(),
        kind: simple_live_danmaku::Kind::Scroll,
        style: Default::default(),
        priority: 0,
    }];
    assert_eq!(
        overlay.ingest(at, 1, &batch, simple_live_danmaku::Screen::Hidden),
        1
    );
    assert!(!overlay.needs_frame(at, 1));
    assert_eq!(
        overlay.ingest(at, 1, &batch, simple_live_danmaku::Screen::Colored),
        1
    );
    assert!(overlay.needs_frame(at, 1));
    {
        let mut s = overlay.0.borrow_mut();
        let view = Layout::new(1024., 576., 1.75, 0., false).danmaku_viewport();
        assert_eq!(
            s.engine
                .frame(at, 1, view, Settings::default(), |_, _| 50.)
                .len(),
            1
        );
        s.stats.painted = 1;
    }
    overlay.block(&["滚动".into()]);
    assert!(overlay.needs_frame(at, 1));
    overlay.clear_visible();
    assert!(!overlay.needs_frame(at, 1));
    assert!(overlay.needs_frame(at, 2));
}

#[cfg(feature = "client")]
#[test]
fn filtering_one_of_two_fixed_messages_invalidates_the_reused_layer() {
    use simple_live_danmaku::{Kind, Screen};
    let mut overlay = Overlay::new(0, 42);
    overlay.external();
    let at = Duration::ZERO;
    let fixed = |id, text: &'static str| Message {
        images: None,
        user: None,
        id,
        generation: 1,
        at,
        text: text.into(),
        kind: Kind::Top,
        style: Default::default(),
        priority: 0,
    };
    overlay.ingest(
        at,
        1,
        &[fixed(1, "保留"), fixed(2, "移除")],
        Screen::Colored,
    );
    {
        let mut s = overlay.0.borrow_mut();
        let view = Layout::new(1024., 576., 1., 0., false).danmaku_viewport();
        s.stats.painted = s
            .engine
            .frame(at, 1, view, Settings::default(), |_, _| 50.)
            .len();
        assert_eq!(s.stats.painted, 2);
    }
    assert!(!overlay.needs_frame(at, 1));
    assert!(overlay.needs_frame(Duration::from_secs(4), 1));
    overlay.block(&["移除".into()]);
    assert!(overlay.needs_frame(at, 1));
}

#[cfg(feature = "client")]
#[test]
fn accepted_messages_count_actual_history_even_with_full_list_and_disabled_overlay() {
    let mut overlay = Overlay::new(0, 42);
    overlay.external();
    overlay.block(&["过滤".into()]);
    let message = |id, text: &'static str| Message {
        images: None,
        user: Some("合成昵称".into()),
        id,
        generation: 1,
        at: Duration::ZERO,
        text: text.into(),
        kind: simple_live_danmaku::Kind::Scroll,
        style: Default::default(),
        priority: 0,
    };
    let batch = [message(1, "过滤词"), message(2, " "), message(3, "已接收")];
    assert_eq!(
        overlay.ingest(
            Duration::ZERO,
            1,
            &batch,
            simple_live_danmaku::Screen::Hidden
        ),
        1
    );
    for id in 4..(simple_live_danmaku::MAX_CHAT as u64 + 5) {
        assert_eq!(
            overlay.ingest(
                Duration::ZERO,
                1,
                &[message(id, "在线")],
                simple_live_danmaku::Screen::Hidden
            ),
            1
        );
    }
    assert_eq!(overlay.chat().len(), simple_live_danmaku::MAX_CHAT);
    assert_eq!(overlay.0.borrow().engine.queued(), 0);
    assert_eq!(
        overlay.ingest(
            Duration::ZERO,
            2,
            &batch,
            simple_live_danmaku::Screen::Colored
        ),
        0
    );
    assert!(overlay.chat().is_empty());
}

#[test]
fn ten_percent_of_a_400_dip_video_still_fits_one_regular_track() {
    let mut engine = Engine::default();
    engine.select(1);
    let message = Message {
        id: 1,
        images: None,
        user: None,
        generation: 1,
        at: Duration::ZERO,
        text: "滚动".into(),
        kind: simple_live_danmaku::Kind::Scroll,
        style: Default::default(),
        priority: 0,
    };
    let _ = engine.ingest_with_overlay(
        Duration::ZERO,
        &[message],
        simple_live_danmaku::Screen::Colored,
    );
    let view = Layout::new(992., 448., 1.75, 280., true).danmaku_viewport();
    assert_eq!(view.height, 400.);
    let prefs = Settings {
        area: 10,
        ..Default::default()
    };
    let rows = engine.frame(Duration::ZERO, 1, view, prefs, |_, _| 50.);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].y + rows[0].line_height <= 40.);
    assert_eq!(
        Layout::new(992., 448., 1., 0., false)
            .danmaku_viewport()
            .height,
        448.
    );
}

#[test]
fn ten_percent_area_still_scrolls_in_a_short_room_and_mini_with_top_margin() {
    use crate::room::Mode;
    let message = Message {
        id: 1,
        images: None,
        user: None,
        generation: 1,
        at: Duration::ZERO,
        text: "试播".into(),
        kind: simple_live_danmaku::Kind::Scroll,
        style: Default::default(),
        priority: 0,
    };
    for (mode, w, h, top) in [(Mode::Normal, 640., 360., 0), (Mode::Mini, 480., 302., 80)] {
        let prefs = Settings {
            top,
            area: 10,
            ..Default::default()
        }
        .for_mini(mode == Mode::Mini);
        let mut engine = Engine::default();
        engine.select(1);
        assert_eq!(
            engine.ingest(Duration::ZERO, std::slice::from_ref(&message)),
            1
        );
        let view = |dpi| Layout::for_window(w, h, dpi, 280., mode, true).danmaku_viewport();
        let frame = engine.frame(Duration::ZERO, 1, view(1.), prefs, |_, _| 50.);
        assert_eq!(frame.len(), 1, "{mode:?}");
        let start = frame[0].x;
        let at = Duration::from_secs(1);
        let frame = engine.frame(at, 1, view(1.75), prefs, |_, _| 50.);
        assert_eq!(frame.len(), 1);
        assert!(frame[0].x < start);
        assert_eq!(frame[0].y, f32::from(top));
        assert!(frame[0].y + frame[0].line_height <= view(1.75).height);
        assert_eq!(engine.counts().limited(), 0);
    }
}

#[test]
fn scrolling_advances_at_each_120hz_refresh_and_holds_on_pause() {
    let overlay = Overlay::new(3, 42);
    overlay.wide_fixture(1);
    let view = Layout::new(1024., 576., 1.75, 0., false).danmaku_viewport();
    let sample = |frame: u64| {
        let at = Duration::from_nanos(frame * 1_000_000_000 / 120);
        assert!(overlay.needs_frame(at, 1));
        let mut state = overlay.0.borrow_mut();
        let batch = state
            .engine
            .frame(at, 1, view, Settings::default(), |m, _| {
                m.text.chars().count() as f32 * 25.
            });
        batch
            .iter()
            .find(|d| d.message.kind == simple_live_danmaku::Kind::Scroll)
            .unwrap()
            .x
    };
    let start = sample(0);
    let step = start - sample(1);
    assert!(step > 0.);
    let mut previous = sample(1);
    for frame in 2..=120 {
        let x = sample(frame);
        assert!((previous - x - step).abs() < 0.001);
        assert_eq!(sample(frame), x);
        previous = x;
    }
}

#[test]
fn temporary_occlusion_does_not_reset_the_screen_queue() {
    let overlay = Overlay::new(8, 42);
    let view = Viewport {
        width: 992.,
        height: 624.,
        scale: 1.,
    };
    overlay
        .0
        .borrow_mut()
        .engine
        .frame(Duration::ZERO, 1, view, Settings::default(), |_, _| 50.);
    let revision = overlay.chat_revision();
    overlay.clear_visible();
    assert_eq!(overlay.0.borrow().engine.active().len(), 8);
    overlay.clear_screen();
    assert!(overlay.0.borrow().engine.active().is_empty());
    assert_eq!(overlay.chat_revision(), revision);
}

#[test]
fn count_successful_draws_and_clear_visible_without_erasing_peaks() {
    let overlay = Overlay::new(50, 42);
    for i in 1..=100 {
        overlay.0.borrow_mut().record(
            if i == 1 { 47 } else { 50 },
            Duration::from_micros(i * 25),
            Duration::ZERO,
            0,
        );
    }
    overlay.clear_visible();
    let s = overlay.stats();
    assert_eq!((s.frames, s.target_frames, s.drawn), (100, 99, 4997));
    assert_eq!((s.painted, s.peak_visible), (0, 50));
    assert_eq!((s.p50_us, s.p95_us, s.max_us), (1250, 2375, 2500));
}
