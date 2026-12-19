use super::*;
use header::{HeaderMap, HeaderValue, LOCATION};

fn short(raw: &str) -> Chain {
    let share = parse(raw).unwrap().unwrap();
    assert!(share.room_id().is_none());
    assert_eq!(format!("{share:?}"), "Share([redacted])");
    let Target::Short(url) = share.target else {
        unreachable!()
    };
    Chain::new(share.site, url)
}

fn location(raw: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(LOCATION, HeaderValue::from_str(raw).unwrap());
    headers
}

#[test]
fn direct_and_embedded_room_links_resolve_without_io() {
    for (raw, site, id) in [
        (
            "复制这段文字【直播】https://live.bilibili.com/blanc/12?token=ignored 进入",
            "bilibili",
            "12",
        ),
        ("HTTPS://LIVE.BILIBILI.COM:443/007/", "bilibili", "007"),
        (
            "房间：https://www.huya.com/live123，点击打开",
            "huya",
            "live123",
        ),
        ("http://huya.com:80/45?source=ignored#ignored", "huya", "45"),
        ("推荐 https://douyu.com/game_a-1/", "douyu", "game_a-1"),
        ("(https://www.douyu.com/42)", "douyu", "42"),
        ("分享https://live.douyin.com/123。", "douyin", "123"),
        (
            "https://webcast.amemv.com/douyin/webcast/reflow/1234567890123456789/?x=ignored",
            "douyin",
            "1234567890123456789",
        ),
    ] {
        let share = parse(raw).unwrap().unwrap();
        assert_eq!(share.site(), site);
        assert_eq!(share.room_id(), Some(id));
        assert_eq!(share.resolve(&AtomicBool::new(false)).unwrap(), id);
    }
    for text in ["", "   ", "006", "直播音乐"] {
        assert!(parse(text).unwrap().is_none());
    }
}

#[test]
fn bare_links_share_the_https_allowlist_but_redirects_still_need_a_scheme() {
    for (raw, site, id) in [
        ("直播LIVE.BILIBILI.COM:443/blanc/7?x=1", "bilibili", "7"),
        ("分享 (douyu.com/a_b-1)", "douyu", "a_b-1"),
        ("看看【m.huya.com/abc】", "huya", "abc"),
        ("live.douyin.com/24#ignore", "douyin", "24"),
        ("webcast.amemv.com/reflow/2345/", "douyin", "2345"),
    ] {
        let share = parse(raw).unwrap().unwrap();
        assert_eq!(share.site(), site);
        assert_eq!(share.room_id(), Some(id));
    }
    let mut chain = short("快看 b23.tv/A_b-1/?x=ignored");
    assert_eq!(chain.url.as_str(), "https://b23.tv/A_b-1/");
    assert_eq!(
        chain.step(302, &location("live.bilibili.com/7")),
        Err(SiteError::Forbidden)
    );
    assert_eq!(
        short("v.douyin.com/ABC").url.as_str(),
        "https://v.douyin.com/ABC"
    );
    for text in ["AC/DC", "音乐 / 直播", "直播.音乐", "www.huya.com"] {
        assert!(parse(text).unwrap().is_none());
    }
}

#[test]
fn ambiguous_and_disguised_links_never_become_requests() {
    for raw in [
        "live.bilibili.com/1 www.huya.com/a",
        "b23.tv/abc，https://b23.tv/abc",
        "https://v.douyin.com/abc b23.tv/abc",
        "user@www.huya.com/abc",
        "www.huya.com@other.invalid/abc",
        "www.huya.com.bad.invalid/abc",
        ".www.huya.com/abc",
        "www.huya.com:80/abc",
        "live.bilibili.com/1%2F2",
        "live.bilibili.com/1/2",
        "v.douyin.com/../abc",
        "www.huya.com?x=ignored",
        "user@访客www.huya.com/abc",
        "bad.invalid/a?url=直播https://b23.tv/abc",
        "https://www.huya.com/1 https://b23.tv/AbC",
        "https://b23.tv/abc，https://b23.tv/abc",
        "https://example.invalid/?next=https://b23.tv/abc",
        "javascript:https://b23.tv/abc",
        "https://@b23.tv/abc",
        "https://user:pass@live.bilibili.com/12",
        "https://v.douyin.com@other.invalid/abc",
        "https://v.douyin.com.bad.invalid/abc",
        "http://127.0.0.1/abc",
        "https://[::1]/abc",
        "https://b23.tv:8443/abc",
        "https://b23.tv./abc",
        "https://%6223.tv/abc",
        "https://b23.tv/../abc",
        "https://b23.tv/%2e%2e/abc",
        "https://b23.tv/abc%2Fextra",
        "https://b23.tv/abc\\extra",
        "https://live.bilibili.com/1%2F2",
        "https://live.bilibili.com/1/2",
        "https://live.douyin.com/0",
        "https://www.huya.com/",
        "https://douyu.com/../42",
        "https://webcast.amemv.com/reflow/1/more",
        "https://v.douyin.com/?code=a",
        "file:///live.bilibili.com/1",
        "//v.douyin.com/abc",
    ] {
        assert_eq!(parse(raw).unwrap_err(), SiteError::InvalidInput);
    }
    assert!(parse(&"x".repeat(MAX_INPUT + 1)).is_err());
    assert!(parse(&format!("https://b23.tv/{}", "x".repeat(65))).is_err());
}

#[test]
fn synthetic_short_links_only_retain_the_short_code_and_final_room_id() {
    let mut chain = short("分享：http://b23.tv/ABC123?secret=ignored#ignored");
    assert_eq!(chain.url.as_str(), "https://b23.tv/ABC123");
    assert_eq!(
        chain.step(301, &location("/Next?tracking=ignored")),
        Ok(None)
    );
    assert_eq!(chain.url.as_str(), "https://b23.tv/Next");
    assert_eq!(
        chain.step(
            302,
            &location("https://live.bilibili.com/blanc/12?token=ignored")
        ),
        Ok(Some("12".into()))
    );
    let mut chain = short("直播分享 https://v.douyin.com/A_b-1/ 复制此链接");
    assert_eq!(chain.url.as_str(), "https://v.douyin.com/A_b-1/");
    assert_eq!(
        chain.step(307, &location("https://webcast.amemv.com/douyin/webcast/reflow/1234567890123456789/?tracking=ignored")),
        Ok(Some("1234567890123456789".into()))
    );
}

#[test]
fn short_link_chain_rejects_cross_site_credentials_and_unapproved_routes() {
    let mut chain = short("https://b23.tv/ABC");
    for destination in [
        "https://v.douyin.com/ABC",
        "https://live.douyin.com/123",
        "https://www.huya.com/123",
        "https://127.0.0.1/abc",
        "https://bad.invalid/abc",
        "https://b23.tv:8080/abc",
        "https://@b23.tv/abc",
        "https://user:pass@live.bilibili.com/123",
        "https://passport.bilibili.com/login",
        "https://www.bilibili.com/video/xyz",
        "http://b23.tv/def",
        "//b23.tv/abc",
        "/../DEF",
        "https://live.bilibili.com/1%2F2",
        "https://unsafe.invalid/?target=https://live.bilibili.com/1",
    ] {
        assert_eq!(
            chain.step(302, &location(destination)),
            Err(SiteError::Forbidden)
        );
    }
    assert!(chain.previous.is_empty());
    assert_eq!(
        chain.step(302, &location("/verify")),
        Err(SiteError::VerificationRequired)
    );
}

#[test]
fn denial_missing_location_repetition_and_hop_limit_stop_resolution() {
    let mut chain = short("https://b23.tv/First");
    let headers = location("https://live.bilibili.com/123");
    for (status, error) in [
        (200, SiteError::Forbidden),
        (403, SiteError::Forbidden),
        (404, SiteError::NotFound),
        (408, SiteError::Timeout),
        (410, SiteError::Expired),
        (412, SiteError::VerificationRequired),
        (429, SiteError::RateLimited),
    ] {
        assert_eq!(chain.step(status, &headers), Err(error));
    }
    assert_eq!(
        chain.step(302, &HeaderMap::new()),
        Err(SiteError::Malformed)
    );
    let mut doubled = headers.clone();
    doubled.append(LOCATION, HeaderValue::from_static("/Second"));
    assert_eq!(chain.step(302, &doubled), Err(SiteError::Malformed));
    assert_eq!(
        chain.step(302, &location("/First?x=ignored")),
        Err(SiteError::Malformed)
    );
    assert_eq!(chain.step(303, &location("/Second")), Ok(None));
    assert_eq!(
        chain.step(302, &location("/First")),
        Err(SiteError::Malformed)
    );
    assert_eq!(chain.step(308, &location("/Third")), Ok(None));
    assert_eq!(
        chain.step(302, &location("/Fourth")),
        Err(SiteError::Malformed)
    );
    assert_eq!(chain.step(302, &headers), Ok(Some("123".into())));
}

#[test]
fn cancelled_before_resolution_never_starts_network() {
    for raw in ["https://live.douyin.com/12", "https://v.douyin.com/AbC/"] {
        let share = parse(raw).unwrap().unwrap();
        assert_eq!(
            share.resolve(&AtomicBool::new(true)),
            Err(SiteError::Cancelled)
        );
    }
}
