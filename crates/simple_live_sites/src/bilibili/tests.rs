use super::*;
use serde_json::json;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../tests/fixtures/bilibili.json")).unwrap()
}

#[test]
fn categories_pages_and_partial_metadata() {
    let f = fixture();
    let areas = catalog::categories(&f["areas"]).unwrap();
    assert_eq!(areas.len(), 1);
    assert_eq!(areas[0].parent_id, "1");
    assert!(areas[0].icon.starts_with("https://"));
    let page = catalog::page(&f["page"], 1, false).unwrap();
    assert!(page.has_more);
    assert_eq!(page.rooms.len(), 1);
    assert_eq!(page.rooms[0].online, 13);
    let first = catalog::page(&f["search"], 1, true).unwrap();
    assert!(first.has_more);
    assert_eq!(first.rooms[0].title, "弹幕与<测试>");
    assert!(!catalog::page(&f["search"], 2, true).unwrap().has_more);
    let empty = catalog::page(&json!({"list": [], "has_more": 1}), 1, false).unwrap();
    assert!(!empty.has_more && empty.rooms.is_empty());
    assert!(catalog::page(&json!({"list":[{}]}), 1, false).is_err());
    assert!(
        catalog::page(&json!({"result": []}), 1, true)
            .unwrap()
            .rooms
            .is_empty()
    );
}

#[test]
fn directory_skips_bad_room_ids_but_retains_retry_for_broken_continuations() {
    let mut rows = vec![Value::Null; PAGE_SIZE];
    rows[1] = json!({"roomid":42});
    let page = catalog::page(&Value::Array(rows), 2, false).unwrap();
    assert_eq!(page.rooms.len(), 1);
    assert!(page.has_more);
    assert_eq!(
        catalog::page(&json!({"list":[],"has_more":true}), 2, false).err(),
        Some(SiteError::Malformed)
    );
    assert!(
        !catalog::page(&json!({"list":[]}), 2, false)
            .unwrap()
            .has_more
    );
}

#[test]
fn status_needs_only_room_identity_and_a_recognized_state() {
    let mut info = json!({"room_id":1234,"short_id":42,"live_status":1});
    assert_eq!(catalog::status(&info, 42), Ok((1234, true)));
    assert_eq!(catalog::status(&info, 99), Err(SiteError::Malformed));
    for state in [0, 2] {
        info["live_status"] = json!(state);
        assert_eq!(catalog::status(&info, 1234), Ok((1234, false)));
    }
    for state in [Value::Null, json!(99)] {
        info["live_status"] = state;
        assert_eq!(catalog::status(&info, 1234), Err(SiteError::Malformed));
    }
    assert_eq!(
        Bilibili.live_status("42", &AtomicBool::new(true)),
        Err(SiteError::Cancelled)
    );
}

#[test]
fn alias_resolves_to_real_room_and_anchor_is_checked() {
    let f = fixture();
    let mut room = catalog::detail(&f["room"], 42).unwrap();
    assert_eq!(room.id, "1234");
    assert!(room.live);
    assert_eq!(room.introduction, "介绍");
    catalog::attach_anchor(&mut room, &f["anchor"], 1);
    assert!(room.anchor.is_empty());
    catalog::attach_anchor(&mut room, &f["anchor"], 99);
    assert_eq!(room.anchor, "测试主播");
    assert!(catalog::detail(&f["room"], 43).is_err());
}

#[test]
fn guest_quality_and_expired_line_do_not_override_server_choice() {
    let mut f = fixture();
    let playing = &mut f["playing"];
    let q = playback::qualities(playing).unwrap();
    assert_eq!(q.len(), 2);
    assert_eq!((&*q[0].id, &*q[0].label), ("250", "超清"));
    let ids: Vec<_> = q.into_iter().map(|quality| quality.id).collect();
    assert_eq!(
        crate::lower_playback_quality(SITE, "250", &ids),
        Some("150")
    );
    assert_eq!(crate::lower_playback_quality(SITE, "400", &ids), None);
    assert_eq!(
        playback::sources(playing, 400).unwrap_err(),
        SiteError::Forbidden
    );
    let lines = playback::sources(playing, 250).unwrap();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].stream.line_id(), "2");
    assert_eq!(lines[0].stream.quality_id(), "250");
    assert!(!format!("{lines:?}").contains("fixture"));
    let codec = &mut playing["playurl_info"]["playurl"]["stream"][1]["format"][1]["codec"][1];
    codec["url_info"][1]["host"] = json!("https://fixture.bilivideo.com.invalid");
    assert_eq!(
        playback::sources(playing, 250).unwrap_err(),
        SiteError::Expired
    );
}

#[test]
fn public_media_redirects_do_not_relax_initial_domain_checks() {
    let mut f = fixture();
    let info = &mut f["playing"];
    let stream = &playback::sources(info, 250).unwrap()[0].stream;
    let expected = stream.clone().with_site_redirects(&[]).unwrap();
    assert_eq!(stream, &expected);

    let codec = &mut info["playurl_info"]["playurl"]["stream"][1]["format"][1]["codec"][1];
    codec["url_info"] = json!([{"host":"https://edge.v.smtcdns.net"}]);
    assert_eq!(
        playback::sources(info, 250).unwrap_err(),
        SiteError::Unsupported
    );
}

#[test]
fn hevc_only_flv_respects_server_tier_and_drm_and_avc_stays_preferred() {
    let mut f = fixture();
    let playing = &mut f["playing"];
    fn at(p: &mut serde_json::Value) -> &mut serde_json::Value {
        &mut p["playurl_info"]["playurl"]["stream"][1]["format"][1]["codec"]
    }
    let mut alternative = at(playing)[1].clone();
    alternative["codec_name"] = json!("hevc");
    alternative["current_qn"] = json!(150);
    at(playing)[0] = alternative;
    assert_eq!(playback::qualities(playing).unwrap()[0].id, "250");
    at(playing)[1]["codec_name"] = json!("av1");
    assert_eq!(playback::qualities(playing).unwrap()[0].id, "150");
    assert_eq!(playback::sources(playing, 150).unwrap().len(), 1);
    assert_eq!(
        playback::sources(playing, 250).unwrap_err(),
        SiteError::Forbidden
    );
    at(playing)[0]["drm"] = json!(true);
    assert_eq!(
        playback::sources(playing, 150).unwrap_err(),
        SiteError::Forbidden
    );
}

#[test]
fn avc_placeholder_and_expiry_allow_valid_hevc_only_at_requested_tier() {
    let mut f = fixture();
    let playing = &mut f["playing"];
    fn list(p: &mut Value) -> &mut Value {
        &mut p["playurl_info"]["playurl"]["stream"][1]["format"][1]["codec"]
    }
    let mut hevc = list(playing)[1].clone();
    hevc["codec_name"] = json!("hevc");
    hevc["url_info"][0] = hevc["url_info"][1].take();
    list(playing)[0] = hevc;
    assert_eq!(
        playback::sources(playing, 250).unwrap()[0].stream.line_id(),
        "2"
    );
    list(playing)[1]["url_info"][1]["extra"] = json!("&expires=1");
    assert_eq!(
        playback::sources(playing, 250).unwrap()[0].stream.line_id(),
        "1"
    );
    list(playing)[1] = json!({"codec_name":"avc"});
    assert_eq!(playback::qualities(playing).unwrap()[0].id, "250");
    assert_eq!(playback::sources(playing, 250).unwrap().len(), 1);
    list(playing)[0]["current_qn"] = json!(150);
    assert_eq!(
        playback::sources(playing, 250).unwrap_err(),
        SiteError::Forbidden
    );
    list(playing)[0]["drm"] = json!(true);
    assert_eq!(
        playback::sources(playing, 150).unwrap_err(),
        SiteError::Forbidden
    );
}

#[test]
fn no_supported_codec_no_access_and_offline_have_distinct_errors() {
    let mut f = fixture();
    let playing = &mut f["playing"];
    playing["playurl_info"]["playurl"]["stream"][1]["format"][1]["codec"][1]["codec_name"] =
        json!("av1");
    assert_eq!(
        playback::qualities(playing).unwrap_err(),
        SiteError::Unsupported
    );
    playing["is_locked"] = json!(1);
    assert_eq!(
        playback::qualities(playing).unwrap_err(),
        SiteError::Forbidden
    );
    playing["is_locked"] = json!(0);
    playing["live_status"] = json!(0);
    assert_eq!(
        playback::qualities(playing).unwrap_err(),
        SiteError::Offline
    );
    assert_eq!(
        data(json!({"code":-352})).unwrap_err(),
        SiteError::Forbidden
    );
    assert_eq!(data(json!({"code":0})).unwrap_err(), SiteError::Malformed);
}

#[test]
fn injectable_site_stops_before_io() {
    let site: &dyn LiveSite = &Bilibili;
    let cancel = AtomicBool::new(true);
    assert_eq!(site.id(), SITE);
    assert_eq!(
        site.room_detail("42", &cancel).err(),
        Some(SiteError::Cancelled)
    );
    assert_eq!(site.categories(&cancel).err(), Some(SiteError::Cancelled));
    assert_eq!(site.recommend(1, &cancel).err(), Some(SiteError::Cancelled));
    let active = AtomicBool::new(false);
    assert_eq!(
        site.room_detail("4?x", &active).err(),
        Some(SiteError::InvalidInput)
    );
    assert_eq!(
        site.search(" ", 1, &active).err(),
        Some(SiteError::InvalidInput)
    );
    assert_eq!(
        site.recommend(0, &active).err(),
        Some(SiteError::InvalidInput)
    );
}

#[test]
#[ignore = "需手动设置 SIMPLE_LIVE_DESKTOP_BILI_ROOM 为允许匿名播放的在播房间号。仅验证第一条线路的 FLV 文件头"]
fn public_flv_header() {
    use std::sync::Arc;
    let cancel = Arc::new(AtomicBool::new(false));
    let id = std::env::var("SIMPLE_LIVE_DESKTOP_BILI_ROOM").unwrap();
    let room = Bilibili.room_detail(&id, &cancel).unwrap();
    let q = Bilibili.qualities(&room, &cancel).unwrap();
    let sources = Bilibili.streams(&room, &q[0], &cancel).unwrap();
    let mut stream = player_net::Stream::open(&sources[0].stream, cancel).unwrap();
    let mut header = [0; 13];
    let mut read = 0;
    while read < header.len() {
        let n = stream.read(&mut header[read..]).unwrap();
        assert_ne!(n, 0);
        read += n;
    }
    assert!(header.starts_with(b"FLV\x01") && header[4] & 1 == 1);
}

// 用页面展示的序号，不能用 CDN 原始下标。候选已经按当前档位排序和去重。
fn visit_guest_lines(
    playback: &crate::Playback,
    mut inspect: impl FnMut(usize, usize, &player_net::LiveStream) -> SiteResult<()>,
) -> SiteResult<()> {
    if playback.room.site != SITE || !playback.room.live || playback.sources.is_empty() {
        return Err(SiteError::Unsupported);
    }
    for (index, route) in playback.sources.iter().take(4).enumerate() {
        let quality = playback
            .qualities
            .iter()
            .position(|q| q.id == route.stream.quality_id())
            .ok_or(SiteError::Malformed)?;
        inspect(index + 1, quality + 1, &route.stream)?;
    }
    Ok(())
}

fn check_guest_access(kind: &str, code: Option<i32>) -> SiteResult<()> {
    match (kind, code) {
        ("forbidden", _) | (_, Some(401 | 403 | 407 | 412 | 451)) => Err(SiteError::Forbidden),
        ("rate_limited", _) | (_, Some(429)) => Err(SiteError::RateLimited),
        ("verification_required", _) => Err(SiteError::VerificationRequired),
        ("cancelled", _) => Err(SiteError::Cancelled),
        _ => Ok(()),
    }
}

#[test]
fn guest_line_probe_is_bounded_and_stops_on_access_errors() {
    let f = fixture();
    let room = catalog::detail(&f["room"], 42).unwrap();
    let mut playback = initial(room, &f["playing"]).unwrap();
    playback.sources.resize(6, playback.sources[0].clone());
    let mut order = Vec::new();
    visit_guest_lines(&playback, |line, quality, _| {
        order.push((line, quality));
        check_guest_access("invalid_input", Some(302))
    })
    .unwrap();
    assert_eq!(order, [(1, 1), (2, 1), (3, 1), (4, 1)]);
    for (kind, code, expected) in [
        ("forbidden", None, SiteError::Forbidden),
        ("forbidden", Some(401), SiteError::Forbidden),
        ("forbidden", Some(403), SiteError::Forbidden),
        ("invalid_input", Some(412), SiteError::Forbidden),
        ("network", Some(429), SiteError::RateLimited),
        (
            "verification_required",
            None,
            SiteError::VerificationRequired,
        ),
    ] {
        let mut calls = 0;
        let result = visit_guest_lines(&playback, |line, _, _| {
            calls += 1;
            if line == 2 {
                check_guest_access(kind, code)
            } else {
                Ok(())
            }
        });
        assert_eq!(result, Err(expected));
        assert_eq!(calls, 2);
    }
}

#[test]
#[ignore = "仅在 SIMPLE_LIVE_BILI_GUEST_PROBE=1 时手动抽测推荐首个公开直播间的前四条线路"]
fn public_guest_line_probe() -> Result<(), &'static str> {
    use player_net::{Container, NetError, Stream};
    use std::sync::Arc;

    if !std::env::var("SIMPLE_LIVE_BILI_GUEST_PROBE").is_ok_and(|v| v == "1") {
        return Err("未启用访客线路抽测");
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let load = || -> SiteResult<crate::Playback> {
        let first = Bilibili
            .recommend(1, &cancel)?
            .rooms
            .into_iter()
            .find(|r| r.live && r.site == SITE)
            .ok_or(SiteError::Offline)?;
        // 与访客进房使用同一套校验和选档，省略允许失败的主播资料补全请求。
        let (id, info) = room_info(&first.id, &cancel)?;
        let room = catalog::detail(&info, id)?;
        let response = play(None, &room, "10000", &cancel)?;
        initial(room, &response)
    };
    let playback = load().map_err(|_| "未取得公开播放线路，停止抽测")?;
    visit_guest_lines(&playback, |line, quality, source| {
        // None 表示打开时失败，Some 表示已打开、读取时失败。仅输出网络层公开分类。
        let failed = |container: Option<Container>, error: NetError| {
            eprintln!(
                "quality={quality} line={line} container={container:?} kind={} code={:?} redirect_reason={:?}",
                error.kind(), error.code(), error.redirect_reason()
            );
            check_guest_access(error.kind(), error.code())
        };
        let mut stream = match Stream::open(source, cancel.clone()) {
            Ok(stream) => stream,
            Err(error) => return failed(None, error),
        };
        let container = stream.container();
        match stream.read(&mut [0; 13]) {
            Ok(0) => Err(SiteError::Network),
            Ok(_) => {
                eprintln!("quality={quality} line={line} container={container:?}");
                Ok(())
            }
            Err(error) => failed(Some(container), error),
        }
    }).map_err(|_| "访问受限或输入中止，停止抽测")
}

#[test]
fn initial_uses_real_guest_quality_and_skips_expired_lines() {
    let f = fixture();
    let room = catalog::detail(&f["room"], 42).unwrap();
    let entry = initial(room, &f["playing"]).unwrap();
    assert_eq!(entry.qualities[0].id, "250");
    assert_eq!(entry.sources.len(), 1);
    assert_eq!(entry.sources[0].stream.quality_id(), entry.qualities[0].id);
    assert_eq!(
        Bilibili.start_playback("42", &AtomicBool::new(true)).err(),
        Some(SiteError::Cancelled)
    );
}

#[test]
fn directory_arrays_stop_on_short_pages_and_deduplicate() {
    let mut list: Vec<Value> = (1..=PAGE_SIZE)
        .map(|n| json!({"roomid":n,"uname":"测试"}))
        .collect();
    list[1] = list[0].clone();
    let page = catalog::page(&Value::Array(list), 1, false).unwrap();
    assert!(page.has_more);
    assert_eq!(page.rooms.len(), PAGE_SIZE - 1);
    assert!(
        !catalog::page(&json!([{"roomid":42}]), 2, false)
            .unwrap()
            .has_more
    );
    assert!(!catalog::page(&json!([]), 3, false).unwrap().has_more);
    assert!(catalog::page(&json!([{"roomid":0}]), 1, false).is_err());
    let short = json!({"page":2,"list":[{"room_id":42}]});
    assert!(!catalog::page(&short, 2, false).unwrap().has_more);
    assert_eq!(
        catalog::page(&short, 1, false).err(),
        Some(SiteError::Malformed)
    );
}

#[test]
fn same_tier_routes_keep_both_codecs_and_hls_formats_and_deduplicate() {
    let mut f = fixture();
    let info = &mut f["playing"];
    let mut avc = info["playurl_info"]["playurl"]["stream"][1]["format"][1]["codec"][1].clone();
    avc["url_info"] = json!([
        {"host":"https://mcdn.bilivideo.com","extra":"&test=fixture"},
        {"host":"https://fixture.bilivideo.com","extra":"&test=fixture"},
        {"host":"https://fixture.bilivideo.com","extra":"&test=fixture"}
    ]);
    let mut hevc = avc.clone();
    hevc["codec_name"] = json!("hevc");
    hevc["base_url"] = json!("/hevc.flv?x=1");
    hevc["accept_qn"] = json!([400, 250, 80]);
    let mut ts = avc.clone();
    ts["base_url"] = json!("/ts.m3u8?x=1");
    let mut mp4 = ts.clone();
    mp4["base_url"] = json!("/fmp4.m3u8?x=1");
    info["playurl_info"]["playurl"]["stream"] = json!([
        {"protocol_name":"http_hls","format":[
            {"format_name":"ts","codec":[ts]},
            {"format_name":"fmp4","codec":[mp4]}]},
        {"protocol_name":"http_stream","format":[{"format_name":"flv","codec":[hevc,avc]}]}
    ]);
    let (q, routes) = playback::initial(info).unwrap();
    assert_eq!(
        q.iter().map(|q| q.id.as_str()).collect::<Vec<_>>(),
        ["250", "150", "80"]
    );
    assert_eq!(routes.len(), 8);
    use crate::VideoCodec::{Avc, Hevc};
    assert_eq!(
        routes.iter().map(|s| s.video_codec).collect::<Vec<_>>(),
        [Avc, Hevc, Avc, Avc, Avc, Hevc, Avc, Avc]
    );
    assert_eq!(routes[0].stream.line_id(), "2");
    assert_eq!(routes.iter().filter(|r| r.stream.is_hls()).count(), 4);
    let ids: std::collections::HashSet<_> = routes.iter().map(|r| r.stream.line_id()).collect();
    assert_eq!(ids.len(), routes.len());
    assert!(routes.iter().all(|r| r.stream.quality_id() == "250"));
}

#[test]
#[ignore = "匿名读取推荐前两页和一个公开分区，只输出数量"]
fn public_directory() {
    let cancel = AtomicBool::new(false);
    let first = Bilibili.recommend(1, &cancel).unwrap();
    assert!(first.has_more);
    let next = Bilibili.recommend(2, &cancel).unwrap();
    assert!(
        next.rooms
            .iter()
            .any(|r| !first.rooms.iter().any(|old| old.id == r.id))
    );
    let areas = Bilibili.categories(&cancel).unwrap();
    let area = areas.iter().find(|a| a.id == "86").unwrap_or(&areas[0]);
    let section = Bilibili.category_rooms(area, 1, &cancel).unwrap();
    assert!(!section.rooms.is_empty());
    eprintln!(
        "pages={}/{} areas={} section={}",
        first.rooms.len(),
        next.rooms.len(),
        areas.len(),
        section.rooms.len()
    );
}

#[test]
fn all_rooms_entry_is_scoped_to_its_parent() {
    let list = catalog::categories(&json!([
        {"id":1,"name":"分区甲","list":[{"id":"0","name":"全部"}]},
        {"id":2,"name":"分区乙","list":[{"id":0,"name":"全部"},{"id":"86","name":"分类"}]}
    ]))
    .unwrap();
    assert_eq!(list.len(), 3);
    assert_eq!(list[0].id, "0");
    assert_eq!(list[1].id, "0");
    assert_ne!(list[0].parent_id, list[1].parent_id);
    assert!(
        catalog::categories(&json!([{"id":1,"name":"异常","list":[{"name":"缺少 ID"}]}])).is_err()
    );
}

#[test]
fn hls_fallback_preserves_tier_and_cannot_replace_available_flv() {
    let mut f = fixture();
    let p = &mut f["playing"];
    let stream = &mut p["playurl_info"]["playurl"]["stream"];
    let mut playlist = stream[1]["format"][1]["codec"][1].clone();
    playlist["base_url"] = json!("/fixture.m3u8?test=only");
    stream[0]["format"] = json!([{"format_name":"fmp4","codec":[playlist]}]);
    let lines = playback::sources(p, 250).unwrap();
    assert_eq!(lines.len(), 2);
    assert!(!lines[0].stream.is_hls());
    assert!(lines[1].stream.is_hls());
    assert_eq!(
        lines[1].stream,
        lines[1].stream.clone().with_site_redirects(&[]).unwrap()
    );
    assert_eq!(lines[1].stream.line_id(), "hls-2");
    p["playurl_info"]["playurl"]["stream"][0]["format"][0]["codec"][0]["current_qn"] = json!(150);
    assert_eq!(playback::sources(p, 250).unwrap().len(), 1);
    assert!(playback::sources(p, 150).unwrap()[0].stream.is_hls());
    p["playurl_info"]["playurl"]["stream"][1]["format"] = json!([]);
    let (qualities, sources) = playback::initial(p).unwrap();
    assert_eq!(qualities[0].id, "150");
    assert_eq!(sources.len(), 1);
    p["playurl_info"]["playurl"]["stream"][0]["format"][0]["codec"][0]["drm"] = json!(true);
    assert_eq!(playback::sources(p, 150).unwrap_err(), SiteError::Forbidden);
}

#[test]
#[ignore = "显式设置 SIMPLE_LIVE_DESKTOP_BILI_ROOM，匿名探测一条同档 HLS 线路，不保存清单或分片"]
fn public_hls_header() {
    use player_net::{Container, Stream};
    use std::sync::Arc;
    let cancel = Arc::new(AtomicBool::new(false));
    let id = std::env::var("SIMPLE_LIVE_DESKTOP_BILI_ROOM").unwrap();
    let room = Bilibili.room_detail(&id, &cancel).unwrap();
    let q = Bilibili.qualities(&room, &cancel).unwrap();
    let sources = Bilibili.streams(&room, &q[0], &cancel).unwrap();
    let hls = sources.iter().filter(|s| s.stream.is_hls()).count();
    println!("routes={} hls={hls}", sources.len());
    let source = sources
        .iter()
        .find(|s| s.stream.is_hls())
        .expect("未提供同档 HLS");
    let mut stream = Stream::open(&source.stream, cancel).unwrap();
    let mut header = [0; 376];
    let mut read = 0;
    while read < header.len() {
        let n = stream.read(&mut header[read..]).unwrap();
        assert_ne!(n, 0);
        read += n;
    }
    match stream.container() {
        Container::MpegTs => assert!(header[0] == 0x47 && header[188] == 0x47),
        Container::FragmentedMp4 => assert!(&header[4..8] == b"ftyp"),
        Container::Flv => panic!("协议不匹配"),
    }
    println!(
        "container={} bytes={read}",
        if stream.container() == Container::MpegTs {
            "mpegts"
        } else {
            "fmp4"
        }
    );
}
