use super::*;

fn saved(site: usize, page: Page) -> Saved {
    Saved {
        route: Route { site, page },
        data: Snapshot::Cards(Box::new(Cards {
            expires: Instant::now() + LIST_TTL,
            first: 2,
            entries: Entries::default(),
            selected: Some(5),
            scroll: UniformListScrollHandle::new(),
            grid: None,
            pending_top: None,
            error: None,
            retry: None,
        })),
    }
}

fn cards(data: &mut Snapshot) -> &mut Cards {
    match data {
        Snapshot::Cards(cards) => cards,
        Snapshot::Position(_) => panic!("快照已过期"),
    }
}

#[test]
fn failed_library_extension_preserves_rows_direction_and_remaining_backoff() {
    let mut catalog = Catalog::default();
    let now = Instant::now();
    let entries = Entries {
        more: true,
        library: Some(simple_live_store::LibraryPage {
            number: 2,
            total: 121,
            rows: (61..=120)
                .map(|id| {
                    (
                        simple_live_store::Room {
                            site: "huya".into(),
                            id: id.to_string(),
                            ..Default::default()
                        },
                        None,
                    )
                })
                .collect(),
            favorite_version: None,
        }),
        ..Default::default()
    };
    for (load, request) in [(Load::Earlier, (1, 2)), (Load::Later, (2, 2))] {
        catalog.backoff(load, now);
        assert_eq!(entries.len(), 60);
        assert_eq!(entries.room_key(0), Some(("huya", "61")));
        let retry = catalog.retry_direction(catalog.epoch, &entries, 2).unwrap();
        assert!(retry == load);
        assert_eq!(entries.request(2, retry), request);
        assert_eq!(
            catalog.take_retry_delay(retry, now + Duration::from_secs(1)),
            Duration::from_secs(2)
        );
        assert!(
            catalog
                .retry_direction(catalog.epoch, &entries, 2)
                .is_none()
        );
    }
    let stale = catalog.epoch;
    catalog.reset();
    catalog.backoff(Load::Later, now);
    assert!(catalog.retry_direction(stale, &entries, 2).is_none());
    assert_eq!(
        catalog.take_retry_delay(Load::Later, now + Duration::from_secs(4)),
        Duration::ZERO
    );
}

#[test]
fn positions_are_isolated_by_site_and_search_and_bound_in_memory() {
    let mut catalog = Catalog::default();
    for site in 0..SITES.len() {
        for page in [Page::Home, Page::Categories] {
            let mut item = saved(site, page);
            cards(&mut item.data)
                .scroll
                .0
                .borrow()
                .base_handle
                .set_offset(point(px(0.), px(-80. * site as f32)));
            cards(&mut item.data).selected = Some(site);
            catalog.store(item);
        }
    }
    for i in 0..30 {
        let item = saved(0, Page::Search(i.to_string()));
        catalog.push(item.route.clone());
        catalog.store(item);
    }
    assert_eq!(catalog.saved.len(), 2 * SITES.len() + DETAIL_LIMIT);
    assert_eq!(catalog.back.len(), BACK_LIMIT);
    assert!(
        catalog
            .take(&saved(0, Page::Search("0".into())).route)
            .is_none()
    );
    assert!(
        catalog
            .take(&saved(1, Page::Search("29".into())).route)
            .is_none()
    );
    assert!(
        catalog
            .take(&saved(0, Page::Search("29".into())).route)
            .is_some()
    );
    for site in 0..SITES.len() {
        let mut data = catalog.take(&saved(site, Page::Home).route).unwrap();
        let item = cards(&mut data);
        assert_eq!(item.selected, Some(site));
        assert_eq!(item.first, 2);
        assert_eq!(
            item.scroll.0.borrow().base_handle.offset().y,
            px(-80. * site as f32)
        );
    }
}

#[test]
fn reflow_keeps_the_top_card_visible_across_changes_of_columns_and_height() {
    let wide = Grid {
        columns: 5,
        pitch: 180.,
    };
    let narrow = Grid {
        columns: 3,
        pitch: 200.,
    };
    assert_eq!(wide.reflow(0., narrow), 0.);
    // 顶部原先是第 4 行的第 16 张卡，缩窄后仍显示它，行内已滚动一半。
    assert_eq!(wide.reflow(3.5 * 180., narrow), 5.5 * 200.);
}

#[test]
fn offline_directory_covers_append_end_and_cancellation() {
    let stop = AtomicBool::new(false);
    let mut entries = Catalog::fixture_entries(0, Page::Search("模拟".into()), 1, &stop).unwrap();
    for n in 2..=3 {
        assert!(entries.more);
        let next = Catalog::fixture_entries(0, Page::Search("模拟".into()), n, &stop).unwrap();
        let before = entries.len();
        let mut first = 1;
        assert_eq!(entries.merge(&mut first, Load::Later, next), 0);
        assert_eq!(entries.len() - before, 31);
    }
    assert_eq!(entries.len(), 94);
    assert!(!entries.more);
    stop.store(true, Ordering::Release);
    assert!(Catalog::fixture_entries(0, Page::Home, 1, &stop).is_err());
}

#[test]
fn navigation_evicts_stale_lists_without_sleeping_or_extending_deadlines() {
    let mut catalog = Catalog::default();
    let mut stale = saved(0, Page::Home);
    let mut fresh = saved(1, Page::Home);
    let deadline = cards(&mut fresh.data).expires;
    let site = fresh.route.clone();
    cards(&mut stale.data).expires = Instant::now();
    catalog.store(fresh);
    catalog.store(stale);
    assert_eq!(cards(&mut catalog.take(&site).unwrap()).expires, deadline);
    assert!(catalog.saved.is_empty());
}

#[test]
fn switching_to_the_oldest_detail_does_not_evict_it() {
    let mut catalog = Catalog::default();
    for n in 0..DETAIL_LIMIT {
        catalog.store(saved(0, Page::Search(n.to_string())));
    }
    let target = saved(0, Page::Search("0".into())).route;
    let leaving = saved(0, Page::Search("合成".into()));
    assert!(catalog.swap(&target, Some(leaving)).is_some());
    assert_eq!(catalog.saved.len(), DETAIL_LIMIT);
    assert!(catalog.saved.iter().all(|item| item.route != target));
}

#[test]
fn switching_before_layout_preserves_anchor_but_never_selects_another_site() {
    let mut slot = saved(0, Page::Home);
    let data = cards(&mut slot.data);
    data.entries = Catalog::fixture_entries(0, Page::Home, 5, &AtomicBool::new(false)).unwrap();
    data.pending_top = Some((15, 0.25));
    data.selected = Some(16);
    let mark = data.bookmark().unwrap();
    assert_eq!(mark.page, 5);
    assert_eq!(mark.fraction, 0.25);
    data.entries.rooms.swap(15, 7);
    assert_eq!(mark.locate(&data.entries), Some((7, Some(16))));
    data.entries.rooms[16].site = "huya".into();
    assert_eq!(mark.locate(&data.entries), Some((7, None)));
}

#[test]
fn expired_search_releases_the_list_and_relocates_after_reordering() {
    let mut catalog = Catalog::default();
    let mut slot = saved(2, Page::Search("合成".into()));
    let route = slot.route.clone();
    let entry = cards(&mut slot.data);
    let scroll = std::rc::Rc::downgrade(&entry.scroll.0);
    let stop = AtomicBool::new(false);
    let batch = |n| Catalog::fixture_entries(2, route.page.clone(), n, &stop).unwrap();
    entry.first = 1;
    entry.entries = batch(1);
    entry.entries.merge(&mut entry.first, Load::Later, batch(2));
    entry.grid = Some(Grid {
        columns: 4,
        pitch: 200.,
    });
    entry
        .scroll
        .0
        .borrow()
        .base_handle
        .set_offset(point(px(0.), px(-1850.)));
    entry.selected = Some(37);
    let deadline = entry.expires;
    catalog.store(slot);
    catalog.expire(deadline);
    assert!(scroll.upgrade().is_none());
    let Some(Snapshot::Position(mark)) = catalog.take(&route) else {
        panic!()
    };
    assert_eq!(mark.page, 2);
    let mut reloaded = batch(2);
    // 第二页的第一条此前已在第一页展示，独立取第二页时本批内下标改变。
    assert_eq!(mark.locate(&reloaded), Some((5, Some(6))));
    reloaded.rooms.swap(5, 13);
    assert_eq!(mark.locate(&reloaded), Some((13, Some(6))));
    catalog.pending_top = Some((13, mark.fraction));
    let handle = UniformListScrollHandle::new();
    assert_eq!(catalog.layout(&handle, 3, 160.), 4);
    assert_eq!(handle.0.borrow().base_handle.offset().y, px(-680.));
    assert!(catalog.pending_top.is_none());
    reloaded.rooms.truncate(3);
    assert_eq!(mark.locate(&reloaded), Some((2, None)));
    assert_eq!(mark.locate(&Entries::default()), None);
}

#[test]
fn expired_home_uses_the_source_batch_after_eviction_and_prepend() {
    let mut slot = saved(0, Page::Home);
    let entry = cards(&mut slot.data);
    let stop = AtomicBool::new(false);
    let batch = |n| Catalog::fixture_entries(0, Page::Home, n, &stop).unwrap();
    entry.first = 1;
    entry.entries = batch(1);
    entry.grid = Some(Grid {
        columns: 4,
        pitch: 200.,
    });
    for n in 2..=12 {
        entry.entries.merge(&mut entry.first, Load::Later, batch(n));
    }
    for _ in 0..3 {
        assert_eq!(
            (entry.first, entry.entries.last_page, entry.entries.len()),
            (5, 12, 248)
        );
        let shift = entry
            .entries
            .merge(&mut entry.first, Load::Earlier, batch(4));
        assert_eq!(shift, 32);
        assert_eq!(
            (entry.first, entry.entries.last_page, entry.entries.len()),
            (4, 11, 249)
        );
        entry.selected = Some(36);
        entry
            .scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(-1850.)));
        let mark = entry.bookmark().unwrap();
        assert_eq!(mark.page, 5);
        assert_eq!(mark.locate(&batch(5)), Some((5, Some(5))));
        let shift = entry
            .entries
            .merge(&mut entry.first, Load::Later, batch(12));
        assert_eq!(shift, -32);
    }
}

#[test]
fn reverse_scroll_keeps_committed_favorite_results() {
    use Load::*;
    assert!(!Home::cancel_preload(Some(Later), Earlier, true));
    assert!(Home::cancel_preload(Some(Later), Earlier, false));
    assert!(Home::cancel_preload(Some(Earlier), Later, true));
    assert!(!Home::cancel_preload(Some(Replace), Earlier, false));
    assert!(!Home::cancel_preload(Some(Later), Later, false));
}

#[test]
fn append_keeps_anchor_but_invalidates_the_old_scroll_limit_until_layout() {
    let mut catalog = Catalog::default();
    let scroll = UniformListScrollHandle::new();
    catalog.layout(&scroll, 4, 207.);
    scroll
        .0
        .borrow()
        .base_handle
        .set_offset(point(px(0.), px(-965.)));
    let epoch = catalog.epoch;
    catalog.shift(&scroll, 0);
    assert!(catalog.awaiting_layout);
    assert_eq!(catalog.epoch, epoch);
    assert_eq!(catalog.layout(&scroll, 4, 207.), 4);
    assert!(!catalog.awaiting_layout);
    assert_eq!(scroll.0.borrow().base_handle.offset().y, px(-965.));
    catalog.shift(&scroll, -31);
    assert!(catalog.awaiting_layout);
    catalog.reset();
    assert!(!catalog.awaiting_layout);
}

#[test]
fn explicit_search_discards_only_this_query_across_all_sites() {
    let mut catalog = Catalog::default();
    let query = Page::Search("再次查找".into());
    let other = saved(0, Page::Search("另一个词".into()));
    let unrelated = other.route.clone();
    catalog.store(other);
    catalog.store(saved(0, Page::Home));
    for site in [1, 2] {
        catalog.store(saved(site, query.clone()));
    }
    catalog.discard_query(&query);
    assert_eq!(catalog.saved.len(), 2);
    assert!(catalog.take(&unrelated).is_some());
    assert!(catalog.take(&saved(0, Page::Home).route).is_some());
}
