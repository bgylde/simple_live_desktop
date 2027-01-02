use super::*;
use std::sync::{atomic::AtomicUsize, mpsc as channel};

fn job(index: usize, site: usize) -> (usize, Key) {
    (
        index,
        Key {
            site,
            id: index.to_string(),
        },
    )
}

#[test]
fn at_most_three_active_and_old_work_is_not_published() {
    let (tx, rx) = channel::channel();
    let live = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let seen = peak.clone();
    let pool = Pool::start(
        Duration::ZERO,
        Arc::new(move |key, stop| {
            let running = live.fetch_add(1, Ordering::AcqRel) + 1;
            seen.fetch_max(running, Ordering::AcqRel);
            let _ = tx.send(key.id.clone());
            let started = Instant::now();
            while key.site == 0
                && !stop.load(Ordering::Acquire)
                && started.elapsed() < Duration::from_secs(3)
            {
                thread::sleep(Duration::from_millis(1));
            }
            live.fetch_sub(1, Ordering::AcqRel);
            Ok(FollowPreview {
                live: true,
                ..Default::default()
            })
        }),
    )
    .unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut old = pool.submit(
        (0..LIBRARY_PAGE_SIZE).map(|n| job(n, 0)).collect(),
        cancel.clone(),
    );
    for _ in 0..WORKERS {
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
    }
    assert_eq!(peak.load(Ordering::Acquire), WORKERS);
    cancel.store(true, Ordering::Release);
    let mut fresh = pool.submit(vec![job(101, 1)], Arc::default());
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "101");
    assert!(old.blocking_recv().is_none());
    assert_eq!(fresh.blocking_recv().unwrap().status, Status::Live);
    assert!(fresh.blocking_recv().is_none());
    assert!(peak.load(Ordering::Acquire) <= WORKERS);
}

#[test]
fn cooldown_blocks_only_restricted_site_and_failures_are_unknown() {
    let calls = Arc::new(AtomicUsize::new(0));
    let attempts = calls.clone();
    let pool = Pool::start(
        Duration::ZERO,
        Arc::new(move |key, _| {
            attempts.fetch_add(1, Ordering::Relaxed);
            match key.site {
                0 => Err(SiteError::RateLimited),
                1 => Err(SiteError::Timeout),
                2 => Ok(FollowPreview {
                    live: false,
                    ..Default::default()
                }),
                _ => Err(SiteError::Malformed),
            }
        }),
    )
    .unwrap();
    let mut first = pool.submit(vec![job(0, 0)], Arc::default());
    assert_eq!(first.blocking_recv().unwrap().status, Status::Unknown);
    let mut next = pool.submit((0..4).map(|site| job(site, site)).collect(), Arc::default());
    let mut statuses = [Status::Pending; 4];
    while let Some(reply) = next.blocking_recv() {
        statuses[reply.index] = reply.status;
    }
    assert_eq!(
        statuses,
        [
            Status::Unknown,
            Status::Unknown,
            Status::Offline,
            Status::Unknown
        ]
    );
    assert_eq!(calls.load(Ordering::Relaxed), 4);
}

#[test]
fn only_consecutive_transient_failures_trigger_backoff_and_never_shorten_cooldown() {
    let now = Instant::now();
    let mut health = SiteHealth {
        blocked_until: now,
        failures: 0,
    };
    for _ in 1..FAILURE_LIMIT {
        assert_eq!(
            health.observe::<FollowPreview>(&Err(SiteError::Timeout), now),
            Status::Unknown
        );
    }
    assert_eq!(health.blocked_until, now);
    assert_eq!(
        health
            .observe_preview(
                Ok(FollowPreview {
                    live: false,
                    ..Default::default()
                }),
                now
            )
            .0,
        Status::Offline
    );
    for _ in 1..FAILURE_LIMIT {
        health.observe::<FollowPreview>(&Err(SiteError::Network), now);
    }
    assert_eq!(health.blocked_until, now);
    health.observe::<FollowPreview>(&Err(SiteError::Timeout), now);
    assert_eq!(health.blocked_until, now + BACKOFF);
    health.observe::<FollowPreview>(&Err(SiteError::RateLimited), now);
    for _ in 0..FAILURE_LIMIT {
        health.observe::<FollowPreview>(&Err(SiteError::Timeout), now);
    }
    assert_eq!(health.blocked_until, now + COOLDOWN);
}

#[test]
fn dispatch_is_paced_and_each_user_batch_is_bounded() {
    let gap = Duration::from_millis(2);
    let pool = Pool::start(
        gap,
        Arc::new(|_, _| {
            Ok(FollowPreview {
                live: true,
                ..Default::default()
            })
        }),
    )
    .unwrap();
    let start = Instant::now();
    let mut out = pool.submit(
        (0..LIBRARY_PAGE_SIZE + 5).map(|n| job(n, 0)).collect(),
        Arc::default(),
    );
    let mut count = 0;
    while out.blocking_recv().is_some() {
        count += 1;
    }
    assert_eq!(count, LIBRARY_PAGE_SIZE);
    assert!(start.elapsed() >= gap * (count as u32 - 1));
}
