use super::*;
use simple_live_sites::{Category, Page as Catalog, Playback, Quality, SiteResult, Source};
use std::{fs, sync::atomic::AtomicUsize, time::SystemTime};

#[derive(Default)]
struct Site {
    live: AtomicBool,
    details: AtomicUsize,
    preview: bool,
}

impl Site {
    fn room(&self) -> Room {
        Room {
            site: self.id().into(),
            id: "1234".into(),
            anchor: "测试主播".into(),
            title: "测试标题".into(),
            live: self.live.load(Ordering::Acquire),
            ..Room::default()
        }
    }
}

impl LiveSite for Site {
    fn id(&self) -> &'static str {
        if self.preview { "douyu" } else { "bilibili" }
    }
    fn open_room(&self, id: &str, stop: &AtomicBool) -> SiteResult<simple_live_sites::RoomEntry> {
        if self.preview {
            return Ok(simple_live_sites::RoomEntry::Preview(self.room()));
        }
        self.start_with_interaction(id, stop)
            .map(|(p, c)| simple_live_sites::RoomEntry::Playable(p, c))
    }
    fn start_playback(&self, id: &str, _: &AtomicBool) -> SiteResult<Playback> {
        if id == "denied" {
            return Err(SiteError::Forbidden);
        }
        let room = self.room();
        if !room.live {
            return Err(SiteError::Offline);
        }
        // 仅测试桌面的解析分支，不调用 PlayerHost::open。
        Ok(Playback {
            room,
            qualities: vec![],
            sources: vec![],
        })
    }
    fn room_detail(&self, id: &str, _: &AtomicBool) -> SiteResult<Room> {
        self.details.fetch_add(1, Ordering::Relaxed);
        if id == "failed" {
            return Err(SiteError::Network);
        }
        Ok(self.room())
    }
    fn categories(&self, _: &AtomicBool) -> SiteResult<Vec<Category>> {
        unreachable!()
    }
    fn category_rooms(&self, _: &Category, _: u32, _: &AtomicBool) -> SiteResult<Catalog> {
        unreachable!()
    }
    fn recommend(&self, _: u32, _: &AtomicBool) -> SiteResult<Catalog> {
        unreachable!()
    }
    fn search(&self, _: &str, _: u32, _: &AtomicBool) -> SiteResult<Catalog> {
        unreachable!()
    }
    fn qualities(&self, _: &Room, _: &AtomicBool) -> SiteResult<Vec<Quality>> {
        unreachable!()
    }
    fn streams(&self, _: &Room, _: &Quality, _: &AtomicBool) -> SiteResult<Vec<Source>> {
        unreachable!()
    }
}

#[test]
fn details_follow_and_retry_never_record_a_view() -> anyhow::Result<()> {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("simple_live_offair-{}-{stamp}", std::process::id()));
    fs::create_dir(&dir)?;
    let path = dir.join("client.sqlite3");
    {
        let db = Arc::new(Mutex::new(simple_live_store::Store::open(&path)?));
        let site = Arc::new(Site::default());
        let run = |id, stop: &AtomicBool| resolve(db.clone(), 0, id, stop, Some(site.clone()));
        let stop = AtomicBool::new(false);
        let cancelled = AtomicBool::new(true);
        let Resolution::OffAir(mut detail) = run("42", &stop)? else {
            panic!("未显示未开播详情")
        };
        assert!(!detail.favorite && !detail.room.live);
        assert!(detail.guest.is_none());
        assert_eq!(detail.room.id, "1234");
        detail.step(true);
        assert!(detail.selected == Command::Back);
        detail.step(false);
        assert!(detail.selected == Command::Retry);
        let row = detail.saved();
        assert!(save(&db, &row, true, &stop));
        assert!(!save(&db, &row, false, &cancelled));
        for (id, token, error) in [
            ("failed", &stop, SiteError::Network),
            ("denied", &stop, SiteError::Forbidden),
            ("42", &cancelled, SiteError::Cancelled),
        ] {
            let result = run(id, token).err().unwrap();
            assert_eq!(result.downcast_ref::<SiteError>(), Some(&error));
        }
        assert_eq!(site.details.load(Ordering::Relaxed), 2);
        let Resolution::OffAir(current) = run("1234", &stop)? else {
            panic!("未保留详情")
        };
        assert!(current.favorite);
        assert!(save(&db, &row, false, &stop));
        site.live.store(true, Ordering::Release);
        assert!(matches!(run(&current.room.id, &stop)?, Resolution::Live(_)));
        assert_eq!(site.details.load(Ordering::Relaxed), 3);
        check_preview(&db)?;
        let store = db.lock().unwrap();
        assert!(store.favorites(0, 10)?.is_empty());
        assert!(store.history(0, 10)?.is_empty());
    }
    fs::remove_file(path)?;
    fs::remove_dir(dir)?;
    Ok(())
}

fn check_preview(db: &Database) -> anyhow::Result<()> {
    let site = Arc::new(Site {
        preview: true,
        live: AtomicBool::new(true),
        ..Default::default()
    });
    let index = platform("douyu").unwrap();
    let run = |stop: &AtomicBool| resolve(db.clone(), index, "alias", stop, Some(site.clone()));
    let stop = AtomicBool::new(false);
    let Resolution::OffAir(mut detail) = run(&stop)? else {
        panic!("不可创建播放器")
    };
    assert!(detail.room.live && !detail.favorite && detail.guest.is_some());
    assert_eq!(detail.room.id, "1234");
    detail.step(false);
    assert!(detail.selected == Command::Follow);
    detail.step(false);
    assert!(detail.selected == Command::Chat);
    let row = detail.saved();
    assert!(save(db, &row, true, &stop));
    let Resolution::OffAir(refreshed) = run(&stop)? else {
        panic!()
    };
    assert!(refreshed.favorite);
    let cancelled = run(&AtomicBool::new(true)).err().unwrap();
    assert_eq!(
        cancelled.downcast_ref::<SiteError>(),
        Some(&SiteError::Cancelled)
    );
    for invalid in [
        Room {
            site: "huya".into(),
            ..site.room()
        },
        Room {
            id: "alias".into(),
            ..site.room()
        },
        Room {
            live: false,
            ..site.room()
        },
    ] {
        let failure = preview(db, index, invalid, &stop).err().unwrap();
        assert_eq!(
            failure.downcast_ref::<SiteError>(),
            Some(&SiteError::Malformed)
        );
    }
    assert_eq!(site.details.load(Ordering::Relaxed), 0);
    assert!(save(db, &row, false, &stop));
    Ok(())
}

#[test]
fn late_completion_after_back_or_replacement_cannot_consume_new_request() {
    let mut pending = Pending::default();
    let old = pending.begin();
    pending.cancel();
    assert!(old.load(Ordering::Acquire));
    let replacement = pending.begin();
    assert!(!pending.finish(&old));
    assert!(pending.busy());
    assert!(pending.finish(&replacement));
    assert!(!pending.finish(&replacement));
    assert!(!pending.busy());
}
