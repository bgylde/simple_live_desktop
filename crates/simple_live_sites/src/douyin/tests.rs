use super::*;
use player_net::LiveStream;

#[test]
fn custom_ttwid_is_scoped_to_a_single_visitor() {
    assert!(Douyin::GUEST.ttwid.is_none());
    for raw in ["one%7Ctwo", "ttwid=one%7Ctwo"] {
        let visitor = Douyin::with_ttwid(raw.as_bytes().to_vec()).unwrap();
        let field = visitor.ttwid.unwrap();
        assert!(field.is_sensitive());
        assert_eq!(field, "ttwid=one%7Ctwo");
    }
    for raw in [
        "",
        "ttwid=",
        "sessionid=test",
        "ttwid=test; x=1",
        "a\r\nb",
        "a b",
    ] {
        assert!(Douyin::with_ttwid(raw.as_bytes().to_vec()).is_err());
    }
}

#[test]
fn directory_uses_only_an_active_douyin_login_and_room_honors_revocation() {
    use crate::{AccountProfile, AccountSession, SiteId, account::normalize_cookie};
    let stop = AtomicBool::new(false);
    let check = |site: &Douyin, logged_in: bool| {
        for page in 1..=2 {
            let result = directory_page(site, "109,4", page, &stop, |url, _, cookie| {
                assert!(url.starts_with(WEB));
                assert_eq!(cookie.is_some(), logged_in);
                if let Some(value) = cookie {
                    assert!(value.is_sensitive());
                    assert!(value == "sessionid=fixture; ttwid=sample");
                }
                Err(SiteError::Forbidden)
            });
            assert_eq!(result.err(), Some(SiteError::Forbidden));
        }
    };
    check(&Douyin::GUEST, false);
    check(&Douyin::with_ttwid(b"visitor".to_vec()).unwrap(), false);
    let visitor =
        AccountSession::from_cookie(SiteId::Douyin, b"ttwid=visitor".to_vec(), &stop).unwrap();
    let site = Douyin::with_session(visitor.clone());
    check(&site, false);
    assert!(site.request_cookie().is_some());
    visitor.revoke();
    assert!(site.request_cookie().is_none());

    let login = AccountSession::new(
        SiteId::Douyin,
        AccountProfile {
            site: SiteId::Douyin,
            user_id: "1".into(),
            display_name: "测试".into(),
            visitor_only: false,
            verified_at: 1,
        },
        normalize_cookie(SiteId::Douyin, "sessionid=fixture; ttwid=sample").unwrap(),
    );
    let site = Douyin::with_session(login.clone());
    check(&site, true);
    assert!(site.request_cookie() == site.login_cookie());
    login.revoke();
    check(&site, false);
    assert!(site.request_cookie().is_none());
}

// 只保留解析必需的字段，避免保存线上访客身份、签名地址和完整网页。
fn frame(value: Value) -> String {
    let payload = serde_json::to_string(&format!("2:[\"$\",{value}]\n")).unwrap();
    format!("<script>self.__pace_f.push([1,{payload}])</script>")
}

#[test]
fn category_and_detail_from_static_blocks() {
    let categories = frame(json!({"pathname":"/","categoryData":[{
        "partition":{"id_str":"103","type":4,"title":"游戏"},
        "sub_partition":[{"partition":{"id_str":"42","type":1,"title":"分区"}}]
    }]}));
    let entries = areas(&categories).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].id, "103,4");
    assert_eq!(entries[1].parent_id, "103,4");
    assert_eq!(entries[1].id, "42,1");
    let doc = frame(json!({"state":{"roomStore":{"roomInfo":{}}}}))
        + &frame(json!({"state":{"roomStore":{"roomInfo":{
            "room":{"status":4,"user_count_str":"100"},
            "web_rid":"617", "anchor":{"nickname":"离线主播",
                "avatar_thumb":{"url_list":["https://example.douyinpic.com/a.jpg?signature=sample"]}}
        }}}}));
    let data = embedded(&doc, "roomStore").unwrap();
    let room = metadata(&data["roomInfo"], false).unwrap();
    assert!(!room.live);
    assert_eq!(room.anchor, "离线主播");
    assert_eq!(room.avatar, "https://example.douyinpic.com/a.jpg");
    assert_eq!(room.online, 0);
    assert_eq!(room.id, "617");
    assert_eq!(tracks(&data["roomInfo"]).unwrap_err(), SiteError::Offline);
    assert!(areas("<script>self.__pace_f.push([1,call()])</script>").is_err());
}

#[test]
fn homepage_supplements_only_missing_public_categories() {
    let parent = json!({"partition":{"id_str":"101","type":4,"title":"分类"},
        "sub_partition":[{"partition":{"id_str":"303","type":1,"title":"子分类"}}]});
    let fresh = json!({"partition":{"id_str":"202","type":1,"title":"新增",
        "icon":{"url_list":["https://example.douyinpic.com/icon.png?private=sample"]}}});
    let doc = frame(json!({"categoryData":[parent]}))
        + &frame(json!({
            "recommendCategoryData":[parent,parent["sub_partition"][0],{},fresh,fresh]
        }));
    let categories = areas(&doc).unwrap();
    assert_eq!(categories.len(), 3);
    assert_eq!(categories[1].parent_id, "101,4");
    assert_eq!(categories[2].id, "202,1");
    assert_eq!(categories[2].icon, "https://example.douyinpic.com/icon.png");
    assert_eq!(categories[2].parent_name, "推荐分区");
    assert!(areas(&format!("<title>安全验证</title>{doc}")).is_err());
}

#[test]
fn offline_profile_uses_the_anchor_and_validates_homepage_identity() {
    let mut info = json!({
        "room":{"status":4,"id_str":"90000000000000001","user_count_str":"88",
            "owner":{"nickname":"旧昵称","web_rid":"123","signature":"简介",
                "avatar_thumb":{"url_list":["https://example.douyinpic.com/owner.png"]}}},
        "anchor":{"nickname":"当前昵称","avatar_thumb":{"url_list":["https://invalid.example/no.png"]}}
    });
    let doc = frame(json!([
        {"roomStore":{"roomInfo":{"room":{}}}},
        {"roomStore":{"roomInfo":info}}
    ]));
    let parsed = room_info(&doc, 123).unwrap();
    let room = metadata(&parsed, false).unwrap();
    assert_eq!(room.id, "123");
    assert_eq!(room.anchor, "当前昵称");
    assert_eq!(room.avatar, "https://example.douyinpic.com/owner.png");
    assert_eq!(room.introduction, "简介");
    assert!(!room.live);
    assert_eq!(room.online, 0);
    assert_eq!(room_info(&doc, 456).err(), Some(SiteError::NotFound));
    assert_eq!(initial(&parsed).err(), Some(SiteError::Offline));
    info["room"]["status"] = 2.into();
    assert_eq!(metadata(&info, false).unwrap().anchor, "旧昵称");
    info["room"]["owner"]["nickname"] = "  ".into();
    assert_eq!(metadata(&info, false).unwrap().anchor, "当前昵称");
    info["anchor"]["web_rid"] = "888".into();
    assert_eq!(metadata(&info, false).err(), Some(SiteError::Malformed));
    info["room"]["owner"]["web_rid"] = Value::Null;
    assert_eq!(stable_id(&info), Ok(888));
    info["anchor"]["web_rid"] = "0".into();
    assert_eq!(stable_id(&info), Err(SiteError::Malformed));
}

#[test]
fn room_store_cannot_skip_access_controls_on_initial_records() {
    for (first, expected) in [
        (
            json!({"verify_center_decision_conf":{}}),
            SiteError::VerificationRequired,
        ),
        (
            json!({"roomInfo":{"login_required":true}}),
            SiteError::Forbidden,
        ),
        (
            json!({"roomInfo":{"room":{"is_secret":1}}}),
            SiteError::Forbidden,
        ),
    ] {
        let doc = frame(json!([
            {"roomStore":first},
            {"roomStore":{"roomInfo":{"web_rid":"123","room":{"status":2}}}}
        ]));
        assert_eq!(room_info(&doc, 123).err(), Some(expected));
    }
}

#[test]
fn category_links_and_recommendations_use_public_static_cards() {
    let fixture: Value = serde_json::from_str(include_str!("directory.fixture.json")).unwrap();
    let doc = frame(json!({"roomData":{}, "recommendFeed":{}})) + &frame(fixture);
    let cats = areas(&doc).unwrap();
    for (id, path) in [
        (RECOMMENDED, "categorynew/1_720"),
        (cats[0].id.as_str(), "categorynew/4_109"),
        (cats[1].id.as_str(), "categorynew/1_217"),
    ] {
        let (partition, kind) = partition_ids(id).unwrap();
        assert_eq!(directory_path(partition, kind), path);
    }
    for bad in ["", "0,1", "1,0", "2,3/4", "1,2?next", "1,2,3", "-1,1"] {
        assert_eq!(partition_ids(bad), Err(SiteError::InvalidInput));
    }
    let cards = first_page(&doc).unwrap();
    assert_eq!(cards.rooms.len(), 2);
    assert!(!cards.has_more);
    assert_eq!(cards.rooms[0].id, "101");
    assert_eq!(cards.rooms[0].title, "合成演示甲");
    assert_eq!(cards.rooms[1].anchor, "测试乙");
    assert_eq!(cards.rooms[1].online, 876);
    assert!(
        cards
            .rooms
            .iter()
            .all(|r| r.live && r.site == SITE && r.introduction.is_empty())
    );
    assert!(cards.rooms[0].cover.is_empty() && cards.rooms[0].avatar.is_empty());
}

#[test]
fn restricted_card_keeps_metadata_but_never_requests_cover() {
    let mut info = stream_info();
    info["web_rid"] = "123".into();
    info["room"]["cover"] = json!({"url_list":[
        "https://fixture.douyinpic.com/a.webp?x-expires=4102444800"
    ]});
    assert!(metadata(&info, true).unwrap().directory_cover.is_some());
    for pointer in ["", "/room", "/room/cover"] {
        for key in ["verify_center_decision_conf", "login_required"] {
            let mut restricted = info.clone();
            restricted.pointer_mut(pointer).unwrap()[key] = true.into();
            let card = metadata(&restricted, true).unwrap();
            assert_eq!(card.id, "123");
            assert!(card.cover.is_empty() && card.directory_cover.is_none());
        }
    }
}

#[test]
fn signed_card_is_not_a_room_or_playback_snapshot_field() {
    let mut info = stream_info();
    info["web_rid"] = "123".into();
    info["room"]["cover"] = json!({"url_list":[
        "https://fixture.douyinpic.com/a.webp?x-signature=private_fixture&x-expires=4102444800"
    ]});
    let card = metadata(&info, true).unwrap();
    assert!(card.directory_cover.is_some() && card.cover.is_empty());
    for room in [
        metadata(&info, false).unwrap(),
        initial(&info).unwrap().room,
    ] {
        assert!(room.directory_cover.is_none());
        assert!(room.cover.is_empty());
        assert!(
            [
                &room.id,
                &room.title,
                &room.anchor,
                &room.avatar,
                &room.introduction
            ]
            .into_iter()
            .all(|s| !s.contains("private_fixture"))
        );
    }
}

#[test]
fn public_directory_reassembles_split_records_without_crossing_expressions_or_denials() {
    let chunk = |payload: &str| {
        let literal = serde_json::to_string(payload).unwrap();
        format!("<script>self.__pace_f.push([1,{literal}])</script>")
    };
    let fixture: Value = serde_json::from_str(include_str!("directory.fixture.json")).unwrap();
    let record = format!("2:[\"$\",{fixture}]\n");
    let doc =
        frame(json!({"roomsData":null, "categoryData":null})) + &frame(json!({"roomsData":{}}));
    let cut = record.find("roomsData").unwrap() + 3;
    let mid = record.find("web_rid").unwrap() + 2;
    let first = chunk(&record[..cut]);
    let tail = chunk(&record[cut..mid]) + &chunk(&record[mid..]);
    let whole = format!("{doc}{first}{tail}");
    assert_eq!(first_page(&whole).unwrap().rooms.len(), 2);
    assert_eq!(areas(&whole).unwrap().len(), 2);
    assert!(first_page(&first).is_err());
    let expression = "self.__pace_f.push([1,read()])";
    assert!(first_page(&format!("{first}{expression}{tail}")).is_err());
    let denied = frame(json!({"roomsData":{"verify_center_decision_conf":{}}}));
    assert_eq!(
        first_page(&format!("{doc}{denied}{whole}")).err(),
        Some(SiteError::VerificationRequired)
    );
    let end = frame(json!({"roomsData":{"data":[]}}));
    assert!(
        first_page(&format!("{end}{whole}"))
            .unwrap()
            .rooms
            .is_empty()
    );
}

#[test]
fn directory_skips_only_unaddressable_sessions_and_keeps_the_real_cursor() {
    let mut rows: Vec<_> = (1..=15)
        .map(|id| {
            json!({
                "web_rid":id.to_string(), "room":{"status":2}
            })
        })
        .collect();
    rows[3] = json!({"room":{"id_str":"80000000000000001","status":2}});
    let data = json!({"offset":15,"count":15,"data":rows});
    let page = first_page(&frame(json!({"roomsData":data}))).unwrap();
    assert_eq!(page.rooms.len(), 14);
    assert!(page.has_more);
    assert_eq!(page.rooms[3].id, "5");
    let mut next = json!({"data":data});
    next["data"]["offset"] = 30.into();
    let page = listing(&next, 2, false).unwrap();
    assert!(page.has_more);
    assert_eq!(page.rooms.len(), 14);
    next["data"]["data"][3]["login_required"] = true.into();
    assert_eq!(listing(&next, 2, false).err(), Some(SiteError::Forbidden));
    next["data"]["data"][3] = json!({"room":{"owner":{"web_rid":"9"}},"web_rid":"10"});
    assert_eq!(listing(&next, 2, false).err(), Some(SiteError::Malformed));
}

#[test]
fn public_first_page_continues_only_at_the_api_offset() {
    let row = json!({"web_rid":"123","room":{"owner":{"nickname":"演示"}}});
    let mut data = json!({"count":15,"offset":15,"data":vec![row;15]});
    let read = |data: &Value| first_page(&frame(json!({"roomsData":data}))).unwrap();
    let page = read(&data);
    assert!(page.has_more);
    assert_eq!(page.rooms.len(), 1);
    assert_eq!(page_offset(2, LIST_SIZE).unwrap(), "15");
    data["has_more"] = false.into();
    assert!(!read(&data).has_more);
    data["has_more"] = true.into();
    data["offset"] = 30.into();
    assert!(!read(&data).has_more);
    data["offset"] = 15.into();
    data["count"] = Value::Null;
    assert!(!read(&data).has_more);
}

#[test]
fn public_card_access_errors_and_missing_data_are_not_empty_pages() {
    let mut data = json!({"data":[],"count":15,"offset":0});
    let parse = |data: &Value| first_page(&frame(json!({"roomsData":data})));
    assert!(parse(&data).unwrap().rooms.is_empty());
    data["login_required"] = true.into();
    assert_eq!(parse(&data).err(), Some(SiteError::Forbidden));
    data["verify_center_decision_conf"] = json!({});
    assert_eq!(parse(&data).err(), Some(SiteError::VerificationRequired));
    for (code, expected) in [(403, SiteError::Forbidden), (429, SiteError::RateLimited)] {
        assert_eq!(
            parse(&json!({"data":[],"status_code":code})).err(),
            Some(expected)
        );
    }
    let good = frame(json!({"roomsData":{"data":[]}}));
    assert_eq!(
        first_page(&format!("<title>安全验证</title>{good}")).err(),
        Some(SiteError::VerificationRequired)
    );
    assert_eq!(
        first_page(&frame(json!({"roomData":{},"recommendFeed":{}}))).err(),
        Some(SiteError::Malformed)
    );
    assert!(first_page("self.__pace_f.push([1,getRooms()])").is_err());
    assert!(parse(&json!({"data":[{"room":{"id_str":"111"}}]})).is_err());
}

#[test]
fn list_and_search_have_distinct_envelopes() {
    let item = json!({"title":"<em>音乐</em>直播","status":2,"owner":{"web_rid":"123","nickname":"主播"},
        "room_view_stats":{"display_value":"42"},"cover":{"url_list":["https://bad.example/p.png"]}});
    let row = json!({"web_rid":"123","room":item});
    let list = json!({"data":{"data":[row,row],"has_more":1}});
    let first = listing(&list, 1, false).unwrap();
    assert!(first.has_more);
    assert_eq!(first.rooms.len(), 1);
    assert_eq!(first.rooms[0].title, "音乐直播");
    assert_eq!(first.rooms[0].online, 42);
    assert!(first.rooms[0].cover.is_empty());
    assert!(!listing(&list, 10_000, false).unwrap().has_more);
    let search = json!({"data":[{"lives":{"rawdata":item.to_string()}}],"has_more":false});
    let last = listing(&search, 1, true).unwrap();
    assert!(!last.has_more);
    assert_eq!(last.rooms[0].id, "123");
    assert!(
        listing(&json!({"data":[]}), 1, true)
            .unwrap()
            .rooms
            .is_empty()
    );
    assert!(listing(&json!({"data":[{"lives":{"rawdata":"{"}}]}), 1, true).is_err());
    assert!(metadata(&json!({"web_rid":"456","room":item}), false).is_err());
}

#[test]
fn search_accepts_both_uwp_rawdata_forms_and_checks_outer_limits() {
    let room = json!({"status":2,"owner":{"web_rid":"23"},"stats":{"total_user":33},
        "cover":{"url_list":["https://fixture.douyinpic.com/a.webp?x-expires=4102444800"]}});
    let first = json!({"lives":{"rawdata":room}});
    let second = json!({"lives":{"rawdata":room.to_string()}});
    let one = search_room(&first).unwrap().unwrap();
    assert!(one == search_room(&second).unwrap().unwrap());
    assert_eq!(one.online, 33);
    assert!(one.directory_cover.is_some());
    let rows: Vec<_> = [&first, &second]
        .into_iter()
        .cycle()
        .take(SEARCH_SIZE as usize)
        .collect();
    let page = listing(&json!({"data":rows}), 2, true).unwrap();
    assert!(page.has_more);
    assert_eq!(page.rooms.len(), 1);
    for scope in ["", "/lives"] {
        let mut restricted = first.clone();
        restricted.pointer_mut(scope).unwrap()["login_required"] = true.into();
        let shown = search_room(&restricted).unwrap().unwrap();
        assert_eq!(shown.id, one.id);
        assert!(shown.cover.is_empty() && shown.directory_cover.is_none());
        restricted["lives"]["rawdata"] = Value::Null;
        assert_eq!(search_room(&restricted).err(), Some(SiteError::Forbidden));
    }
    assert_eq!(
        search_room(&json!({"lives":{"verify_center_decision_conf":{}}})).err(),
        Some(SiteError::VerificationRequired)
    );
}

#[test]
fn search_skips_only_valid_session_only_cards_and_retries_empty_continuations() {
    let listed = json!({"lives":{"rawdata":{"owner":{"web_rid":"45"},"status":2}}});
    let temporary = json!({"lives":{"rawdata":{"id_str":"80000000000000001","status":2}}});
    let mut rows = vec![temporary.clone(); SEARCH_SIZE as usize];
    rows[1] = listed;
    let mut data = json!({"data":rows});
    let page = listing(&data, 2, true).unwrap();
    assert!(page.has_more);
    assert_eq!(page.rooms.len(), 1);
    assert_eq!(page.rooms[0].id, "45");
    data["data"][0]["lives"]["rawdata"]["login_required"] = true.into();
    assert_eq!(listing(&data, 2, true).err(), Some(SiteError::Forbidden));
    data["data"][0]["verify_center_decision_conf"] = json!({});
    assert_eq!(
        listing(&data, 2, true).err(),
        Some(SiteError::VerificationRequired)
    );
    for broken in [json!({"data":[temporary]}), json!({"data":[],"has_more":1})] {
        assert_eq!(listing(&broken, 2, true).err(), Some(SiteError::Malformed));
    }
    assert!(
        !listing(&json!({"data":[],"has_more":0}), 2, true)
            .unwrap()
            .has_more
    );
}

#[test]
fn directory_requests_use_the_partition_cursor_and_only_one_fetch_per_page() {
    let stop = AtomicBool::new(false);
    for (id, part, kind) in [(RECOMMENDED, "720", "1"), ("109,4", "109", "4")] {
        let mut seen = HashSet::new();
        for page in 1..=3 {
            let offset = (page - 1) * LIST_SIZE;
            let count = if page == 3 { 2 } else { LIST_SIZE };
            let batch = directory_page(&Douyin::GUEST, id, page, &stop, |url, params, _| {
                let mut rows: Vec<_> = (offset + 1..=offset + count)
                    .map(|n| json!({"web_rid":n.to_string(),"room":{"status":2}}))
                    .collect();
                // 第二页有一张与第一页重叠，第三次请求仍按 30 取数。
                if page == 2 {
                    rows[0]["web_rid"] = "15".into();
                }
                let block = json!({"data":rows,"count":count,"offset":offset + count});
                if page == 1 {
                    assert!(url == format!("{WEB}categorynew/{kind}_{part}") && params.is_empty());
                    return Ok(frame(json!({"roomsData":block})).into_bytes());
                }
                assert!(url == LIST);
                assert!(params.contains(&("partition", part)));
                assert!(params.contains(&("partition_type", kind)));
                assert!(params.contains(&("count", "15")));
                assert!(params.contains(&("offset", if page == 2 { "15" } else { "30" })));
                Ok(json!({"status_code":0,"data":block})
                    .to_string()
                    .into_bytes())
            })
            .unwrap();
            assert_eq!(batch.has_more, page < 3);
            seen.extend(batch.rooms.into_iter().map(|room| room.id));
            assert_eq!(seen.len(), [15, 29, 31][page as usize - 1]);
        }
    }
}

#[test]
fn directory_denial_and_cancellation_never_replay_or_advance() {
    let stop = AtomicBool::new(false);
    let load = |body: &[u8]| {
        directory_page(&Douyin::GUEST, RECOMMENDED, 2, &stop, |_, params, _| {
            assert!(params.contains(&("offset", "15")));
            Ok(body.to_vec())
        })
    };
    assert_eq!(load(b"").err(), Some(SiteError::Forbidden));
    assert_eq!(
        load(br#"{"status_code":429}"#).err(),
        Some(SiteError::RateLimited)
    );
    let pending = directory_page(&Douyin::GUEST, RECOMMENDED, 2, &stop, |_, _, _| {
        stop.store(true, std::sync::atomic::Ordering::Release);
        Ok(Vec::new())
    });
    assert_eq!(pending.err(), Some(SiteError::Cancelled));
    assert_eq!(
        directory_page(
            &Douyin::GUEST,
            RECOMMENDED,
            2,
            &stop,
            |_, _, _| unreachable!()
        )
        .err(),
        Some(SiteError::Cancelled)
    );
}

#[test]
fn directory_empty_continuation_distinguishes_end_from_inconsistent_data() {
    for data in [
        json!({"data":{"data":[],"has_more":true}}),
        json!({"data":{"data":[]},"has_more":"1"}),
    ] {
        assert_eq!(listing(&data, 2, false).err(), Some(SiteError::Malformed));
    }
    for data in [
        json!({"data":{"data":[],"has_more":false,"offset":15}}),
        json!({"data":{"data":[]}}),
    ] {
        let page = listing(&data, 2, false).unwrap();
        assert!(page.rooms.is_empty() && !page.has_more);
    }
}

#[test]
fn directory_challenge_is_identified_before_reading_cards() {
    for title in [
        "<title>安全验证</title>",
        "<title>验证码</title>",
        "<script>var __ac_nonce</script>",
    ] {
        let body = format!("\u{feff}<html>{title}</html>");
        assert_eq!(
            response(body.as_bytes()).err(),
            Some(SiteError::VerificationRequired)
        );
        assert_eq!(
            first_page(&body).err(),
            Some(SiteError::VerificationRequired)
        );
    }
    let value = response(b"\xef\xbb\xbf {\"status_code\":0,\"data\":{\"data\":[]}}").unwrap();
    assert!(!listing(&value, 2, false).unwrap().has_more);
}

#[test]
fn continuation_rejects_replayed_or_skipped_offsets_but_accepts_a_short_tail() {
    let row = json!({"web_rid":"123","room":{"status":2}});
    let mut next = json!({"status_code":0,"data":{"data":[row],"has_more":1,"count":"15"}});
    let parse = |data: &Value| listing(data, 2, false);
    assert!(parse(&next).unwrap().has_more);
    next["data"]["offset"] = "30".into();
    assert!(parse(&next).unwrap().has_more);
    for wrong in [json!(15), json!(29), json!(45), json!("?")] {
        next["data"]["offset"] = wrong;
        assert_eq!(parse(&next).err(), Some(SiteError::Malformed));
    }
    next["data"]["offset"] = 30.into();
    next["data"]["count"] = 1.into();
    assert_eq!(parse(&next).err(), Some(SiteError::Malformed));
    next["data"]["has_more"] = false.into();
    next["data"]["offset"] = 16.into();
    assert!(!parse(&next).unwrap().has_more);
    // 尾批有两行，返回的下一偏移不能只前进一行，即使两行重复。
    next["data"]["data"] = json!([row, row]);
    assert_eq!(parse(&next).err(), Some(SiteError::Malformed));
    next["data"]["offset"] = 17.into();
    assert!(!parse(&next).unwrap().has_more);
    for (code, error) in [(403, SiteError::Forbidden), (429, SiteError::RateLimited)] {
        let denied = json!({"status_code":0,"data":{"status_code":code,"data":[]}});
        assert_eq!(parse(&denied).err(), Some(error));
    }
}

#[test]
fn page_offsets_and_explicit_list_end_follow_the_endpoint() {
    assert_eq!(page_offset(1, LIST_SIZE).unwrap(), "0");
    assert_eq!(page_offset(3, LIST_SIZE).unwrap(), "30");
    assert_eq!(page_offset(3, SEARCH_SIZE).unwrap(), "20");
    assert_eq!(page_offset(10_000, LIST_SIZE).unwrap(), "149985");
    assert_eq!(
        page_offset(10_001, SEARCH_SIZE),
        Err(SiteError::InvalidInput)
    );
    let row = json!({"web_rid":"123","room":{"status":2}});
    let mut data = json!({"data":{"data":vec![row; LIST_SIZE as usize]}});
    let full = listing(&data, 1, false).unwrap();
    assert_eq!(full.rooms.len(), 1);
    assert!(full.has_more);
    data["has_more"] = "false".into();
    assert!(!listing(&data, 1, false).unwrap().has_more);
    data["data"]["has_more"] = "true".into();
    assert!(listing(&data, 1, false).unwrap().has_more);
    data["data"]["has_more"] = "invalid".into();
    assert_eq!(listing(&data, 1, false).err(), Some(SiteError::Malformed));
    assert!(
        !listing(&json!({"data":[],"has_more":1}), 1, true)
            .unwrap()
            .has_more
    );
}

#[test]
fn denials_are_not_empty_results_or_malformed_json() {
    for raw in [
        "",
        "<html>验证</html>",
        r#"{"status_code":2483}"#,
        r#"{"status_code":1,"status_msg":"签名错误"}"#,
        r#"{"status_code":-1,"message":"需要登录"}"#,
        r#"{"status_code":0,"data":{"login_required":true,"data":[]}}"#,
        r#"{"status_code":0,"data":{"message":"LOGIN REQUIRED","data":[]}}"#,
    ] {
        assert_eq!(response(raw.as_bytes()).unwrap_err(), SiteError::Forbidden);
    }
    assert_eq!(
        response(br#"{"status_code":429}"#).unwrap_err(),
        SiteError::RateLimited
    );
    assert_eq!(
        response(br#"{"status_code":410}"#).unwrap_err(),
        SiteError::Expired
    );
    assert_eq!(
        response(br#"{"status_code":0,"verify_center_decision_conf":{}}"#).unwrap_err(),
        SiteError::VerificationRequired
    );
    assert_eq!(
        response(br#"{"status_code":0,"data":{"verify_center_decision_conf":{},"data":[]}}"#)
            .unwrap_err(),
        SiteError::VerificationRequired
    );
    assert_eq!(response(b"{").unwrap_err(), SiteError::Malformed);
    assert_eq!(
        embedded("<title>安全验证</title>", "roomStore").unwrap_err(),
        SiteError::VerificationRequired
    );
    assert_eq!(
        tracks(&json!({"room":{"status":2,"is_paid":1}})).unwrap_err(),
        SiteError::Forbidden
    );
}

fn stream_info() -> Value {
    let stream = json!({"data":{
        "hd":{"main":{"flv":"https://pull.douyincdn.com/live/x.flv?expire=4102444800&sign=example",
            "sdk_params":"{\"VCodec\":\"h264\"}"},
            "backup":{"flv":"https://pull.douyincdn.com/live/y.flv","sdk_params":{"v_codec":"avc"}}},
        "origin":{"main":{"flv":"https://pull.douyincdn.com/live/z.flv","sdk_params":{"VCodec":"h265"}}},
        "sd":{"main":{"flv":"https://pull.douyincdn.com/live/s.flv","sdk_params":{"VCodec":"h264"}}}
    }});
    json!({"room":{"status":2,"stream_url":{"live_core_sdk_data":{"pull_data":{
        "stream_data":stream.to_string(),"options":{"qualities":[
            {"name":"标清","level":1,"sdk_key":"sd"},{"name":"高清","level":2,"sdk_key":"hd"},
            {"name":"原画","level":3,"sdk_key":"origin"}]}
    }}}}})
}

#[test]
fn interaction_is_bound_to_the_exact_playback_room_and_is_optional() {
    let mut info = stream_info();
    info["web_rid"] = "123".into();
    info["room"]["id_str"] = "456".into();
    let url = "wss://webcast3-ws-web-lq.douyin.com/webcast/im/push/v2/?room_id=456&x=sample%2Ftest";
    info["room"]["owner"] = json!({"signature":url});
    info["suggestions"] = json!([{"im_push_url":url}]);
    assert!(with_interaction(&info).unwrap().1.is_none());
    info["im_info"] = json!({"im_push_url":url,"room_id":456});
    let doc = frame(json!({"roomStore":{"roomInfo":info}}));
    let parsed = room_info(&doc, 123).unwrap();
    let (video, chat, additional) = with_interaction(&parsed).unwrap();
    assert_eq!(video.room.id, "123");
    assert_eq!(
        additional
            .iter()
            .map(|s| s.stream.quality_id())
            .collect::<Vec<_>>(),
        ["sd", "origin"]
    );
    let chat = chat.unwrap();
    assert_eq!(chat.as_str(), url);
    assert_eq!(format!("{chat:?}"), "DouyinChat([redacted])");
    for untrusted in [
        json!({"im_push_url":url.replace("=456","=123")}),
        json!({"im_push_url":url,"room_id":"789"}),
        json!({"im_push_url":url,"login_required":true}),
        json!({"im_push_url":url,"verify_center_decision_conf":{}}),
        json!({"im_push_url":url,"ws_url":format!("{url}&extra=1")}),
        json!({"im_push_url":format!("{url}&sessionid_ss=test")}),
        json!({"im_push_url":format!("{url}&room_id=456")}),
        json!({"im_push_url":url.replace("douyin.com","douyin.com.invalid")}),
        json!({"websocketKey":["im_push_url",url]}),
    ] {
        info["im_info"] = untrusted;
        let (video, optional, _) = with_interaction(&info).unwrap();
        assert!(!video.sources.is_empty());
        assert!(optional.is_none());
    }
    info["im_info"] = json!({"im_push_url":url});
    info["room"]["id"] = 789.into();
    assert!(with_interaction(&info).unwrap().1.is_none());
    info["room"]["id"] = 456.into();
    info["room"]["status"] = 4.into();
    assert!(DouyinChat::from_room(&info).is_none());
    assert_eq!(with_interaction(&info).err(), Some(SiteError::Offline));
    let stop = AtomicBool::new(true);
    assert_eq!(
        Douyin::GUEST.start_with_interaction("123", &stop).err(),
        Some(SiteError::Cancelled)
    );
    assert_eq!(
        Douyin::GUEST.open_ticket("123", &stop).err(),
        Some(SiteError::Cancelled)
    );
}

#[test]
fn ticket_retains_only_authorized_lines_in_the_original_order() {
    let mut info = stream_info();
    info["web_rid"] = "123".into();
    let path = sdk_path(&info).unwrap().unwrap();
    let raw = &mut info.pointer_mut(path).unwrap()["stream_data"];
    *raw = serde_json::from_str(raw.as_str().unwrap()).unwrap();
    raw["data"]["origin"]["login_required"] = true.into();
    let sd = &mut raw["data"]["sd"];
    sd["main"]["hls"] = "https://pull.douyincdn.com/live/s.m3u8?sign=example".into();
    sd["backup"] = json!({
        "flv": "https://pull.douyincdn.com/live/stale.flv?expire=1",
        "sdk_params": {"VCodec": "h264"}
    });
    let (playback, _, extra) = with_interaction(&info).unwrap();
    let ids: Vec<_> = playback.qualities.iter().map(|q| q.id.clone()).collect();
    assert_eq!(crate::lower_playback_quality(SITE, "hd", &ids), Some("sd"));
    assert_eq!(crate::lower_playback_quality(SITE, "origin", &ids), None);
    assert_eq!(
        playback
            .qualities
            .iter()
            .map(|q| q.id.as_str())
            .collect::<Vec<_>>(),
        ["hd", "sd"]
    );
    assert_eq!(playback.sources.len(), 2);
    assert!(
        playback
            .sources
            .iter()
            .all(|s| s.stream.quality_id() == "hd")
    );
    assert_eq!(extra.len(), 2);
    assert!(extra.iter().all(|s| s.stream.quality_id() == "sd"));
    assert!(!extra[0].stream.is_hls());
    assert!(extra[1].stream.is_hls());
    assert_eq!(extra[1].stream.line_id(), "2");
    assert!(!format!("{extra:?}").contains("sign="));
    info["room"]["verify_center_decision_conf"] = json!({});
    assert_eq!(
        with_interaction(&info).err(),
        Some(SiteError::VerificationRequired)
    );
}

#[test]
fn h264_ordering_expiry_and_redaction() {
    let result = tracks(&stream_info()).unwrap();
    assert_eq!(result.len(), 3);
    assert_eq!(result[0].0.id, "hd");
    assert_eq!(result[1].0.id, "sd");
    assert_eq!(result[2].0.id, "origin");
    assert_eq!(result[0].1.len(), 2);
    assert_eq!(result[0].1[1].stream.line_id(), "2");
    assert_eq!(result[0].1[1].stream.quality_id(), "hd");
    assert!(!format!("{result:?}").contains("sign="));
    assert_eq!(
        source(
            "https://pull.douyincdn.com/live/x.flv?expire=1",
            "hd",
            1,
            VideoCodec::Unknown
        )
        .unwrap_err(),
        SiteError::Expired
    );
    for url in [
        "https://localhost/live/x.flv",
        "https://pull.douyincdn.com.evil.example/live/a.flv",
        "https://name@pull.douyincdn.com/live/a.flv",
        "https://pull.douyincdn.com/live/a.mpd",
    ] {
        assert!(source(url, "hd", 1, VideoCodec::Unknown).is_err());
    }
}

#[test]
fn hls_is_explicit_and_secondary_to_flv_with_site_redirects() {
    let mut info = stream_info();
    info["web_rid"] = "123".into();
    let path = sdk_path(&info).unwrap().unwrap();
    let hls = "https://fixture.douyinliving.com/a.m3u8?expire=4102444800&signature=sample";
    let data = json!({
        "origin":{"main":{"sdk_params":{"VCodec":"h264"},"hls":hls}},
        "hd":{
            "main":{"sdk_params":{"VCodec":"h265"},"flv":"https://fixture.douyincdn.com/a.flv"},
            "backup":{"sdk_params":{"VCodec":"avc1"},"m3u8":hls,"hls_url":hls}
        }
    });
    info.pointer_mut(path).unwrap()["stream_data"] = json!({"data":data});
    let session = initial(&info).unwrap();
    assert_eq!(session.qualities.len(), 2);
    assert_eq!(session.qualities[0].id, "hd");
    assert_eq!(session.sources.len(), 2);
    assert!(!session.sources[0].stream.is_hls());
    let expected = json!({
        "url": hls,"protocol":"hls","quality_id":"hd","line_id":"2","expires_at":4102444800_u64,
        "headers":{"User-Agent":http::USER_AGENT,"Referer":WEB}
    });
    let direct = LiveStream::from_json(&serde_json::to_vec(&expected).unwrap()).unwrap();
    assert!(session.sources[1].stream.is_hls());
    assert_eq!(
        session.sources[1].stream,
        direct.with_site_redirects(&[]).unwrap()
    );
    assert!(!format!("{:?}", session.sources).contains("signature"));
    info.pointer_mut(path).unwrap()["stream_data"]["data"]["hd"] = Value::Null;
    let only = initial(&info).unwrap();
    assert_eq!(only.sources.len(), 1);
    assert!(only.sources[0].stream.is_hls());
    assert_eq!(only.sources[0].stream.line_id(), "1");
    let main = &mut info.pointer_mut(path).unwrap()["stream_data"]["data"]["origin"]["main"];
    main["drm"] = true.into();
    assert_eq!(initial(&info).err(), Some(SiteError::Forbidden));
    for (line, reason) in [
        (json!({"hls":hls}), SiteError::Unsupported),
        (
            json!({"sdk_params":{"VCodec":"av1"},"m3u8_url":hls}),
            SiteError::Unsupported,
        ),
        (
            json!({"sdk_params":{"VCodec":"h264","drm":true},"hls":hls}),
            SiteError::Forbidden,
        ),
        (
            json!({"sdk_params":{"VCodec":"h264"},"hls":"https://fixture.douyincdn.com/a.m3u8?expire=1"}),
            SiteError::Expired,
        ),
        (
            json!({"sdk_params":{"VCodec":"h264"},"hls":"https://fixture.douyincdn.com.invalid/a.m3u8"}),
            SiteError::Unsupported,
        ),
        (
            json!({"sdk_params":{"VCodec":"h264"},"hls":"https://fixture.douyincdn.com/a.flv?type=.m3u8"}),
            SiteError::Unsupported,
        ),
    ] {
        info.pointer_mut(path).unwrap()["stream_data"]["data"]["origin"]["main"] = line;
        assert_eq!(initial(&info).err(), Some(reason));
    }
}

#[test]
fn mixed_codec_prefers_usable_avc_and_never_invents_a_fallback() {
    let mut info = stream_info();
    info["web_rid"] = "123".into();
    let path = sdk_path(&info).unwrap().unwrap();
    let main = "https://pull.douyincdn.com/live/primary.flv";
    let backup = "https://pull.douyincdn.com/live/backup.flv";
    let data = json!({"hd":{
        "main":{"flv":main,"sdk_params":{"video_codec":"hVc1"}},
        "backup":{"flv":backup,"sdk_params":"{\"VCodec\":\"AVC1\"}"}
    }});
    info.pointer_mut(path).unwrap()["stream_data"] = json!({"data":data});
    let result = initial(&info).unwrap();
    assert_eq!(result.qualities.len(), 1);
    assert_eq!(result.sources.len(), 2);
    assert_eq!(result.sources[0].video_codec, VideoCodec::Avc);
    assert_eq!(result.sources[1].video_codec, VideoCodec::Hevc);
    assert_eq!(
        result.sources[0].stream,
        source(backup, "hd", 1, VideoCodec::Avc).unwrap().stream
    );
    assert_eq!(
        result.sources[1].stream,
        source(main, "hd", 2, VideoCodec::Hevc).unwrap().stream
    );
    info.pointer_mut(path).unwrap()["stream_data"]["data"]["hd"]["backup"]["login_required"] =
        true.into();
    for codec in ["H265", "HEVC", "hvc1", "HEV1"] {
        info.pointer_mut(path).unwrap()["stream_data"]["data"]["hd"]["main"]["sdk_params"] =
            json!({"v_codec":codec});
        let result = initial(&info).unwrap();
        assert_eq!(result.sources.len(), 1);
        assert_eq!(
            result.sources[0].stream,
            source(main, "hd", 1, VideoCodec::Hevc).unwrap().stream
        );
    }
    info.pointer_mut(path).unwrap()["stream_data"]["data"]["hd"]["main"]["is_paid"] = true.into();
    assert_eq!(initial(&info).err(), Some(SiteError::Forbidden));
    info.pointer_mut(path).unwrap()["stream_data"]["data"]["hd"]["main"]["verify_center_decision_conf"] =
        json!({});
    assert_eq!(initial(&info).err(), Some(SiteError::VerificationRequired));
    for params in [
        json!(null),
        json!("bad"),
        json!({"VCodec":"AV1"}),
        json!({"VCodec":"AVC","v_codec":"H265"}),
    ] {
        assert_eq!(
            candidate(&json!({"flv":main,"sdk_params":params})).err(),
            Some(SiteError::Unsupported)
        );
    }
    assert_eq!(
        candidate(&json!({"flv":main,"sdk_params":{"VCodec":"HEVC","need_sign":1}})).err(),
        Some(SiteError::Forbidden)
    );
}

#[test]
fn expired_avc_does_not_preempt_live_hevc_and_restrictions_take_priority() {
    let mut info = stream_info();
    info["web_rid"] = "123".into();
    let path = sdk_path(&info).unwrap().unwrap();
    let fresh = "https://pull.douyincdn.com/live/fresh.flv?expire=4102444800";
    let expired = "https://pull.douyincdn.com/live/stale.flv?expire=1";
    for (avc, hevc) in [("main", "backup"), ("backup", "main")] {
        let mut hd = json!({});
        hd[avc] = json!({"flv":expired,"sdk_params":{"VCodec":"avc1"}});
        hd[hevc] = json!({"flv":fresh,"sdk_params":{"VCodec":"hevc"}});
        info.pointer_mut(path).unwrap()["stream_data"] = json!({"data":{"hd":hd}});
        let session = initial(&info).unwrap();
        assert_eq!(session.sources.len(), 1);
        assert_eq!(
            session.sources[0].stream,
            source(fresh, "hd", 1, VideoCodec::Unknown).unwrap().stream
        );

        info.pointer_mut(path).unwrap()["stream_data"]["data"]["hd"][hevc]["flv"] =
            "https://pull.douyincdn.com/live/other.flv?wsTime=1".into();
        assert_eq!(initial(&info).err(), Some(SiteError::Expired));
        info.pointer_mut(path).unwrap()["stream_data"]["data"]["hd"][hevc]["is_paid"] = true.into();
        assert_eq!(initial(&info).err(), Some(SiteError::Forbidden));
        info.pointer_mut(path).unwrap()["stream_data"]["data"]["hd"][avc]["verify_center_decision_conf"] =
            json!({});
        assert_eq!(initial(&info).err(), Some(SiteError::VerificationRequired));
    }
}

#[test]
fn protected_parent_cannot_be_overridden_by_public_looking_urls() {
    let mut info = stream_info();
    info["web_rid"] = "123".into();
    let page = frame(json!({"roomStore":{"verify_center_decision_conf":{},"roomInfo":info}}));
    assert_eq!(
        room_info(&page, 123).err(),
        Some(SiteError::VerificationRequired)
    );
    let path = sdk_path(&info).unwrap().unwrap();
    let data = &mut info.pointer_mut(path).unwrap()["stream_data"];
    *data = serde_json::from_str(data.as_str().unwrap()).unwrap();
    data["data"]["hd"]["is_paid"] = true.into();
    let variants = tracks(&info).unwrap();
    assert_eq!(variants.len(), 2);
    assert_eq!(variants[0].0.id, "sd");
    assert_eq!(variants[1].0.id, "origin");
    info.pointer_mut(path).unwrap()["stream_data"]["data"]["origin"]["need_sign"] = true.into();
    info.pointer_mut(path).unwrap()["stream_data"]["data"]["sd"]["login_required"] = true.into();
    assert_eq!(tracks(&info).err(), Some(SiteError::Forbidden));
    info["room"]["stream_url"]["verify_center_decision_conf"] = json!({});
    assert_eq!(tracks(&info).err(), Some(SiteError::VerificationRequired));
}

#[test]
fn public_flv_sources_pin_initial_domains_and_allow_site_redirects() {
    for (index, host) in [(1, "primary.douyinliving.com"), (2, "backup.douyincdn.com")] {
        let path = format!("{host}/live/f.flv?expire=4102444800&key=%2F");
        let expected = json!({
            "url": format!("https://{path}"),
            "headers": {"User-Agent": http::USER_AGENT, "Referer": WEB},
            "line_id": index.to_string(), "quality_id": "hd", "expires_at": 4102444800_u64,
        });
        // 同时覆盖跳转策略、原 URL 的编码、受限请求头及有效期。
        let initial = LiveStream::from_json(&serde_json::to_vec(&expected).unwrap()).unwrap();
        let allowed = initial.clone().with_site_redirects(&[]).unwrap();
        for scheme in ["http", "https"] {
            let candidate = source(
                &format!("{scheme}://{path}"),
                "hd",
                index,
                VideoCodec::Unknown,
            )
            .unwrap();
            assert_eq!(candidate.stream, allowed);
            assert_ne!(candidate.stream, initial);
        }
    }
    for bad in [
        "https://douyincdn.com/live/f.flv",
        "https://.douyincdn.com/live/f.flv",
        "https://otherdouyinliving.com/live/f.flv",
        "https://cdn.example/live/f.flv",
        "https://node.douyinliving.com:8080/live/f.flv",
        "https://node.douyincdn.com/live/watch?file=f.flv",
        "https://node.douyincdn.com/live/f.flv#fragment",
        "//node.douyincdn.com/live/f.flv",
    ] {
        assert!(source(bad, "hd", 1, VideoCodec::Unknown).is_err());
    }
}

#[test]
fn invalid_input_and_cancellation_do_no_io() {
    let cancel = AtomicBool::new(false);
    assert_eq!(
        Douyin::GUEST.recommend(0, &cancel).err(),
        Some(SiteError::InvalidInput)
    );
    assert_eq!(
        Douyin::GUEST.search(" ", 1, &cancel).err(),
        Some(SiteError::InvalidInput)
    );
    assert_eq!(
        Douyin::GUEST
            .category_rooms(
                &Category {
                    id: "4,2&aid=123".into(),
                    ..Default::default()
                },
                1,
                &cancel
            )
            .err(),
        Some(SiteError::InvalidInput)
    );
    assert_eq!(
        Douyin::GUEST.room_detail("3/../5", &cancel).err(),
        Some(SiteError::InvalidInput)
    );
    let stop = AtomicBool::new(true);
    assert_eq!(
        Douyin::GUEST.categories(&stop).err(),
        Some(SiteError::Cancelled)
    );
    assert_eq!(
        Douyin::GUEST.room_detail("1", &stop).err(),
        Some(SiteError::Cancelled)
    );
    assert_eq!(
        Douyin::GUEST.recommend(1, &stop).err(),
        Some(SiteError::Cancelled)
    );
    assert_eq!(
        Douyin::GUEST.recommend(2, &stop).err(),
        Some(SiteError::Cancelled)
    );
    assert_eq!(
        Douyin::GUEST.search("音乐", 2, &stop).err(),
        Some(SiteError::Cancelled)
    );
    assert_eq!(
        Douyin::GUEST.start_playback("1", &stop).err(),
        Some(SiteError::Cancelled)
    );
    assert_eq!(
        Douyin::GUEST.start_playback("../a", &cancel).err(),
        Some(SiteError::InvalidInput)
    );
}

#[test]
fn public_room_stream_data_is_a_reference_not_a_signed_payload() {
    let info = include_str!("room.fixture.json");
    let mut record: Value = serde_json::from_str(info).unwrap();
    let raw = record["stream_data"].take().to_string();
    let cut = raw.find("sdk_params").unwrap();
    let mut doc = frame(json!({"roomStore":{"roomInfo":{}}}));
    for piece in [
        format!("8:[0]\n1a:T{:x},", raw.len()),
        raw[..cut].to_string(),
        format!("{}9:[]\n", &raw[cut..]),
    ] {
        let wire = serde_json::to_string(&piece).unwrap();
        doc.push_str(&format!("<script>self.__pace_f.push([1,{wire}])</script>"));
    }
    doc.push_str(&frame(
        json!({"state":{"roomStore":{"roomInfo":record["roomInfo"]}}}),
    ));
    let mut parsed = room_info(&doc, 123).unwrap();
    assert!(metadata(&parsed, false).unwrap().live);
    resolve_streams(&doc, &mut parsed).unwrap();
    let variants = tracks(&parsed).unwrap();
    assert_eq!(variants.len(), 3);
    assert_eq!(variants[0].0.id, "origin");
    assert_eq!(variants[0].1.len(), 2);
    assert_eq!(variants[1].0.id, "sd");
    assert_eq!(variants[1].1.len(), 1);
    assert_eq!(variants[1].1[0].stream.quality_id(), "sd");
    assert_eq!(variants[2].0.id, "hd");
    assert_eq!(variants[2].1.len(), 1);
    assert!(!format!("{variants:?}").contains("fixture"));
    let launch = initial(&parsed).unwrap();
    assert!(launch.room.live);
    assert_eq!(launch.room.id, "123");
    assert_eq!(launch.qualities.len(), 3);
    assert_eq!(launch.qualities[0].id, "origin");
    assert_eq!(launch.sources.len(), 2);
    assert!(
        launch
            .sources
            .iter()
            .all(|line| line.stream.quality_id() == "origin")
    );
    assert!(room_info(&doc, 124).is_err());
    assert!(
        source(
            "http://fixture.douyinliving.com.invalid/live/f.flv",
            "hd",
            1,
            VideoCodec::Unknown
        )
        .is_err()
    );
    assert_eq!(
        source(
            "https://fixture.douyinliving.com/x.flv?wsTime=1&expire=4102444800",
            "hd",
            1,
            VideoCodec::Unknown
        )
        .unwrap_err(),
        SiteError::Expired
    );
}

#[test]
fn alternate_config_and_stale_or_restricted_room_do_not_mix() {
    let mut info = stream_info();
    info["web_rid"] = "123".into();
    info["web_stream_url"] = info["room"]["stream_url"].take();
    assert_eq!(initial(&info).unwrap().qualities[0].id, "hd");
    info["room"]["status"] = 4.into();
    assert_eq!(initial(&info).err(), Some(SiteError::Offline));
    info["room"]["status"] = 2.into();
    info["web_stream_url"]["live_core_sdk_data"]["pull_data"]["login_required"] = true.into();
    assert_eq!(initial(&info).err(), Some(SiteError::Forbidden));
    let mut info = stream_info();
    info["web_rid"] = "123".into();
    let pull = &mut info["room"]["stream_url"]["live_core_sdk_data"]["pull_data"];
    pull["stream_data"] = json!({"data":{"hd":{"main":{
        "flv":"https://fixture.douyinliving.com/live/f.flv?expire=1",
        "sdk_params":{"VCodec":"h264"}}}}});
    assert_eq!(initial(&info).err(), Some(SiteError::Expired));
}

#[test]
fn truncated_or_unsafe_pace_records_are_rejected() {
    for data in [
        "1a:T100,abc",
        "1a:T80001,{}",
        "1a:T1,中",
        "1a:J2,{}",
        "2a:T2,{}",
    ] {
        let payload = serde_json::to_string(data).unwrap();
        let doc = format!("self.__pace_f.push([1,{payload}])");
        assert!(pace::text(&doc, "$1a").is_err());
    }
    assert!(pace::text("", "$external").is_err());
    let data = frame(json!({"roomStore":{"roomInfo":{"web_rid":"12","room":{"status":2}}}}));
    assert_eq!(
        room_info(&format!("<title>安全验证</title>{data}"), 12).unwrap_err(),
        SiteError::VerificationRequired
    );
    assert_eq!(
        room_info(
            &frame(json!({"roomStore":{"roomInfo":{"web_rid":"12","room":{}}}})),
            12
        )
        .unwrap_err(),
        SiteError::NotFound
    );
    assert_eq!(
        tracks(&json!({"room":{"status":0}})).unwrap_err(),
        SiteError::Offline
    );
}

#[test]
#[ignore = "公开推荐和第一个父分区的静态卡片，只输出计数，不访问房间和播放源"]
fn public_directory_first_page() {
    let stop = AtomicBool::new(false);
    let check = |page: Page| {
        assert!(!page.rooms.is_empty());
        assert!(
            page.rooms
                .iter()
                .all(|r| r.site == SITE && positive(&r.id).is_ok())
        );
        eprintln!(
            "cards={} covers={} more={}",
            page.rooms.len(),
            page.rooms
                .iter()
                .filter(|r| !r.cover.is_empty() || r.directory_cover.is_some())
                .count(),
            page.has_more
        );
    };
    check(Douyin::GUEST.recommend(1, &stop).unwrap());
    let cats = Douyin::GUEST.categories(&stop).unwrap();
    check(
        Douyin::GUEST
            .category_rooms(cats.first().expect("no partitions"), 1, &stop)
            .unwrap(),
    );
}

#[test]
#[ignore = "单次检查公开直播间的关注开播状态，不请求播放源。可设置 SIMPLE_LIVE_DESKTOP_DOUYIN_ROOM"]
fn public_favorite_live_status() -> SiteResult<()> {
    let stop = AtomicBool::new(false);
    let id =
        std::env::var("SIMPLE_LIVE_DESKTOP_DOUYIN_ROOM").unwrap_or_else(|_| "416144012050".into());
    let live = Douyin::GUEST.live_status(&id, &stop)?;
    eprintln!("live={live}");
    Ok(())
}

#[test]
#[ignore = "单次公开推荐页结构核对。只输出字段计数，不访问脚本和房间"]
fn public_directory_shape() -> SiteResult<()> {
    Douyin::GUEST
        .recommend(1, &AtomicBool::new(false))
        .map(|_| ())
}

pub(super) fn directory_shape(doc: &str, page: &Page, partition: u64, kind: u64) -> SiteResult<()> {
    let path = directory_path(partition, kind);
    let block = embedded(doc, "roomsData")?;
    let selected = embedded(doc, "partitionData").unwrap_or(Value::Null);
    eprintln!(
        "partition_fields={} direct_match={} nested_match={} subgroups={} next_cursor={} next_link={}",
        selected.as_object().map_or(0, |map| map.len()),
        number(&selected["id_str"]) == Some(partition) && number(&selected["type"]) == Some(kind),
        number(&selected["partition"]["id_str"]) == Some(partition)
            && number(&selected["partition"]["type"]) == Some(kind),
        selected["sub_partition"].as_array().map_or(0, Vec::len),
        block.get("next_cursor").is_some(),
        block.get("next_url").is_some(),
    );
    let frames: String = pace::frames(doc).collect();
    let ids = frames
        .split("\"web_rid\":")
        .skip(1)
        .filter_map(|tail| {
            let id = serde_json::Deserializer::from_str(tail)
                .into_iter::<Value>()
                .next()?
                .ok()?;
            required(&id).ok()
        })
        .collect::<HashSet<_>>();
    eprintln!(
        "cards={} more={} distinct_profiles={} blocks={} pace_frames={} paging_links={}",
        page.rooms.len(),
        page.has_more,
        ids.len(),
        frames.matches("\"roomsData\":").count(),
        pace::frames(doc).count(),
        doc.split("href=\"")
            .skip(1)
            .filter_map(|s| s.split_once('"').map(|(href, _)| href))
            .filter(|href| href.contains(&path) && href.contains('?'))
            .count()
    );
    let fields = block.as_object().ok_or(SiteError::Malformed)?;
    eprintln!(
        "fields={} count_ok={} offset_ok={} has_more={} cursor={} page={} offset_links={}",
        fields.len(),
        number(&block["count"]) == Some(u64::from(LIST_SIZE)),
        number(&block["offset"]) == Some(u64::from(LIST_SIZE)),
        fields.contains_key("has_more"),
        frames.matches("\"cursor\":").count(),
        frames.matches("\"page\":").count(),
        frames.matches("offset=").count()
    );
    Ok(())
}

#[test]
#[ignore = "单次匿名检查推荐第二页。遇到验证或拒绝时只报告状态，不重试"]
fn public_directory_next_page() {
    let stop = AtomicBool::new(false);
    match Douyin::GUEST.recommend(2, &stop) {
        Ok(page) => eprintln!("cards={} more={}", page.rooms.len(), page.has_more),
        Err(
            e @ (SiteError::Forbidden | SiteError::RateLimited | SiteError::VerificationRequired),
        ) => eprintln!("page2={}", e.kind()),
        Err(e) => panic!("page2={}", e.kind()),
    }
}

#[test]
#[ignore = "真实续载要求首批可继续且第二批有新房间。站点拒绝即失败，不重试"]
fn public_directory_continuation() -> SiteResult<()> {
    let stop = AtomicBool::new(false);
    check_continuation(|page| Douyin::GUEST.recommend(page, &stop))
}

#[test]
#[ignore = "显式单独检查首个公开父分区的前两批，必须有真实增量"]
fn public_category_continuation() -> SiteResult<()> {
    let stop = AtomicBool::new(false);
    let categories = Douyin::GUEST.categories(&stop)?;
    eprintln!(
        "categories={} parents={}",
        categories.len(),
        categories
            .iter()
            .filter(|item| item.id == item.parent_id)
            .count()
    );
    let category = categories
        .iter()
        .find(|item| item.id == item.parent_id && item.id != RECOMMENDED)
        .ok_or(SiteError::NotFound)?;
    check_continuation(|page| Douyin::GUEST.category_rooms(category, page, &stop))
}

fn check_continuation(load: impl Fn(u32) -> SiteResult<Page>) -> SiteResult<()> {
    let first = load(1)?;
    eprintln!("first={} more={}", first.rooms.len(), first.has_more);
    assert!(first.has_more && !first.rooms.is_empty());
    let second = load(2)?;
    let new = second
        .rooms
        .iter()
        .filter(|item| !first.rooms.iter().any(|old| old.id == item.id))
        .count();
    eprintln!(
        "first={} second={} new={new}",
        first.rooms.len(),
        second.rooms.len()
    );
    assert!(new > 0);
    Ok(())
}

#[test]
#[ignore = "单次公开直播搜索，只输出状态与数量，不访问房间或重试"]
fn public_search_first_page() -> SiteResult<()> {
    let page = Douyin::GUEST.search("音乐", 1, &AtomicBool::new(false))?;
    eprintln!("search_cards={} more={}", page.rooms.len(), page.has_more);
    assert!(!page.rooms.is_empty());
    Ok(())
}

#[test]
#[ignore = "仅显式指定获准的公开直播房间，单页元数据和一条 HTTPS FLV 的 13 字节头"]
fn public_flv_header() {
    use std::sync::Arc;
    let id = std::env::var("SIMPLE_LIVE_DESKTOP_DOUYIN_ROOM").expect("请显式指定公开房间");
    let stop = Arc::new(AtomicBool::new(false));
    let (session, chat) = Douyin::GUEST
        .start_with_interaction(&id, &stop)
        .unwrap_or_else(|e| panic!("playback={}", e.kind()));
    eprintln!(
        "qualities={} primary_lines={} interaction_endpoint={}",
        session.qualities.len(),
        session.sources.len(),
        chat.is_some(),
    );
    let line = session
        .sources
        .iter()
        .find(|s| !s.stream.is_hls())
        .expect("no public FLV");
    let mut stream = player_net::Stream::open(&line.stream, stop)
        .unwrap_or_else(|e| panic!("open={} status={:?}", e.kind(), e.code()));
    let mut header = [0; 13];
    let mut pos = 0;
    while pos < header.len() {
        let n = stream
            .read(&mut header[pos..])
            .unwrap_or_else(|e| panic!("read={}", e.kind()));
        assert_ne!(n, 0);
        pos += n;
    }
    assert!(header.starts_with(b"FLV\x01") && header[4] & 1 != 0);
    eprintln!("flv_header=ok");
}

#[test]
#[ignore = "匿名网络短测，允许受限并单独报告。可设置 SIMPLE_LIVE_DESKTOP_DOUYIN_ROOM 指定公开房间"]
fn douyin_public() {
    use std::sync::Arc;
    fn report<T>(name: &str, result: SiteResult<T>) -> Option<T> {
        match result {
            Ok(v) => Some(v),
            Err(
                e @ (SiteError::Forbidden
                | SiteError::VerificationRequired
                | SiteError::RateLimited
                | SiteError::Offline
                | SiteError::Unsupported),
            ) => {
                eprintln!("{name}={}", e.kind());
                None
            }
            Err(e) => panic!("{name}={}", e.kind()),
        }
    }
    let stop = Arc::new(AtomicBool::new(false));
    if let Some(cats) = report("categories", Douyin::GUEST.categories(&stop)) {
        eprintln!("categories={}", cats.len());
        assert!(!cats.is_empty());
        if let Some(page) = report(
            "partition",
            Douyin::GUEST.category_rooms(&cats[0], 1, &stop),
        ) {
            eprintln!("partition={}", page.rooms.len());
        }
    }
    if let Some(page) = report("recommended", Douyin::GUEST.recommend(1, &stop)) {
        eprintln!("recommended={}", page.rooms.len());
    }
    if let Some(page) = report("search", Douyin::GUEST.search("音乐", 1, &stop)) {
        eprintln!("search={}", page.rooms.len());
    }
    let id =
        std::env::var("SIMPLE_LIVE_DESKTOP_DOUYIN_ROOM").unwrap_or_else(|_| "416144012050".into());
    let Some(room) = report("detail", Douyin::GUEST.room_detail(&id, &stop)) else {
        return;
    };
    eprintln!("detail=ok live={}", room.live);
    if !room.live {
        return;
    }
    let Some(q) = report("qualities", Douyin::GUEST.qualities(&room, &stop)) else {
        return;
    };
    eprintln!("qualities={}", q.len());
    let Some(lines) = report("streams", Douyin::GUEST.streams(&room, &q[0], &stop)) else {
        return;
    };
    eprintln!("streams={}", lines.len());
    let Some(line) = lines.iter().find(|s| !s.stream.is_hls()) else {
        return;
    };
    let mut stream = player_net::Stream::open(&line.stream, stop).unwrap();
    let mut header = [0; 13];
    let mut n = 0;
    while n < header.len() {
        let count = stream.read(&mut header[n..]).unwrap();
        assert_ne!(count, 0);
        n += count;
    }
    assert!(header.starts_with(b"FLV\x01") && header[4] & 1 != 0);
    eprintln!("flv_header=ok");
}
