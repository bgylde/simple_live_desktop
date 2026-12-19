use super::*;

fn image(side: u32) -> Image {
    rectangle([side; 2])
}

fn rectangle([w, h]: [u32; 2]) -> Image {
    Arc::new(RenderImage::new([Frame::new(image::RgbaImage::new(w, h))]))
}

fn next(cache: &mut Cache) {
    cache.end_frame();
    assert!(cache.begin_frame());
    assert!(!cache.begin_frame());
}

#[test]
fn first_images_share_one_frame_request_and_cached_scroll_does_not_replay() {
    let mut cache = Cache::default();
    let start = Instant::now();
    let target = Target::Cover([48; 2]);
    next(&mut cache);
    for key in ["a", "b"] {
        assert!(cache.lookup(key, target, start).1);
        let ticket = cache.queue(key);
        cache.complete((ticket, target, Some(image(48))), start, |_| panic!());
    }
    assert_eq!(cache.opacity("a", start, false), (0., true));
    assert_eq!(cache.opacity("b", start, false), (0., false));
    next(&mut cache);
    let halfway = start + FADE / 2;
    assert_eq!(cache.opacity("a", halfway, false), (0.5, true));
    assert_eq!(cache.opacity("a", halfway, false), (0.5, false));
    next(&mut cache);
    // 离屏期间动画自然结束。重新进入视口和同图重解时都不再调度。
    next(&mut cache);
    let end = start + FADE;
    assert!(cache.lookup("a", target, end).0.is_some());
    assert_eq!(cache.opacity("a", end, false), (1., false));
    next(&mut cache);
    let large = Target::Cover([96; 2]);
    assert!(cache.lookup("a", large, end).1);
    let ticket = cache.queue("a");
    cache.complete((ticket, large, Some(image(96))), end, |_| {});
    assert_eq!(cache.decoded, 3);
    assert_eq!(cache.opacity("a", end, false), (1., false));
}

#[test]
fn reduced_motion_finishes_visible_fades_immediately() {
    let mut cache = Cache::default();
    let start = Instant::now();
    let target = Target::Contain([48; 2]);
    next(&mut cache);
    assert!(cache.lookup("icon", target, start).1);
    let ticket = cache.queue("icon");
    cache.complete((ticket, target, Some(image(48))), start, |_| panic!());
    assert_eq!(cache.opacity("icon", start, true), (1., false));
    next(&mut cache);
    assert_eq!(cache.opacity("icon", start + FADE / 2, false), (1., false));
}

#[test]
fn directory_grid_roundtrips_decode_only_newly_visible_cards() {
    // 175% DPI 下，1030 DIP 四列可见 12 张，1440 DIP 六列单张反而略小。
    let normal = Target::Cover([405, 261]);
    let wide = Target::Cover([384, 247]);
    let now = Instant::now();
    for count in [15, 30] {
        let mut cache = Cache::default();
        for (visible, target) in [(12, normal), (count, wide), (12, normal), (count, wide)] {
            next(&mut cache);
            for i in 0..visible {
                let name = format!("card-{i}");
                let (image, load) = cache.lookup(&name, target, now);
                if load {
                    assert!(image.is_none());
                    let key = cache.queue(&name);
                    cache.complete(
                        (key, target, Some(rectangle(target.bounds()))),
                        now,
                        |_| panic!(),
                    );
                } else {
                    assert!(image.is_some());
                }
            }
            assert_eq!(
                cache.reserved,
                (0..visible)
                    .map(|i| { if i < 12 { normal.cost() } else { wide.cost() } })
                    .sum::<usize>()
            );
        }
        assert_eq!(cache.decoded, count);
        assert_eq!(cache.evictions, 0);
        assert!(cache.peak <= PIXEL_LIMIT);
        next(&mut cache);
        assert!(cache.lookup("card-0", wide, now + TTL).1);
    }
}

#[test]
fn inflight_resize_accepts_only_compatible_images_within_remaining_budget() {
    let now = Instant::now();
    let normal = Target::Cover([408, 261]);
    let wide = Target::Cover([387, 247]);
    for enough in [true, false] {
        let mut cache = Cache::default();
        next(&mut cache);
        assert!(cache.lookup("a", normal, now).1);
        let key = cache.queue("a");
        next(&mut cache);
        assert!(!cache.lookup("a", wide, now).1);
        if !enough {
            cache.reserved = PIXEL_LIMIT;
        }
        cache.complete(
            (key, normal, Some(rectangle(normal.bounds()))),
            now,
            |_| panic!(),
        );
        assert_eq!(
            cache.reserved,
            if enough { normal.cost() } else { PIXEL_LIMIT }
        );
        assert_eq!(cache.entries.contains_key("a"), enough);
        assert!(cache.pending.is_empty());
    }
}

#[test]
fn cooldown_does_not_show_a_failed_replacement_in_the_wrong_crop() {
    let now = Instant::now();
    let square = Target::Cover([160; 2]);
    let landscape = Target::Cover([160, 90]);
    let mut cache = Cache::default();
    next(&mut cache);
    assert!(cache.lookup("a", square, now).1);
    let key = cache.queue("a");
    let first = image(160);
    cache.complete((key, square, Some(first.clone())), now, |_| panic!());
    next(&mut cache);
    assert_eq!(cache.lookup("a", landscape, now), (None, true));
    let key = cache.queue("a");
    cache.complete((key, landscape, None), now, |_| panic!());
    next(&mut cache);
    assert_eq!(cache.lookup("a", landscape, now), (None, false));
    next(&mut cache);
    assert_eq!(cache.lookup("a", square, now), (Some(first), false));
}

#[test]
fn replacement_is_single_flight_and_failed_load_has_a_cooldown() {
    let now = Instant::now();
    let small = Target::Cover([48; 2]);
    let large = Target::Cover([96; 2]);
    let mut cache = Cache::default();
    next(&mut cache);
    assert_eq!(cache.lookup("a", small, now), (None, true));
    let a = cache.queue("a");
    assert_eq!(cache.lookup("a", small, now), (None, false));
    let first = image(48);
    cache.complete((a, small, Some(first.clone())), now, |_| panic!());
    assert_eq!(cache.lookup("a", small, now), (Some(first.clone()), false));
    next(&mut cache);
    assert_eq!(cache.lookup("a", large, now), (Some(first.clone()), true));
    let a = cache.queue("a");
    let mut dropped = Vec::new();
    cache.complete((a, large, Some(image(96))), now, |v| dropped.push(v));
    assert_eq!(dropped, [first]);
    assert_eq!(cache.bytes, 96 * 96 * 4);
    assert!(cache.lookup("a", Target::Contain([96; 2]), now).1);
    assert!(cache.lookup("b", small, now).1);
    let b = cache.queue("b");
    cache.complete((b, small, None), now, |_| panic!());
    assert!(!cache.lookup("b", large, now).1);
    assert!(cache.lookup("b", large, now + Duration::from_secs(60)).1);
    cache.clear(|v| dropped.push(v));
    assert_eq!((dropped.len(), cache.bytes), (2, 0));
}

#[test]
fn protects_visible_images_and_evicts_cold_pixels_by_byte_cost() {
    let mut cache = Cache::default();
    let start = Instant::now();
    let target = Target::Cover([1024; 2]);
    let mut dropped = Vec::new();
    next(&mut cache);
    for i in 0..6 {
        let name = i.to_string();
        let now = start + Duration::from_millis(i);
        assert!(cache.lookup(&name, target, now).1);
        let key = cache.queue(&name);
        cache.complete((key, target, Some(image(1024))), now, |_| panic!());
    }
    assert_eq!(cache.bytes, PIXEL_LIMIT);
    let now = start + Duration::from_secs(1);
    assert_eq!(cache.lookup("7", target, now), (None, false));
    next(&mut cache);
    assert!(cache.lookup("0", target, now).0.is_some());
    assert!(cache.lookup("7", target, now).1);
    let key = cache.queue("7");
    cache.complete((key, target, Some(image(1024))), now, |v| dropped.push(v));
    assert_eq!(cache.peak, PIXEL_LIMIT);
    assert_eq!(dropped.len(), 1);
    assert!(cache.entries.contains_key("0"));
    assert!(!cache.entries.contains_key("1"));
}

#[test]
fn a_late_success_or_failure_cannot_replace_a_requeued_cover() {
    let mut cache = Cache::default();
    let now = Instant::now();
    let target = Target::Cover([48; 2]);
    for old in [Some(image(48)), None] {
        next(&mut cache);
        assert!(cache.lookup("a", target, now).1);
        let stale = cache.queue("a");
        next(&mut cache);
        // 空视口可能是设置页或播放器。回到同一地址必须允许重新排队。
        next(&mut cache);
        assert!(cache.pending.is_empty());
        assert!(cache.lookup("a", target, now).1);
        let current = cache.queue("a");
        cache.complete((stale, target, old), now, |_| panic!());
        assert_eq!(cache.lookup("a", target, now), (None, false));
        assert_eq!(cache.pending.len(), 1);
        let latest = image(48);
        cache.complete((current, target, Some(latest.clone())), now, |_| panic!());
        assert_eq!(cache.lookup("a", target, now), (Some(latest), false));
        cache.clear(|_| {});
    }
}

#[test]
fn a_shared_pending_cover_survives_reflow_and_only_the_hidden_one_is_cancelled() {
    let now = Instant::now();
    let target = Target::Cover([48; 2]);
    let mut cache = Cache::default();
    next(&mut cache);
    for key in ["still", "gone"] {
        assert!(cache.lookup(key, target, now).1);
    }
    let kept = cache.queue("still");
    let mut gone = cache.queue("gone");
    next(&mut cache);
    assert!(!cache.lookup("still", target, now).1);
    cache.end_frame();
    assert_eq!(
        gone.cancel.try_recv(),
        Err(oneshot::error::TryRecvError::Closed)
    );
    assert_eq!(cache.pending.len(), 1);
    cache.complete((kept, target, Some(image(48))), now, |_| panic!());
    assert!(cache.lookup("still", target, now).0.is_some());
}

#[test]
fn scrolled_away_results_and_obsolete_larger_targets_are_discarded() {
    let mut cache = Cache::default();
    let now = Instant::now();
    let target = Target::Cover([120; 2]);
    next(&mut cache);
    assert!(cache.lookup("a", target, now).1);
    let a = cache.queue("a");
    assert!(cache.lookup("b", target, now).1);
    let b = cache.queue("b");
    next(&mut cache);
    assert!(!cache.lookup("a", Target::Cover([60; 2]), now).1);
    for key in [a, b] {
        cache.complete((key, target, Some(image(120))), now, |_| panic!());
    }
    assert!(cache.entries.is_empty() && cache.pending.is_empty());
}

#[test]
fn source_data_reuses_only_recent_bounded_responses() {
    let mut cache = Originals::default();
    let now = Instant::now();
    let make_key = |i| Arc::<str>::from(format!("directory-{i:016x}"));
    for i in 0..17 {
        cache.put(
            make_key(i),
            vec![0; 256 * 1024].into(),
            now + Duration::from_millis(i),
        );
    }
    assert_eq!(cache.bytes, SOURCE_LIMIT);
    assert!(cache.get(&make_key(0), now).is_none());
    assert!(cache.get(&make_key(1), now).is_some());
    assert!(
        cache
            .get(&make_key(1), now + TTL + Duration::from_secs(1))
            .is_none()
    );
}
