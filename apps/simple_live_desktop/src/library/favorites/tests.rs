use super::*;

fn fixture(start: usize, count: usize) -> Rows {
    (start..start + count)
        .map(|i| {
            (
                Room {
                    site: "huya".into(),
                    id: i.to_string(),
                    anchor: "示例".into(),
                    ..Default::default()
                },
                None,
            )
        })
        .collect()
}

#[test]
fn history_offline_and_covered_pages_do_not_start_probes() {
    assert!(eligible(&Page::Favorites, false, false));
    assert!(!eligible(&Page::History, false, false));
    assert!(!eligible(&Page::Favorites, true, false));
    assert!(!eligible(&Page::Favorites, false, true));
}

#[test]
fn imported_tags_follow_the_room_on_reorder_and_live_filter() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = simple_live_store::Store::open(dir.path().join("tags.db"))?;
    let data = serde_json::json!([
        {"siteId":"huya","roomId":"8","tag":"赛事"},
        {"siteId":"douyu","roomId":"8","tag":"音乐"},
        {"siteId":"huya","roomId":"7","tag":"全部"}
    ]);
    let plan = store.preview_data(data.to_string().as_bytes(), false)?;
    store.apply_exchange(plan, false)?;
    let version = store.favorite_version()?;
    store.record_watch(&store.favorites(0, 1)?[0])?;
    let db = Arc::new(Mutex::new(store));
    let stop = AtomicBool::new(false);
    let hub = AccountHub::new();
    let load = |page| list(db.clone(), &hub, 0, page, 1, 1, &stop).unwrap();
    let mut entries = load(Page::Favorites);
    let rows = &mut entries.library.as_mut().unwrap().rows;
    let mut status = vec![Status::Offline, Status::Live, Status::Offline];
    prioritize(rows, &mut status, None);
    let rows = &entries.library.as_ref().unwrap().rows;
    assert_eq!(entries.favorite_tag(&rows[0].0), Some("音乐"));
    assert_eq!(entries.favorite_tag(&rows[1].0), Some("赛事"));
    assert_eq!(entries.favorite_tag(&rows[2].0), None);
    assert!(load(Page::History).favorite_tags.is_empty());
    let filtered = Matches {
        version,
        number: 1,
        total: 1,
        offsets: vec![1],
    }
    .read(db.clone(), &stop)
    .unwrap();
    assert_eq!(filtered.favorite_tags.len(), 1);
    assert_eq!(filtered.favorite_tag(&rows[0].0), Some("音乐"));
    assert_eq!(filtered.favorite_tag(&rows[1].0), None);
    Ok(())
}

#[test]
fn prioritize_live_is_stable_and_moves_the_selected_row_with_its_status() {
    let mut rows = fixture(0, 5);
    let mut labels = vec![
        Status::Unknown,
        Status::Live,
        Status::Offline,
        Status::Live,
        Status::Unknown,
    ];
    let selected = prioritize(&mut rows, &mut labels, Some(2));
    assert_eq!(selected, Some(3));
    assert_eq!(labels[3], Status::Offline);
    assert_eq!(
        rows.iter().map(|(r, _)| r.id.as_str()).collect::<Vec<_>>(),
        ["1", "3", "0", "2", "4"]
    );
    assert_eq!(prioritize(&mut rows, &mut labels, selected), selected);
}

#[test]
fn stale_callbacks_cannot_annotate_a_reused_slot_or_poison_the_cache() {
    let mut state = Favorites::default();
    let rows = fixture(7, 1);
    let old = state.pending.begin();
    let (index, key) = state.plan(&rows, Instant::now()).remove(0);
    let fresh = state.pending.begin();
    assert!(!state.record(
        &old,
        Reply {
            index,
            key: key.clone(),
            status: Status::Live,
            preview: None,
        }
    ));
    assert_eq!(state.status(index), Status::Pending);
    assert!(state.cache.is_empty());
    assert!(state.record(
        &fresh,
        Reply {
            index,
            key,
            status: Status::Unknown,
            preview: None,
        }
    ));
    let now = Instant::now();
    assert!(state.plan(&rows, now).is_empty());
    assert_eq!(state.status(index), Status::Unknown);
    let mut other = rows.clone();
    other[0].0.site = "douyu".into();
    assert_eq!(state.plan(&other, now).len(), 1);
    assert_eq!(state.plan(&rows, now + CACHE_TTL).len(), 1);
    state.cancel();
    assert!(!state.current(&fresh));
    assert_eq!(state.status(index), Status::Unknown);
}

#[test]
fn douyin_login_switch_and_sign_out_expire_only_its_cached_status() {
    let hub = AccountHub::new();
    let mut state = Favorites::default();
    let mut rows = fixture(1, 2);
    rows[0].0.site = "douyin".into();
    let now = Instant::now();
    state.sync_douyin_session(&hub);
    let jobs = state.plan(&rows, now);
    state.remember(jobs[0].1.clone(), Status::Unknown);
    state.remember(jobs[1].1.clone(), Status::Live);
    for visitor in ["first", "second"] {
        let session = AccountSession::from_cookie(
            SiteId::Douyin,
            visitor.as_bytes().to_vec(),
            &AtomicBool::new(false),
        )
        .unwrap();
        hub.set_authenticated(session);
        state.sync_douyin_session(&hub);
        assert_eq!(state.plan(&rows, now).len(), 1);
        assert_eq!(state.labels, [Status::Pending, Status::Live]);
        state.remember(jobs[0].1.clone(), Status::Live);
        state.sync_douyin_session(&hub);
        assert!(state.plan(&rows, now).is_empty());
    }
    hub.sign_out(SiteId::Douyin);
    state.sync_douyin_session(&hub);
    assert_eq!(state.plan(&rows, now).len(), 1);
    assert_eq!(state.labels, [Status::Pending, Status::Live]);
}

#[test]
fn expired_batch_cancels_pending_requests_and_caches_unknown_without_a_retry() {
    let mut state = Favorites::default();
    let rows = fixture(1, 2);
    let token = state.pending.begin();
    let jobs = state.plan(&rows, Instant::now());
    assert!(state.record(
        &token,
        Reply {
            index: 0,
            key: jobs[0].1.clone(),
            status: Status::Live,
            preview: None,
        }
    ));
    state.complete(&rows);
    assert!(token.load(Ordering::Acquire));
    assert_eq!(state.labels, [Status::Live, Status::Unknown]);
    assert!(!state.record(
        &token,
        Reply {
            index: 1,
            key: jobs[1].1.clone(),
            status: Status::Live,
            preview: None,
        }
    ));
    assert!(state.plan(&rows, Instant::now()).is_empty());
    assert_eq!(state.labels, [Status::Live, Status::Unknown]);
    assert_eq!(state.plan(&rows, Instant::now() + CACHE_TTL).len(), 2);
}

#[test]
fn refresh_coalesces_pending_work_and_only_evicts_the_requested_page() {
    let mut state = Favorites::default();
    let rows = fixture(1, 2);
    let token = state.pending.begin();
    state.plan(&rows, Instant::now());
    let now = Instant::now();
    assert!(state.begin_refresh(now));
    assert!(state.current(&token));
    assert!(!state.begin_refresh(now + Duration::from_millis(500)));
    state.complete(&rows);
    assert!(state.begin_refresh(now + Duration::from_secs(1)));
    assert_eq!(state.plan(&fixture(1, 1), now).len(), 1);
    assert!(state.plan(&fixture(2, 1), now).is_empty());
}

#[test]
fn same_count_replacements_are_rejected_between_batches() {
    let mut scan = Scan::new(1, 61, 12);
    scan.append(fixture(0, 60), &[Status::Offline; 60]);
    let mut page = LibraryPage {
        number: 2,
        total: 61,
        rows: fixture(60, 1),
        favorite_version: Some(12),
    };
    assert!(scan.accepts(&page));
    page.favorite_version = Some(14);
    assert!(!scan.accepts(&page));
    page.favorite_version = None;
    assert!(!scan.accepts(&page));
}

#[test]
fn live_filter_distinguishes_unchecked_and_unknown_from_offline() {
    let mut state = Favorites {
        scan: Some(Scan::new(1, 61, 1)),
        ..Default::default()
    };
    let scan = state.scan.as_mut().unwrap();
    let mut labels = vec![Status::Offline; 60];
    labels[0] = Status::Unknown;
    scan.append(fixture(0, 60), &labels);
    assert_eq!(scan.progress(), "已查 60/61 · 1 个状态未知");
    assert!(matches!(state.shortcut(), Command::NextBatch));
    let scan = state.scan.as_mut().unwrap();
    let mut rest = fixture(60, 1);
    rest[0].0.site = "douyin".into();
    scan.append(rest, &[Status::Live]);
    assert_eq!(scan.window(1, 1).offsets, [60]);
    assert_eq!(scan.progress(), "已查 61/61 · 1 个状态未知");
    assert!(matches!(state.shortcut(), Command::All));
}

#[test]
fn scan_retains_one_mask_per_batch_and_only_resolves_visible_matches() {
    let mut scan = Scan::new(2, 121, 1);
    let mut labels = vec![Status::Live; 60];
    labels[0] = Status::Unknown;
    assert_eq!(scan.next(), Some(1));
    scan.append(fixture(0, 60), &labels);
    assert_eq!((scan.checked, scan.unknown, scan.hits), (60, 1, 59));
    assert_eq!(scan.next(), Some(2));
    assert_eq!(scan.window(1, 1).offsets.len(), 59);
    labels[0] = Status::Offline;
    scan.append(fixture(60, 60), &labels);
    assert_eq!(scan.window(1, 1).offsets[59], 61);
    assert_eq!(scan.next(), Some(3));
    scan.append(fixture(120, 1), &[Status::Live]);
    let second = scan.window(2, 1);
    assert_eq!(second.offsets[0], 62);
    assert_eq!(second.offsets[58], 120);
    assert_eq!(scan.masks.len(), 3);
    assert_eq!((scan.checked, scan.unknown, scan.hits), (121, 1, 119));
    assert_eq!(scan.next(), None);
}

#[test]
fn scrolling_requests_only_one_new_batch_but_ranks_live_across_all_loaded_rows() {
    let mut state = Favorites::default();
    let mut rows = fixture(1, 180);
    state.focus_batch(Load::Later, 0, rows.len());
    let jobs = state.plan(&rows, Instant::now());
    assert_eq!(jobs.len(), LIBRARY_PAGE_SIZE);
    assert_eq!(jobs[0].0, 120);
    state.mark_unfinished();
    state.labels[123] = Status::Live;
    assert_eq!(prioritize(&mut rows, &mut state.labels, Some(123)), Some(0));
    assert_eq!(rows[0].0.id, "124");
    assert_eq!(rows[1].0.id, "1");
    assert_eq!(rows[123].0.id, "123");
    assert_eq!(rows[124].0.id, "125");
}

#[test]
fn partial_reorder_keeps_inflight_slots_and_final_order_is_stable() {
    let mut rows = fixture(1, 123);
    let mut labels = vec![Status::Offline; rows.len()];
    for i in [2, 59, 62, 120] {
        labels[i] = Status::Live;
    }
    labels[60] = Status::Pending;
    labels[119] = Status::Pending;
    let selected = prioritize(&mut rows, &mut labels, Some(62));
    assert_eq!(rows[60].0.id, "61");
    assert_eq!(rows[119].0.id, "120");
    assert_eq!(rows[selected.unwrap()].0.id, "63");
    labels[60] = Status::Live;
    labels[119] = Status::Unknown;
    assert_eq!(prioritize(&mut rows, &mut labels, selected), Some(3));
    assert_eq!(
        rows[..5]
            .iter()
            .map(|(r, _)| r.id.as_str())
            .collect::<Vec<_>>(),
        ["3", "60", "61", "63", "121"]
    );
    let remaining = rows[5..]
        .iter()
        .map(|(r, _)| r.id.parse::<usize>().unwrap());
    assert!(remaining.is_sorted());
    assert_eq!(
        rows[labels.iter().position(|&s| s == Status::Unknown).unwrap()]
            .0
            .id,
        "120"
    );
}

#[test]
fn reordered_anchor_survives_eviction_and_preserves_top_unless_prepending() {
    use super::super::{Target, View};
    let mut list = LibraryPage {
        number: 2,
        total: 240,
        rows: fixture(61, 180),
        favorite_version: Some(3),
    };
    let mut view = View {
        first: 120,
        anchor: Some(Target::new(false, &list.rows[60].0)),
        selected: None,
        selected_visible: false,
    };
    let mut labels = vec![Status::Offline; list.rows.len()];
    labels[175] = Status::Live;
    prioritize(&mut list.rows, &mut labels, None);
    assert_eq!(view.shift(&Page::Favorites, &list, -60, false), -59);
    view.first = 0;
    assert_eq!(view.shift(&Page::Favorites, &list, 60, false), 0);
    assert_eq!(view.shift(&Page::Favorites, &list, 60, true), 61);
    list.rows.remove(61);
    assert_eq!(view.shift(&Page::Favorites, &list, 60, true), 60);
}

#[test]
fn recheck_keeps_showing_the_last_confirmed_status_and_failure_does_not_erase_it() {
    let mut state = Favorites::default();
    let rows = fixture(1, 2);
    let now = Instant::now();
    let jobs = state.plan(&rows, now);
    state.remember(jobs[0].1.clone(), Status::Offline);
    state.remember(jobs[1].1.clone(), Status::Live);
    // 离开页面再返回，缓存过期后仍需重查，但界面不退回查询中。
    state.reset();
    assert_eq!(state.shown(1, &rows[1].0), Status::Live);
    let later = Instant::now() + CACHE_TTL;
    let token = state.pending.begin();
    assert_eq!(state.plan(&rows, later).len(), 2);
    assert_eq!(state.status(1), Status::Pending);
    assert_eq!(state.shown(0, &rows[0].0), Status::Offline);
    assert_eq!(state.shown(1, &rows[1].0), Status::Live);
    state.record(
        &token,
        Reply {
            index: 1,
            key: jobs[1].1.clone(),
            status: Status::Unknown,
            preview: None,
        },
    );
    state.complete(&rows);
    assert_eq!(state.labels, [Status::Offline, Status::Live]);
    // 长时间无法确认时不再沿用旧结果。
    state.recall(&rows, Instant::now() + KNOWN_TTL);
    assert_eq!(state.labels, [Status::Unknown, Status::Unknown]);
}

#[test]
fn batch_interrupted_by_scrolling_is_backfilled_once_per_cycle() {
    let mut state = Favorites::default();
    let rows = fixture(1, 61);
    state.pending.begin();
    let first = state.plan(&rows[..60].to_vec(), Instant::now());
    state.remember(first[0].1.clone(), Status::Live);
    // 第 61 间加载后只查新批，前一批余下的 59 间被取消。
    let cycle = Instant::now();
    state.cycle = Some(cycle);
    state.pending.begin();
    state.focus_batch(Load::Later, 0, rows.len());
    assert_eq!(state.plan(&rows, cycle).len(), 1);
    assert_eq!(state.shown(1, &rows[1].0), Status::Pending);
    state.complete(&rows);
    assert!(state.unfinished(&rows));
    state.backfill = true;
    assert_eq!(state.plan(&rows, cycle).len(), 59);
    state.complete(&rows);
    assert!(!state.unfinished(&rows));
    state.stopped = true;
    state.cache.clear();
    assert!(!state.unfinished(&rows));
}
