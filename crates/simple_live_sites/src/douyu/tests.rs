use super::*;
use serde_json::json;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../tests/fixtures/douyu.json")).unwrap()
}

#[test]
fn anchor_search_excludes_replay_from_live_status() {
    let data = json!({"code":0, "data":{"relateUser":[
        {"anchorInfo":{"rid":11,"nickName":"甲","isLive":"1","roomType":0}},
        {"anchorInfo":{"rid":12,"nickName":"乙","isLive":1,"roomType":1}}
    ]}});
    let page = listing(&data, 1, List::Anchors).unwrap();
    assert_eq!(page.rooms[0].anchor, "甲");
    assert!(page.rooms[0].live && !page.rooms[1].live);
}

#[test]
fn pages_ignore_non_room_cards_and_convert_heat() {
    let f = fixture();
    let area = categories(&f["categories"]).unwrap();
    assert_eq!(area[0].parent_id, "1");
    assert_eq!(area[0].id, "2");
    assert_eq!(
        area.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        ["2", "6", "5"]
    );
    assert!(area[1].icon.starts_with("https://"));
    let rec = listing(&f["recommend"], 1, List::Recommend).unwrap();
    assert_eq!(rec.rooms.len(), 1);
    assert!(rec.rooms[0].cover.starts_with("https://"));
    assert!(rec.has_more);
    let search = listing(&f["search"], 1, List::Search).unwrap();
    assert!(search.has_more);
    assert_eq!(search.rooms[0].online, 12_000);
    assert!(!listing(&f["search"], 2, List::Search).unwrap().has_more);
    assert_eq!(popularity(&json!("1.05亿")), 105_000_000);
    assert_eq!(popularity(&json!("nan万")), 0);
    assert!(
        listing(&json!({"code":0,"data":{"rl":[]}}), 1, List::Category)
            .unwrap()
            .rooms
            .is_empty()
    );
    assert!(listing(&json!({"error":0}), 1, List::Recommend).is_err());
}

#[test]
fn uwp_parent_order_preserves_server_order_and_complete_children() {
    let mut children: Vec<_> = (1..=32)
        .map(|id| json!({"cate1Id":10, "cate2Id":id, "cate2Name":"模拟分类"}))
        .collect();
    children.insert(1, json!({"cate1Id":"2", "cate2Id":33, "cate2Name":"测试"}));
    children.insert(3, json!({"cate1Id":"1", "cate2Id":34, "cate2Name":"测试"}));
    let area = categories(&json!({"code":0, "data":{
        "cate1Info":[{"cate1Id":2, "cate1Name":"乙"}, {"cate1Id":1, "cate1Name":"甲"},
                     {"cate1Id":"10", "cate1Name":"丙"}], "cate2Info":children
    }}))
    .unwrap();
    assert_eq!(area.len(), 34);
    assert_eq!(area[0].parent_id, "1");
    assert_eq!(area[1].parent_id, "10");
    assert_eq!(area[32].id, "32");
    assert_eq!(area[33].parent_id, "2");
}

#[test]
fn a_success_marker_or_cached_listing_never_hides_an_access_error() {
    let mut body = fixture()["recommend"].take();
    body["code"] = json!(0);
    for (code, expected) in [(-403, SiteError::Forbidden), (429, SiteError::RateLimited)] {
        body["error"] = json!(code);
        assert_eq!(listing(&body, 1, List::Recommend).err(), Some(expected));
    }
    body["error"] = json!(0);
    body["data"]["need_login"] = json!(true);
    assert_eq!(
        listing(&body, 1, List::Recommend).err(),
        Some(SiteError::Forbidden)
    );
    let missing = json!({"data":{"rl":[]}});
    assert_eq!(
        listing(&missing, 1, List::Category).err(),
        Some(SiteError::Malformed)
    );
}

#[test]
fn search_without_total_continues_only_on_a_complete_page() {
    let mut body = json!({"error":0, "data":{"pageSize":2,
        "relateShow":[{"rid":8,"isLive":1}, {"rid":9,"isLive":0}]}});
    assert!(listing(&body, 1, List::Search).unwrap().has_more);
    assert!(!listing(&body, 10_000, List::Search).unwrap().has_more);
    body["data"]["relateShow"].as_array_mut().unwrap().pop();
    assert!(!listing(&body, 2, List::Search).unwrap().has_more);
    let stop = AtomicBool::new(true);
    assert_eq!(Douyu.live_status("321", &stop), Err(SiteError::Cancelled));
}

#[test]
fn usable_rooms_survive_placeholders_and_duplicates_in_full_batches() {
    let body = json!({"error":0, "data":{"pageSize":4, "relateShow":[
        {"rid":8, "isLive":1}, {"rid":0}, {"rid":8}, {"rid":"9"}]}});
    let result = listing(&body, 1, List::Search).unwrap();
    assert_eq!(
        result
            .rooms
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["8", "9"]
    );
    assert!(result.has_more);
    let items: Vec<_> = (1..=40)
        .map(|id| match id {
            1 => json!({"type":1}),
            2 => json!({"type":3}),
            _ => json!({"type":1,"rid":id}),
        })
        .collect();
    let body = json!({"error":0,"data":{"pgcnt":0,"rl":items}});
    let result = listing(&body, 3, List::Recommend).unwrap();
    assert_eq!(result.rooms.len(), 38);
    assert!(result.has_more);
    for placeholder in [json!({"type":1}), json!({"type":1,"rid":"invalid"})] {
        let body = json!({"code":0,"data":{"rl":[placeholder]}});
        assert_eq!(
            listing(&body, 1, List::Category).err(),
            Some(SiteError::Malformed)
        );
    }
}

#[test]
fn empty_while_more_is_declared_retains_the_retry_path() {
    let body = json!({"code":0, "data":{"pgcnt":4,"rl":[{"type":3}]}});
    for kind in [List::Category, List::Recommend] {
        assert_eq!(listing(&body, 2, kind).err(), Some(SiteError::Malformed));
        assert!(!listing(&body, 4, kind).unwrap().has_more);
    }
    let search = json!({"error":0,"data":{"total":60,"pageSize":20,"relateShow":[]}});
    assert_eq!(
        listing(&search, 2, List::Search).err(),
        Some(SiteError::Malformed)
    );
    assert!(!listing(&search, 4, List::Search).unwrap().has_more);
}

#[test]
fn zero_page_count_on_allpage_is_not_eof() {
    let rooms: Vec<_> = (1..=40).map(|id| json!({"rid":id,"type":1})).collect();
    let mut data = json!({"error":0, "data":{"pgcnt":0,"rl":rooms}});
    assert!(listing(&data, 2, List::Recommend).unwrap().has_more);
    assert!(!listing(&data, 2, List::Category).unwrap().has_more);
    assert!(!listing(&data, 10_000, List::Recommend).unwrap().has_more);
    data["data"]["rl"].as_array_mut().unwrap().pop();
    assert!(!listing(&data, 2, List::Recommend).unwrap().has_more);
    assert_eq!(
        listing(&json!({"error":-429}), 1, List::Recommend).err(),
        Some(SiteError::RateLimited)
    );
}

#[test]
fn preview_only_for_public_live_room_missing_authorized_lines() {
    let mut public = fixture()["detail"].take();
    let RoomEntry::Preview(room) = open_response(&public, "alias").unwrap() else {
        panic!()
    };
    assert_eq!(room.id, "321");
    assert!(room.live && !room.title.is_empty());
    assert_eq!(
        open_response(&public, "123").err(),
        Some(SiteError::NotFound)
    );
    public["room"]["videoLoop"] = json!(1);
    assert_eq!(
        open_response(&public, "321").err(),
        Some(SiteError::Offline)
    );
    public["room"]["videoLoop"] = json!(0);
    public["room_args"] = json!({"is_password":true});
    assert_eq!(
        open_response(&public, "321").err(),
        Some(SiteError::Forbidden)
    );
    let playable = fixture()["synthetic_lines"].take();
    let RoomEntry::Playable(session, None) = open_response(&playable, "321").unwrap() else {
        panic!()
    };
    assert!(session.room.live && !session.sources.is_empty());
    assert_eq!(
        Douyu.open_room("321", &AtomicBool::new(true)).err(),
        Some(SiteError::Cancelled)
    );
}

#[test]
fn room_metadata_alone_never_invents_quality() {
    let mut data = fixture();
    let on = detail(&data["detail"], "321").unwrap();
    assert!(on.live);
    let cancel = AtomicBool::new(false);
    assert_eq!(
        playback::tracks(&data["detail"], "321").unwrap_err(),
        SiteError::VerificationRequired
    );
    data["detail"]["room"]["videoLoop"] = json!(1);
    let replay = detail(&data["detail"], "321").unwrap();
    assert!(!replay.live);
    assert_eq!(
        Douyu.qualities(&replay, &cancel).unwrap_err(),
        SiteError::Offline
    );
    let stop = AtomicBool::new(true);
    assert_eq!(
        Douyu.qualities(&on, &stop).unwrap_err(),
        SiteError::Cancelled
    );
    assert_eq!(
        Douyu.start_playback("321", &stop).err(),
        Some(SiteError::Cancelled)
    );
    assert_eq!(Douyu.recommend(1, &stop).err(), Some(SiteError::Cancelled));
    assert_eq!(
        Douyu.room_detail("a?b=1", &cancel).err(),
        Some(SiteError::InvalidInput)
    );
    assert_eq!(
        Douyu.room_detail("..", &cancel).err(),
        Some(SiteError::InvalidInput)
    );
}

#[test]
fn advertised_quality_types_and_flags_are_not_playback_lines() {
    // 合成两种访客目录响应的形状。直播状态与可直接播放是两件事。
    for count in [1, 4] {
        let labels: Vec<_> = (0..count)
            .map(|i| json!({"type":i,"name":"展示清晰度"}))
            .collect();
        let response = json!({
            "room":{"room_id":321, "show_status":1, "live_url":false, "multirates":labels},
            "room_args":{"live_url":0}
        });
        assert!(detail(&response, "321").unwrap().live);
        assert_eq!(
            playback::tracks(&response, "321").unwrap_err(),
            SiteError::VerificationRequired
        );
    }
}

#[test]
fn string_flags_do_not_make_replays_or_private_rooms_playable() {
    let mut response = fixture()["detail"].take();
    response["room"]["rate"] = json!(0);
    for marker in ["0", "false", "FALSE"] {
        response["room"]["live_url"] = json!(marker);
        assert_eq!(
            playback::tracks(&response, "321").err(),
            Some(SiteError::VerificationRequired)
        );
    }
    response["room"]["live_url"] = json!("https://fixture.douyucdn.cn/live.flv");
    response["room"]["room_biz_all"]["videoLoop"] = json!(" TRUE ");
    assert!(!detail(&response, "321").unwrap().live);
    assert_eq!(
        playback::tracks(&response, "321").err(),
        Some(SiteError::Offline)
    );
    response["room_args"]["need_login"] = json!(" 1 ");
    assert_eq!(
        playback::tracks(&response, "321").err(),
        Some(SiteError::Forbidden)
    );
    response["room_args"]["need_login"] = json!("false");
    response["room"]["room_biz_all"]["videoLoop"] = json!(" 0 ");
    assert!(detail(&response, "321").unwrap().live);
    assert_eq!(playback::tracks(&response, "321").unwrap()[0].1.len(), 1);
}

#[test]
fn simultaneous_direct_and_uwp_fields_are_checked_separately() {
    let mut response = json!({"room":{"room_id":321,"show_status":1,"rate":0,
        "rtmp_url":"https://fixture.douyucdn.cn/live/",
        "rtmp_live":"item.flv?a=1&amp;deadline=4102444800",
        "multirates":[{"rate":0,"name":"原画"}]
    }});
    let split = playback::tracks(&response, "321").unwrap();
    assert_eq!(split[0].1.len(), 1);
    for direct in [
        "0",
        "false",
        "https://fixture.douyucdn.cn/stale.flv?deadline=1",
        "http://fixture.douyucdn.cn/live/item.flv?a=1&deadline=4102444800",
    ] {
        response["room"]["live_url"] = json!(direct);
        let tracks = playback::tracks(&response, "321").unwrap();
        assert_eq!(tracks[0].1.len(), 1);
        assert_eq!(tracks[0].1[0].stream, split[0].1[0].stream);
    }
    response["room"]["live_url"] = json!("https://fixture.douyucdn.cn/fresh.flv");
    let both = playback::tracks(&response, "321").unwrap();
    assert_eq!(both[0].1.len(), 2);
    assert_ne!(both[0].1[0].stream, split[0].1[0].stream);
    assert_eq!(both[0].1[1].stream.line_id(), "2");
    response["room"]["multirates"][0]["ticket_required"] = json!(true);
    assert_eq!(
        playback::tracks(&response, "321").err(),
        Some(SiteError::Forbidden)
    );
}

#[test]
fn split_fields_cannot_supply_a_playlist_or_cross_rows() {
    let mut response = json!({"room":{"room_id":321,"show_status":1,"rate":0,
        "live_url":"https://fixture.douyucdn.cn/live.m3u8","video_codec":"h264",
        "rtmp_url":"https://fixture.douyucdn.cn/live",
        "rtmp_live":"split.flv"
    }});
    let tracks = playback::tracks(&response, "321").unwrap();
    assert_eq!(tracks[0].1.len(), 2);
    assert!(!tracks[0].1[0].stream.is_hls());
    assert!(tracks[0].1[1].stream.is_hls());
    response["room"]["rtmp_live"] = json!("split.m3u8");
    let direct = playback::tracks(&response, "321").unwrap();
    assert_eq!(direct[0].1.len(), 1);
    assert!(direct[0].1[0].stream.is_hls());
    response["room"]["live_url"] = json!(false);
    response["room"]["rtmp_live"] = Value::Null;
    response["room_args"] = json!({"rate":0,"rtmp_live":"other.flv"});
    assert_eq!(
        playback::tracks(&response, "321").err(),
        Some(SiteError::VerificationRequired)
    );
}

#[test]
fn denial_overrides_a_cached_room_or_repeated_rate_in_another_section() {
    let original = fixture()["synthetic_lines"].take();
    for section in ["", "/room/room_biz_all", "/room_args"] {
        let mut response = original.clone();
        match section {
            "" => response["need_login"] = json!(true),
            "/room/room_biz_all" => response["room"]["room_biz_all"] = json!({"ban_display":1}),
            _ => response["room_args"] = json!({"is_password":"TRUE"}),
        }
        assert_eq!(
            playback::tracks(&response, "321").unwrap_err(),
            SiteError::Forbidden
        );
    }
    let mut response = original;
    response["code"] = json!(0);
    response["error"] = json!(-403);
    assert_eq!(
        playback::tracks(&response, "321").unwrap_err(),
        SiteError::Forbidden
    );
    response["error"] = json!(0);
    // 即使另一个位置带有同档位地址，也必须尊重该档位的授权要求。
    response["room"]["multirates"][1] = json!({"rate":0, "ticket_required":true});
    let tracks = playback::tracks(&response, "321").unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].0.id, "2");
    response["room"]["multirates"][2]["room_id"] = json!(322);
    assert_eq!(
        playback::tracks(&response, "321").unwrap_err(),
        SiteError::Malformed
    );
}

#[test]
fn denied_and_expired_candidates_keep_their_reason_regardless_of_order() {
    let mut response = fixture()["detail"].take();
    let denied = json!({"rate":0, "need_login":1});
    let expired = json!({"rate":1, "live_url":"https://fixture.douyucdn.cn/a.flv?deadline=1"});
    let unsupported =
        json!({"rate":2, "live_url":"https://fixture.douyucdn.cn/b.flv", "codec":"av1"});
    for (rows, expected) in [
        (json!([denied, expired, unsupported]), SiteError::Forbidden),
        (json!([unsupported, expired, denied]), SiteError::Forbidden),
        (json!([expired, unsupported]), SiteError::Expired),
        (json!([unsupported, expired]), SiteError::Expired),
        (json!(vec![denied; 33]), SiteError::Malformed),
    ] {
        response["room"]["multirates"] = rows;
        assert_eq!(playback::tracks(&response, "321").unwrap_err(), expected);
    }
}

#[test]
fn protected_mismatched_and_replayed_rooms_have_no_lines() {
    let mut data = fixture()["synthetic_lines"].take();
    assert_eq!(
        playback::tracks(&data, "322").unwrap_err(),
        SiteError::NotFound
    );
    data["room"]["room_biz_all"]["videoLoop"] = json!("1");
    assert_eq!(
        playback::tracks(&data, "321").unwrap_err(),
        SiteError::Offline
    );
    assert_eq!(detail(&data, "321").unwrap().online, 0);
    data["room"]["room_biz_all"]["videoLoop"] = json!("0");
    for key in [
        "is_password",
        "ban_display",
        "ticket_required",
        "need_login",
        "drm",
    ] {
        data["room"][key] = json!(true);
        assert_eq!(
            playback::tracks(&data, "321").unwrap_err(),
            SiteError::Forbidden
        );
        data["room"][key] = json!(false);
    }
    data["room_args"]["room_id"] = json!(322);
    assert_eq!(
        playback::tracks(&data, "321").unwrap_err(),
        SiteError::Malformed
    );
}

#[test]
fn synthetic_explicit_rates_are_grouped_without_exposing_urls() {
    let data = fixture();
    let tracks = playback::tracks(&data["synthetic_lines"], "321").unwrap();
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0].0.id, "0");
    assert_eq!(tracks[0].0.label, "原画");
    assert_eq!(tracks[0].1.len(), 2);
    assert_eq!(tracks[0].1[1].stream.line_id(), "2");
    assert_eq!(tracks[1].1[0].stream.quality_id(), "2");
    assert_eq!(tracks[1].1.len(), 1);
    let debug = format!("{tracks:?}");
    assert!(!debug.contains("private_fixture") && !debug.contains("douyucdn"));
}

#[test]
fn explicit_variants_follow_advertised_rate_order_and_keep_scdn_last() {
    let mut response = json!({
        "room":{"room_id":321,"show_status":1,"rate":2,
            "live_url":"https://fixture.douyucdn.cn/fallback.flv",
            "multirates":[
                {"type":9,"name":"仅展示"},
                {"rate":0,"name":"原画","cdn":"scdn-test","live_url":"https://fixture.douyucdn.cn/secondary.flv"},
                {"rate":2,"name":"高清"},
                {"rate":0,"name":"原画","cdn":"edge","rtmp_url":"https://fixture.douyucdn.cn",
                 "rtmp_live":"primary.flv?a=1&#38;expires=4102444800"}
            ]
        },
        "room_args":{"live_url":0}
    });
    let tracks = playback::tracks(&response, "321").unwrap();
    assert_eq!(
        tracks
            .iter()
            .map(|(q, _)| q.id.as_str())
            .collect::<Vec<_>>(),
        ["0", "2"]
    );
    assert_eq!(tracks[0].0.label, "原画");
    assert_eq!(tracks[0].1.len(), 2);
    assert_eq!(tracks[0].1[1].stream.line_id(), "2");
    response["room"]["multirates"]
        .as_array_mut()
        .unwrap()
        .remove(1);
    response["room"]["multirates"][2]["rtmp_live"] = json!("primary.flv?a=1&expires=4102444800");
    let direct = playback::tracks(&response, "321").unwrap();
    assert_eq!(tracks[0].1[0].stream, direct[1].1[0].stream);
    response["room"]["multirates"][0]["ticket_required"] = json!(true);
    assert_eq!(
        playback::tracks(&response, "321").err(),
        Some(SiteError::Forbidden)
    );
}

#[test]
fn numeric_html_query_separators_cannot_hide_expired_lines() {
    let mut response = fixture()["detail"].take();
    response["room"]["rate"] = json!(0);
    for sep in ["&#38;", "&#x26;", "&#X26;", "&amp;"] {
        response["room"]["live_url"] = json!(format!(
            "https://fixture.douyucdn.cn/a.flv?a=1{sep}deadline=1"
        ));
        assert_eq!(
            playback::tracks(&response, "321").err(),
            Some(SiteError::Expired)
        );
    }
    response["room"]["live_url"] = json!("https://fixture.douyucdn.cn/a.flv?a=%26deadline=1");
    assert_eq!(playback::tracks(&response, "321").unwrap().len(), 1);
}

#[test]
fn explicit_hls_supports_site_redirects_and_is_deduplicated_behind_flv() {
    let playlist =
        "https://fixture.douyucdn.cn/live.m3u8?token=private_fixture&amp;deadline=4102444800";
    let mut response = json!({
        "room":{"room_id":321,"show_status":1,"multirates":[
            {"rate":0,"name":"原画","video_codec":"HEVC","live_url":"https://fixture.douyucdn.cn/origin.M3U8"},
            {"rate":1,"name":"高清","video_codec":"avc1","hls_url":playlist,"m3u8":playlist},
            {"rate":1,"name":"高清","live_url":"https://fixture.douyucdn.cn/main.flv"}
        ]}
    });
    let tracks = playback::tracks(&response, "321").unwrap();
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0].0.id, "1");
    assert_eq!(tracks[0].1.len(), 2);
    assert!(!tracks[0].1[0].stream.is_hls());
    assert!(tracks[0].1[1].stream.is_hls());
    let hls = &tracks[0].1[1].stream;
    assert_eq!(hls, &hls.clone().with_site_redirects(&[]).unwrap());
    assert_eq!(tracks[0].1[1].stream.line_id(), "2");
    assert!(tracks[1].1[0].stream.is_hls());
    assert_eq!(tracks[1].1[0].stream.quality_id(), "0");
    assert_eq!(tracks[0].1[0].video_codec, crate::VideoCodec::Unknown);
    assert_eq!(tracks[0].1[1].video_codec, crate::VideoCodec::Avc);
    assert_eq!(tracks[1].1[0].video_codec, crate::VideoCodec::Hevc);
    let ids: Vec<_> = tracks.iter().map(|(q, _)| q.id.clone()).collect();
    assert_eq!(crate::lower_playback_quality(SITE, "1", &ids), None);
    assert!(!format!("{tracks:?}").contains("private_fixture"));
    response["room"]["multirates"][2]["live_url"] =
        json!("https://fixture.douyucdn.cn/old.flv?deadline=1");
    let only = playback::tracks(&response, "321").unwrap();
    assert_eq!(only[0].0.id, "0");
    assert_eq!(only[1].1[0].stream.line_id(), "1");
    assert!(
        only.iter()
            .flat_map(|(_, lines)| lines)
            .all(|line| line.stream.is_hls())
    );
}

#[test]
fn hls_requires_an_explicit_allowed_codec_address_and_access() {
    let valid = "https://fixture.douyucdn.cn/live.m3u8";
    for (fields, expected) in [
        (json!({"hls":valid}), SiteError::Unsupported),
        (json!({"hls":valid,"codec":"vp9"}), SiteError::Unsupported),
        (
            json!({"hls":valid,"codec":"hevc","video_codec":"avc"}),
            SiteError::Unsupported,
        ),
        (
            json!({"m3u8_url":valid,"codec":"hevc","drm":"widevine"}),
            SiteError::Forbidden,
        ),
        (
            json!({"hls_url":valid,"codec":"hevc","is_encrypted":true}),
            SiteError::Forbidden,
        ),
        (
            json!({"hls_url":valid,"codec":"hevc","need_login":1}),
            SiteError::Forbidden,
        ),
        (
            json!({"rtmp_url":"https://fixture.douyucdn.cn","rtmp_live":"live.m3u8","codec":"avc"}),
            SiteError::Unsupported,
        ),
        (
            json!({"hls":"https://fixture.douyucdn.cn/a.flv?ext=.m3u8","codec":"avc"}),
            SiteError::Unsupported,
        ),
        (
            json!({"hls":"https://fixture.douyucdn.cn.invalid/a.m3u8","codec":"avc"}),
            SiteError::Unsupported,
        ),
        (
            json!({"hls":"https://fixture.douyucdn.cn/a.m3u8?a=1&amp;expire_time=1","codec":"avc"}),
            SiteError::Expired,
        ),
    ] {
        let mut response = json!({"room":{"room_id":321,"show_status":1,"multirates":[fields]}});
        response["room"]["multirates"][0]["rate"] = json!(0);
        assert_eq!(playback::tracks(&response, "321").err(), Some(expected));
    }
}

#[test]
fn invalid_or_expired_candidates_are_rejected() {
    let mut data = fixture()["detail"].take();
    data["room"]["rate"] = json!(0);
    for address in [
        "rtmp://fixture.douyucdn.cn/a.flv",
        "https://fixture.douyucdn.cn/a.m3u8",
        "https://fixture.douyucdn.cn.invalid/a.flv",
        "https://fixture..douyucdn.cn/a.flv",
        "https://name@fixture.douyucdn.cn/a.flv",
        "https://@fixture.douyucdn.cn/a.flv",
        "https://fixture.douyucdn.cn:8888/a.flv",
        "https://fixture.douyucdn.cn/a.flv#private_fixture",
    ] {
        data["room"]["live_url"] = json!(address);
        assert_eq!(
            playback::tracks(&data, "321").unwrap_err(),
            SiteError::Unsupported
        );
    }
    data["room"]["live_url"] =
        json!("https://fixture.douyucdn.cn/a.flv?expires=4102444800&amp;deadline=1");
    assert_eq!(
        playback::tracks(&data, "321").unwrap_err(),
        SiteError::Expired
    );
    data["room"]["live_url"] = json!("https://fixture.douyucdn.cn/a.flv");
    for name in ["HEVC", "h265", "hvc1", "hev1"] {
        data["room"]["video_codec"] = json!(name);
        assert_eq!(playback::tracks(&data, "321").unwrap().len(), 1);
    }
    data["room"]["video_codec"] = json!("av1");
    assert_eq!(
        playback::tracks(&data, "321").unwrap_err(),
        SiteError::Unsupported
    );
}

#[test]
#[ignore = "显式指定公开房间，检查斗鱼首档和可选第二档 FLV 头"]
fn douyu_public_flv_header() {
    use std::sync::Arc;
    let id = std::env::var("SIMPLE_LIVE_DESKTOP_DOUYU_ROOM")
        .unwrap_or_else(|_| panic!("请显式指定公开房间"));
    positive(&id).expect("请输入数字房号");
    let stop = Arc::new(AtomicBool::new(false));
    let playback = Douyu
        .start_playback(&id, &stop)
        .unwrap_or_else(|e| panic!("playback={}", e.kind()));
    check_header(&playback.sources, stop.clone());
    eprintln!(
        "flv_header=ok qualities={} lines={}",
        playback.qualities.len(),
        playback.sources.len()
    );
    if std::env::var("SIMPLE_LIVE_DESKTOP_DOUYU_CHECK_SWITCH").as_deref() == Ok("1") {
        let quality = playback.qualities.get(1).expect("无第二档清晰度");
        let lines = Douyu
            .streams(&playback.room, quality, &stop)
            .unwrap_or_else(|e| panic!("quality={}", e.kind()));
        assert!(
            lines
                .iter()
                .all(|line| line.stream.quality_id() == quality.id)
        );
        check_header(&lines, stop);
        eprintln!("second_flv_header=ok lines={}", lines.len());
    }
}

fn check_header(lines: &[Source], stop: std::sync::Arc<AtomicBool>) {
    let first = lines
        .iter()
        .find(|line| !line.stream.is_hls())
        .expect("未取得公开 FLV 线路");
    let mut stream = player_net::Stream::open(&first.stream, stop).unwrap_or_else(|e| {
        panic!(
            "open={} status={:?} redirect={:?}",
            e.kind(),
            e.code(),
            e.redirect_reason()
        )
    });
    let mut header = [0; 13];
    let mut used = 0;
    while used < header.len() {
        let n = stream
            .read(&mut header[used..])
            .unwrap_or_else(|e| panic!("read={}", e.kind()));
        assert_ne!(n, 0);
        used += n;
    }
    assert!(header.starts_with(b"FLV\x01") && header[4] & 1 != 0);
}

#[test]
fn fresh_response_discards_expired_or_restricted_lines_and_never_uses_cleartext() {
    let mut data = fixture()["detail"].take();
    data["room"]["multirates"] = json!([
        {"rate":0,"live_url":"https://fixture.douyucdn.cn/old.flv?deadline=1"},
        {"rate":1,"name":"https://private_fixture","live_url":"http://fixture.douyucdn.cn/new.flv"},
        {"rate":1,"live_url":"https://fixture.douyucdn.cn/new.flv"},
        {"rate":2,"need_login":"true","live_url":"https://fixture.douyucdn.cn/protected.flv"},
    ]);
    let refreshed = playback::tracks(&data, "321").unwrap();
    assert_eq!(refreshed.len(), 1);
    assert_eq!(refreshed[0].1.len(), 1);
    assert_eq!(refreshed[0].0.id, "1");
    assert!(!format!("{refreshed:?}").contains("private_fixture"));
    data["room"]["multirates"][1]["live_url"] = json!("https://fixture.douyucdn.cn/new.flv");
    let tls = playback::tracks(&data, "321").unwrap();
    assert_eq!(refreshed[0].1[0].stream, tls[0].1[0].stream);
    data["room"]["drm"] = json!(1);
    assert_eq!(
        playback::tracks(&data, "321").unwrap_err(),
        SiteError::Forbidden
    );
}

#[test]
#[ignore = "斗鱼公开目录、分区、搜索、房间基本信息短测，不请求签名或视频"]
fn douyu_public_catalog() {
    let stop = AtomicBool::new(false);
    let cats = Douyu.categories(&stop).unwrap();
    let area = Douyu.category_rooms(&cats[0], 1, &stop).unwrap();
    let rec = Douyu.recommend(1, &stop).unwrap();
    assert!(rec.has_more);
    let second = Douyu.recommend(2, &stop).unwrap();
    assert!(
        second
            .rooms
            .iter()
            .any(|r| !rec.rooms.iter().any(|p| p.id == r.id))
    );
    let search = Douyu.search("英雄联盟", 1, &stop).unwrap();
    let data = fetch(&rec.rooms[0].id, &stop).unwrap();
    let room = detail(&data, &rec.rooms[0].id).unwrap();
    assert!(room.id == rec.rooms[0].id);
    let result = playback::tracks(&data, &room.id).map(|t| t.len());
    eprintln!(
        "categories={}, category={}, search={}, recommended={}/{}, active={}, public_rates={:?}",
        cats.len(),
        area.rooms.len(),
        search.rooms.len(),
        rec.rooms.len(),
        second.rooms.len(),
        room.live,
        result
    );
}

#[test]
#[ignore = "只检查公开搜索与房间公开字段形态，不请求播放 URL"]
fn douyu_public_search_shape() {
    let stop = AtomicBool::new(false);
    let list = Douyu.search("英雄联盟", 1, &stop).unwrap();
    assert!(!list.rooms.is_empty() && list.has_more);
    let second = Douyu.search("英雄联盟", 2, &stop).unwrap();
    let added = second
        .rooms
        .iter()
        .filter(|n| !list.rooms.iter().any(|r| r.id == n.id))
        .count();
    eprintln!(
        "first={} live={} covers={} second={} newly={added} has_more={}",
        list.rooms.len(),
        list.rooms.iter().filter(|r| r.live).count(),
        list.rooms.iter().filter(|r| !r.cover.is_empty()).count(),
        second.rooms.len(),
        second.has_more
    );
    assert!(added > 0, "没有新的房间");
    let selected = list
        .rooms
        .iter()
        .filter(|r| r.live)
        .max_by_key(|r| r.online)
        .expect("没有公开直播");
    let response = fetch(&selected.id, &stop).unwrap();
    let room = detail(&response, &selected.id).unwrap();
    let info = &response["room"];
    let rates = info["multirates"].as_array();
    let rows = [info, &response["room_args"]]
        .into_iter()
        .chain(rates.into_iter().flatten());
    let mut pairs = 0;
    let mut rate_id = 0;
    let mut direct = 0;
    for row in rows {
        rate_id += usize::from(number(&row["rate"]).is_some());
        pairs += usize::from(row["rtmp_live"].is_string() && row["rtmp_url"].is_string());
        direct += usize::from(
            ["live_url", "hls_url", "m3u8_url", "m3u8", "hls"]
                .iter()
                .any(|k| {
                    row[*k]
                        .as_str()
                        .is_some_and(|s| s.starts_with("https://") || s.starts_with("http://"))
                }),
        );
    }
    eprintln!(
        "live={} cover={} avatar={} rates={} rate_ids={rate_id} direct={direct} pairs={pairs} playable={:?}",
        room.live,
        !room.cover.is_empty(),
        !room.avatar.is_empty(),
        rates.map_or(0, Vec::len),
        playback::tracks(&response, &selected.id).map(|t| t.len())
    );
    assert!(room.id == selected.id && room.live);
    assert!(matches!(
        open_response(&response, &room.id),
        Ok(RoomEntry::Playable(..) | RoomEntry::Preview(_))
    ));
}
