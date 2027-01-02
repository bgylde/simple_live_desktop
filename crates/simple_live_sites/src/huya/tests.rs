use super::*;
use serde_json::json;

const DOC: &str = include_str!("../../tests/fixtures/huya.html");

#[test]
fn anchor_search_uses_the_user_group_and_its_live_flag() {
    let data = json!({"response":{"1":{"docs":[
        {"room_id":7,"game_nick":"甲","gameLiveOn":false},
        {"room_id":8,"game_nick":"乙","gameLiveOn":true}
    ]}, "3":{"docs":[]}}});
    let page = parse_listing(&data, 1, Some("1")).unwrap();
    assert_eq!(page.rooms[1].anchor, "乙");
    assert!(!page.rooms[0].live && page.rooms[1].live);
}

fn fixture_stream(doc: &str, id: u64) -> SiteResult<Value> {
    streaming(doc, &variable(doc, "var TT_ROOM_DATA")?, id)
}

fn fixture_room(doc: &str) -> SiteResult<Room> {
    detail(
        &variable(doc, "var TT_ROOM_DATA")?,
        &variable(doc, "var TT_PROFILE_INFO")?,
        "1234",
    )
}

#[test]
fn pages_and_float_category_ids() {
    let groups = areas(
        &json!({"status":200.0,"data":[{"gid":42.0,"gameFullName":"分区"}]}),
        "1",
        "父分区",
    )
    .unwrap();
    assert_eq!(groups[0].id, "42");
    assert_eq!(number(&json!(42.5)), None);
    let list = json!({"status":200,"data":{"page":1,"totalPage":2,"datas":[{"profileRoom":"1234","roomName":"房间"}]}});
    let result = listing(&list, 1, false).unwrap();
    assert!(result.has_more);
    assert_eq!(result.rooms[0].title, "房间");
    assert!(listing(&list, 2, false).is_err());
    let search =
        json!({"response":{"3":{"numFound":1,"docs":[{"room_id":"1234","game_nick":"测试主播"}]}}});
    let page = listing(&search, 1, true).unwrap();
    assert_eq!(page.rooms.len(), 1);
    assert!(!page.has_more);
    let empty = json!({"response":{"3":{"numFound":0,"docs":[]}}});
    assert!(listing(&empty, 1, true).unwrap().rooms.is_empty());
    assert!(listing(&json!({}), 1, true).is_err());
}

#[test]
fn mixed_search_and_directory_batches_use_uwp_titles_and_original_sizes() {
    let mut docs =
        vec![json!({"room_id":42,"game_roomName":"房间","game_introduction":"简介"}); 20];
    docs[1] = Value::Null;
    docs[2] = json!({"room_id":"0"});
    docs[3] = json!({"room_id":43,"game_introduction":"备用"});
    let mut prefix = vec![json!({"room_id":1}); 20];
    prefix.extend(docs);
    let mut data = json!({"response":{"3":{"start":"0","docs":prefix}}});
    let page = listing(&data, 2, true).unwrap();
    assert_eq!(page.rooms.len(), 2);
    assert_eq!(page.rooms[0].title, "房间");
    assert_eq!(page.rooms[1].title, "备用");
    assert!(page.has_more);
    data["response"]["3"]["numFound"] = json!(40);
    assert!(!listing(&data, 2, true).unwrap().has_more);
    data["response"]["3"]["numFound"] = json!(41);
    assert!(listing(&data, 2, true).unwrap().has_more);
    let directory = json!({"status":200,"data":{"page":2,"totalPage":3,"datas":[
        {}, {"profileRoom":"bad"}, {"profileRoom":42,"introduction":"简介","roomName":"房间"}
    ]}});
    let page = listing(&directory, 2, false).unwrap();
    assert_eq!(page.rooms.len(), 1);
    assert_eq!(page.rooms[0].title, "简介");
    assert!(page.has_more);
}

#[test]
fn broken_and_stale_pages_do_not_silently_end_the_list() {
    for block in [
        json!({"docs":[{}],"numFound":21}),
        json!({"docs":[],"numFound":41}),
        json!({"docs":[{"room_id":1}],"start":0,"numFound":42}),
        json!({"docs":[{"room_id":1}],"numFound":"bad"}),
    ] {
        assert_eq!(
            listing(&json!({"response":{"3":block}}), 2, true).err(),
            Some(SiteError::Malformed)
        );
    }
    for rows in [json!([]), json!([{"profileRoom":0}])] {
        let data = json!({"status":200,"data":{"page":2,"totalPage":3,"datas":rows}});
        assert_eq!(listing(&data, 2, false).err(), Some(SiteError::Malformed));
    }
    let mut data = json!({"status":403,"response":{"3":{"docs":[{"room_id":1}]}}});
    assert_eq!(listing(&data, 1, true).err(), Some(SiteError::Forbidden));
    data["status"] = json!(200);
    data["response"]["3"]["status"] = json!(429);
    assert_eq!(listing(&data, 1, true).err(), Some(SiteError::RateLimited));
}

#[test]
fn empty_multi_stream_info_falls_back_to_default_quality_and_labels_cdn() {
    let mut stream = fixture_stream(DOC, 1234).unwrap();
    stream["vMultiStreamInfo"] = json!([]);
    let q = playback::qualities(&stream).unwrap();
    assert_eq!(q.len(), 1);
    assert_eq!(q[0].id, "0");
    assert_eq!(q[0].label, "原画");
    let items = playback::sources(&stream, &q[0]).unwrap();
    assert!(!items.is_empty());
    assert!(items[0].label.contains("线路 1 ("));
}

#[test]
fn bounded_json_prefix_does_not_execute_script() {
    let room = fixture_room(DOC).unwrap();
    assert!(room.live);
    assert_eq!(room.online, 101);
    assert_eq!(room.anchor, "测试主播");
    let stream = fixture_stream(DOC, 1234).unwrap();
    let q = playback::qualities(&stream).unwrap();
    assert_eq!(q.len(), 2);
    let ids: Vec<_> = q.iter().map(|quality| quality.id.clone()).collect();
    assert_eq!(crate::lower_playback_quality(SITE, "0", &ids), Some("2000"));
    let items = playback::sources(&stream, &q[1]).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].stream.quality_id(), "2000");
    assert!(!format!("{items:?}").contains("wsSecret"));
    assert_eq!(fixture_stream(DOC, 55).unwrap_err(), SiteError::NotFound);
    assert_eq!(object("function() {}").unwrap_err(), SiteError::Malformed);
}

#[test]
fn hdr_neither_hides_the_same_bitrate_nor_becomes_a_default() {
    let mut stream = fixture_stream(DOC, 1234).unwrap();
    stream["vMultiStreamInfo"] = json!([
        {"iBitRate":0,"iCodecType":0,"sDisplayName":"原画 HDR"},
        {"iBitRate":2000,"iCodecType":0,"sDisplayName":"超清 hdr"},
        {"iBitRate":2000,"iCodecType":0,"sDisplayName":"普通超清"},
    ]);
    let list = playback::qualities(&stream).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].label, "普通超清");
    assert_eq!(
        playback::sources(&stream, &list[0]).unwrap()[0]
            .stream
            .quality_id(),
        "2000"
    );
    stream["vMultiStreamInfo"].as_array_mut().unwrap().pop();
    assert_eq!(playback::qualities(&stream), Err(SiteError::Unsupported));
}

#[test]
fn extra_huya_cdn_supports_public_redirects() {
    let mut stream = fixture_stream(DOC, 1234).unwrap();
    let line = &mut stream["data"][0]["gameStreamInfoList"][1];
    line["sCdnType"] = json!("CX");
    line["sFlvAntiCode"] = json!("wsTime=f4865700&amp;wsSecret=fixture");
    let quality = playback::qualities(&stream).unwrap().remove(0);
    let sources = playback::sources(&stream, &quality).unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(
        sources[0].stream,
        sources[0].stream.clone().with_site_redirects(&[]).unwrap()
    );
    assert_eq!(sources[0].video_codec, crate::VideoCodec::Unknown);
    for (name, expected) in [
        ("264", crate::VideoCodec::Avc),
        ("265", crate::VideoCodec::Hevc),
        ("other", crate::VideoCodec::Unknown),
    ] {
        stream["data"][0]["gameStreamInfoList"][1]["sFlvAntiCode"] = json!(format!(
            "wsTime=f4865700&amp;wsSecret=fixture&amp;codec={name}"
        ));
        assert_eq!(
            playback::sources(&stream, &quality).unwrap()[0].video_codec,
            expected
        );
    }
}

#[test]
fn stale_and_protected_room_checks() {
    let paid = DOC.replace("\"isPayRoom\":0", "\"isPayRoom\":1");
    assert_eq!(
        fixture_stream(&paid, 1234).unwrap_err(),
        SiteError::Forbidden
    );
    let offline = DOC.replace("\"isOn\":true", "\"isOn\":false");
    assert!(!fixture_room(&offline).unwrap().live);
    assert_eq!(
        fixture_stream(&offline, 1234).unwrap_err(),
        SiteError::Offline
    );
    let old = fixture_stream(&DOC.replace("f4865700", "1"), 1234).unwrap();
    let q = playback::qualities(&old).unwrap().remove(0);
    assert_eq!(playback::sources(&old, &q).unwrap_err(), SiteError::Expired);
    let bad = fixture_stream(&DOC.replace("fixture.huya.com", "127.0.0.1"), 1234).unwrap();
    assert_eq!(
        playback::sources(&bad, &q).unwrap_err(),
        SiteError::Unsupported
    );
}

#[test]
fn search_slices_the_source_before_dedup_and_bounds_the_request() {
    let docs: Vec<_> = (1..=60).map(|i| json!({"room_id":i})).collect();
    let mut data = json!({"response":{"3":{"start":0,"docs":docs,"numFound":60}}});
    let page = listing(&data, 3, true).unwrap();
    assert_eq!(
        (page.rooms.len(), page.rooms[0].id.as_str(), page.has_more),
        (20, "41", false)
    );
    assert_eq!(search_window(1), (0, 40));
    assert_eq!(search_window(9), (0, 200));
    assert_eq!(search_window(10), (0, 200));
    assert_eq!(search_window(11), (200, 20));
    assert_eq!(search_window(10_000), (199980, 20));
    data["response"]["3"]["start"] = json!(40);
    assert!(listing(&data, 3, true).is_err());
    data["response"]["3"]["start"] = json!(0);
    data["response"]["3"]["docs"]
        .as_array_mut()
        .unwrap()
        .truncate(40);
    assert!(listing(&data, 3, true).is_err());
}

#[test]
fn search_keeps_a_filtered_tail_and_does_not_skip_the_prefetched_rows() {
    let docs: Vec<_> = (1..=58).map(|id| json!({"room_id":id})).collect();
    let data = json!({"response":{"3":{"start":0,"docs":docs,"numFound":60}}});
    let first = listing(&data, 1, true).unwrap();
    let second = listing(&data, 2, true).unwrap();
    let last = listing(&data, 3, true).unwrap();
    assert!(first.has_more && second.has_more && !last.has_more);
    assert_eq!(first.rooms[0].id, "1");
    assert_eq!(second.rooms[0].id, "21");
    assert_eq!(last.rooms[0].id, "41");
    assert_eq!(last.rooms.len(), 18);
}

#[test]
#[ignore = "匿名公开搜索三批，不记录实际房间或返回正文"]
fn public_search_continuation() -> SiteResult<()> {
    let stop = AtomicBool::new(false);
    let mut ids = std::collections::HashSet::new();
    for n in 1..=3 {
        let batch = Huya.search("英雄联盟", n, &stop)?;
        let before = ids.len();
        let count = batch.rooms.len();
        assert!(count <= 20 && (n == 3 || batch.has_more));
        for row in batch.rooms {
            assert!(!row.id.is_empty() && !row.title.is_empty());
            ids.insert(row.id);
        }
        eprintln!("batch={n} count={count} distinct={}", ids.len());
        assert!(ids.len() > before);
    }
    Ok(())
}

#[test]
#[ignore = "公开匿名回环以外的虎牙目录及推荐首页房间短测，只读 13 字节"]
fn huya_public_catalog_and_header() {
    use std::sync::Arc;
    let cancel = Arc::new(AtomicBool::new(false));
    let cats = Huya.categories(&cancel).unwrap();
    assert!(!cats.is_empty());
    let category = Huya.category_rooms(&cats[0], 1, &cancel).unwrap();
    let search = Huya.search("英雄联盟", 1, &cancel).unwrap();
    let rec = Huya.recommend(1, &cancel).unwrap();
    eprintln!(
        "categories={}, category={}, search={}, recommended={}",
        cats.len(),
        category.rooms.len(),
        search.rooms.len(),
        rec.rooms.len()
    );
    let id = &rec.rooms[0].id;
    let room = Huya.room_detail(id, &cancel).unwrap();
    let channel = huya_channel(id, &cancel).unwrap();
    assert!(channel.iter().all(|n| *n != 0));
    let q = Huya.qualities(&room, &cancel).unwrap();
    let sources = Huya.streams(&room, &q[0], &cancel).unwrap();
    eprintln!("qualities={}, lines={}", q.len(), sources.len());
    let mut stream = player_net::Stream::open(&sources[0].stream, cancel).unwrap();
    let mut data = [0; 13];
    let mut n = 0;
    while n < data.len() {
        let count = stream.read(&mut data[n..]).unwrap();
        assert_ne!(count, 0);
        n += count;
    }
    assert!(data.starts_with(b"FLV\x01") && data[4] & 1 == 1);
}

#[test]
fn cancellable_before_io() {
    let stop = AtomicBool::new(true);
    assert_eq!(huya_channel("42", &stop), Err(SiteError::Cancelled));
    assert_eq!(Huya::chat_channel("42", &stop), Err(SiteError::Cancelled));
}

#[test]
fn headline_uid_is_optional_and_independent_of_channel_registration() {
    let stream = fixture_stream(DOC, 1234).unwrap();
    let mut profile = variable(DOC, "var TT_PROFILE_INFO").unwrap();
    let ids = [123, 111, 222];
    assert_eq!(channel(&profile, &stream), Some((ids, None)));
    for lp in [
        json!(null),
        json!(0),
        json!(-1),
        json!("bad"),
        json!(u64::MAX),
    ] {
        profile["lp"] = lp;
        assert_eq!(channel(&profile, &stream), Some((ids, None)));
    }
    for lp in [json!(7_654_321_090_u64), json!("7654321090")] {
        profile["lp"] = lp;
        assert_eq!(channel(&profile, &stream), Some((ids, Some(7_654_321_090))));
    }
    profile["yyid"] = Value::Null;
    assert!(channel(&profile, &stream).is_none());
}

#[test]
fn headline_uid_comes_from_the_matching_room_profile() {
    let doc = DOC.replace(r#""yyid":123"#, r#""yyid":123,"lp":"7654321090""#);
    let profile = variable(&doc, "var TT_PROFILE_INFO").unwrap();
    let stream = fixture_stream(&doc, 1234).unwrap();
    assert_eq!(
        channel(&profile, &stream),
        Some(([123, 111, 222], Some(7_654_321_090)))
    );

    let (playback, interaction) = initial(&doc, "1234").unwrap();
    assert!(!playback.sources.is_empty());
    assert!(matches!(
        interaction,
        Some(Interaction::HuyaWithPresenter {
            channel: [123, 111, 222],
            presenter: 7_654_321_090
        })
    ));
    let stale = doc.replacen(r#""profileRoom":1234"#, r#""profileRoom":5678"#, 1);
    assert_eq!(initial(&stale, "1234").err(), Some(SiteError::NotFound));
}

#[test]
fn initial_selection_reuses_room_and_obeys_access_checks() {
    let (entry, interaction) = initial(DOC, "1234").unwrap();
    assert!(matches!(
        interaction,
        Some(Interaction::Huya([123, 111, 222]))
    ));
    assert_eq!(entry.room.id, "1234");
    assert_eq!(entry.qualities[0].id, entry.sources[0].stream.quality_id());
    assert_eq!(
        initial(&DOC.replace("\"isSecret\":0", "\"isSecret\":1"), "1234").err(),
        Some(SiteError::Forbidden)
    );
    assert_eq!(
        Huya.start_playback("1234", &AtomicBool::new(true)).err(),
        Some(SiteError::Cancelled)
    );
}

#[test]
fn interaction_uses_first_complete_channel_and_does_not_gate_video() {
    let missing = DOC.replace("\"lSubChannelId\":222", "\"lSubChannelId\":0");
    let (entry, interaction) = initial(&missing, "1234").unwrap();
    assert!(interaction.is_none() && !entry.sources.is_empty());
    let second = missing.replace(
        "\"sCdnType\":\"HS\"",
        "\"lChannelId\":7,\"lSubChannelId\":8,\"sCdnType\":\"HS\"",
    );
    let (_, interaction) = initial(&second, "1234").unwrap();
    assert!(matches!(interaction, Some(Interaction::Huya([123, 7, 8]))));
}

#[test]
#[ignore = "虎牙公开推荐第一间，检查单条线路持续读包 4 秒。不保存内容及地址"]
fn public_continuous_flv() {
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let page = Huya.recommend(1, &cancel).unwrap();
    let entry = Huya.start_playback(&page.rooms[0].id, &cancel).unwrap();
    let index = std::env::var("SIMPLE_LIVE_DESKTOP_HUYA_LINE")
        .ok()
        .map_or(0, |s| s.parse::<usize>().unwrap());
    eprintln!("lines={} selected={index}", entry.sources.len());
    let mut stream = player_net::Stream::open(&entry.sources[index].stream, cancel).unwrap();
    let mut buf = [0; 32 * 1024];
    let mut prefix = Vec::new();
    let mut bytes = 0usize;
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(4) {
        let n = stream
            .read_until(&mut buf, t + Duration::from_secs(6))
            .unwrap();
        if n == 0 {
            panic!(
                "提前结束 elapsed_ms={} bytes={bytes}",
                t.elapsed().as_millis()
            )
        }
        prefix.extend_from_slice(&buf[..n.min(4 - prefix.len())]);
        bytes += n;
    }
    assert!(prefix == b"FLV\x01" && bytes > 13);
    eprintln!("sustained_ms={} bytes={bytes}", t.elapsed().as_millis());
}
