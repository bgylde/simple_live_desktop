use super::*;
use crate::{SiteRequest, lower_playback_quality};
use sites::{Quality, Room, SiteError};

fn line(quality: &str, id: &str, ext: &str, expired: bool) -> Source {
    let expiry = if expired { "1" } else { "null" };
    let json = format!(
        r#"{{"url":"https://fixture.invalid/{quality}/{id}.{ext}?sign=private",
            "line_id":"{id}","quality_id":"{quality}","expires_at":{expiry}}}"#
    );
    Source {
        label: format!("线路 {id}"),
        stream: LiveStream::from_json(json.as_bytes()).unwrap(),
        video_codec: sites::VideoCodec::Unknown,
    }
}

fn playable() -> Playback {
    Playback {
        room: Room {
            site: "douyin".into(),
            id: "123".into(),
            live: true,
            ..Default::default()
        },
        qualities: ["hd", "sd"]
            .map(|id| Quality {
                id: id.into(),
                label: "相同名称".into(),
            })
            .into(),
        sources: vec![line("hd", "1", "flv", false)],
    }
}

fn ticket() -> Arc<PlaybackTicket> {
    RoomEntry::opened(
        sites::RoomEntry::Playable(playable(), None),
        vec![
            line("sd", "1", "flv", false),
            line("sd", "2", "m3u8", false),
        ],
    )
    .unwrap()
    .ticket
    .unwrap()
}

#[test]
fn native_read_into_and_uniffi_read_share_cancellation_and_input_checks() {
    let reader = ticket().reader(0).unwrap();
    let mut buf = [0xa5; 8];
    assert_eq!(reader.read_into(&mut []), Err(LiveError::InvalidInput));
    assert_eq!(reader.read_into(&mut buf), Err(LiveError::InvalidInput));
    assert_eq!(reader.read(0), Err(LiveError::InvalidInput));
    reader.cancel();
    assert_eq!(reader.read_into(&mut buf), Err(LiveError::Cancelled));
    assert_eq!(reader.read(8), Err(LiveError::Cancelled));
    assert_eq!(buf, [0xa5; 8]);
}

#[test]
fn codec_hints_are_per_ticket_and_preserve_reader_indices() {
    let mut backup = line("sd", "2", "m3u8", false);
    backup.video_codec = sites::VideoCodec::Avc;
    let mut primary = line("sd", "1", "flv", false);
    primary.video_codec = sites::VideoCodec::Hevc;
    let first = RoomEntry::opened(
        sites::RoomEntry::Playable(playable(), None),
        vec![primary, backup],
    )
    .unwrap()
    .ticket
    .unwrap();
    assert_eq!(first.video_codecs(), [SourceVideoCodec::Unknown]);
    let second = first
        .select("sd", |_, _| panic!("不重新请求"))
        .unwrap()
        .ticket
        .unwrap();
    assert_eq!(
        second.video_codecs(),
        [SourceVideoCodec::Hevc, SourceVideoCodec::Avc]
    );
    assert_eq!(second.reader(1).unwrap().source.line_id(), "2");
    assert_eq!(first.video_codecs(), [SourceVideoCodec::Unknown]);
}

#[test]
fn lower_quality_is_only_a_hint_and_cannot_authorize_a_stream() {
    let entry = RoomEntry::opened(sites::RoomEntry::Playable(playable(), None), vec![]).unwrap();
    let ids: Vec<_> = entry
        .qualities
        .iter()
        .map(|quality| quality.id.clone())
        .collect();
    let suggest = |current: &str| {
        lower_playback_quality(entry.room.site.clone(), current.into(), ids.clone())
    };
    assert_eq!(suggest("origin"), None);
    assert_eq!(suggest("sd"), None);
    let id = suggest("hd").unwrap();
    assert_eq!(id, "sd");
    let handle = entry.ticket.unwrap();
    assert!(matches!(
        handle.select(&id, |_, q| {
            assert_eq!(q.id, "sd");
            Err(SiteError::Forbidden)
        }),
        Err(LiveError::Forbidden)
    ));
    // 即便宿主误传其他票据的菜单，当前票据仍拒绝未获配档位。
    let other =
        lower_playback_quality("douyin".into(), "hd".into(), vec!["hd".into(), "ld".into()])
            .unwrap();
    assert!(matches!(
        handle.select(&other, |_, _| panic!("未获配的档位不能取流")),
        Err(LiveError::InvalidInput)
    ));
}

#[test]
fn switching_back_shares_only_the_original_ticket_and_preserves_line_order() {
    let first = ticket();
    let snapshot = Arc::downgrade(first.initial.as_ref().unwrap());
    let other = ticket();
    assert!(!Arc::ptr_eq(
        first.initial.as_ref().unwrap(),
        other.initial.as_ref().unwrap()
    ));
    let second = first
        .select("sd", |_, _| panic!("同批线路不能重新请求"))
        .unwrap();
    assert_eq!(
        second
            .qualities
            .iter()
            .map(|q| q.id.as_str())
            .collect::<Vec<_>>(),
        ["hd", "sd"]
    );
    assert_eq!(second.sources.len(), 2);
    assert!(!second.sources[0].hls && second.sources[1].hls);
    let second = second.ticket.unwrap();
    assert!(Arc::ptr_eq(
        first.initial.as_ref().unwrap(),
        second.initial.as_ref().unwrap()
    ));
    drop(first);
    let reader = second.reader(1).unwrap();
    assert_eq!(reader.source, line("sd", "2", "m3u8", false).stream);
    let back = second
        .select("hd", |_, _| panic!("切回首档不能重新请求"))
        .unwrap()
        .ticket
        .unwrap();
    assert_eq!(
        back.reader(0).unwrap().source,
        line("hd", "1", "flv", false).stream
    );
    assert!(matches!(
        back.select("missing", |_, _| panic!("未知档位不能请求")),
        Err(LiveError::InvalidInput)
    ));
    let request = SiteRequest::new();
    request.cancel();
    assert!(matches!(
        request.select_quality(&back, "sd"),
        Err(LiveError::Cancelled)
    ));
    drop((second, back));
    assert!(snapshot.upgrade().is_none());
}

#[test]
fn stale_batch_refreshes_once_and_never_masks_access_errors() {
    for cause in 0..4 {
        let mut ticket = ticket();
        let snapshot =
            Arc::get_mut(Arc::get_mut(&mut ticket).unwrap().initial.as_mut().unwrap()).unwrap();
        match cause {
            0 => snapshot.created -= InitialSources::MAX_AGE,
            1 => snapshot.wall_time -= InitialSources::MAX_AGE,
            2 => snapshot.wall_time += InitialSources::MAX_AGE,
            _ => snapshot.lines[2] = line("sd", "2", "m3u8", true),
        }
        for error in [
            SiteError::Forbidden,
            SiteError::RateLimited,
            SiteError::VerificationRequired,
            SiteError::Cancelled,
        ] {
            assert_eq!(
                ticket.select("sd", |_, _| Err(error)).err(),
                Some(error.into())
            );
        }
        let entry = ticket
            .select("sd", |room, quality| {
                assert_eq!(room.id, "123");
                assert_eq!(quality.id, "sd");
                Ok(vec![line("sd", "new", "flv", false)])
            })
            .unwrap();
        assert_eq!(entry.sources.len(), 1);
        let next = entry.ticket.unwrap();
        assert!(next.initial.is_none());
        assert_eq!(next.reader(0).unwrap().source.line_id(), "new");
    }
}

#[test]
fn initial_batch_cannot_cross_rooms_sites_or_access_boundaries() {
    let mut playback = playable();
    let extra = || vec![line("sd", "1", "flv", false)];
    assert!(InitialSources::capture(&playback, vec![line("sd", "1", "flv", true)]).is_none());
    assert!(InitialSources::capture(&playback, vec![line("unknown", "1", "flv", false)]).is_none());
    let snapshot = InitialSources::capture(&playback, extra()).unwrap();
    playback.room.id = "124".into();
    assert!(snapshot.lookup(&playback.room, "sd").is_none());
    playback.room.id = "123".into();
    playback.room.site = "huya".into();
    assert!(snapshot.lookup(&playback.room, "sd").is_none());
    assert!(InitialSources::capture(&playback, extra()).is_none());
    let preview = RoomEntry::opened(sites::RoomEntry::Preview(playback.room), extra()).unwrap();
    assert!(preview.ticket.is_none() && preview.sources.is_empty());
}

#[test]
fn media_denial_invalidates_only_the_related_tickets_without_replaying() {
    for error in [
        LiveError::Forbidden,
        LiveError::RateLimited,
        LiveError::NotFound,
        LiveError::Expired,
    ] {
        let first = ticket();
        let reader = first.reader(0).unwrap();
        reader.cancel();
        assert_eq!(
            reader.observe_error(LiveError::Cancelled),
            LiveError::Cancelled
        );
        let child = first
            .select("sd", |_, _| panic!("取消读取不应影响换档"))
            .unwrap()
            .ticket
            .unwrap();
        assert_eq!(reader.observe_error(error), error);
        for current in [first, child] {
            assert_eq!(
                current.select("hd", |_, _| Err(SiteError::Forbidden)).err(),
                Some(LiveError::Forbidden)
            );
        }
        assert!(reader.initial.upgrade().is_none());
        assert!(
            ticket()
                .select("sd", |_, _| panic!("独立票据不受影响"))
                .is_ok()
        );
    }
}
