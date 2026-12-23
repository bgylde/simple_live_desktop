import XCTest
@testable import SimpleLive

final class SyncAndLinksTests: XCTestCase {
    func testParseLanAddress() {
        XCTAssertEqual(FormattingHelpers.parseLanAddress("192.168.1.100"), "192.168.1.100")
        XCTAssertEqual(FormattingHelpers.parseLanAddress("http://192.168.1.5:23234/info"), "192.168.1.5")
        XCTAssertEqual(FormattingHelpers.parseLanAddress("10.0.0.8;192.168.1.2"), "10.0.0.8")
        XCTAssertEqual(FormattingHelpers.parseLanAddress("172.16.10.20"), "172.16.10.20")
        XCTAssertNil(FormattingHelpers.parseLanAddress("8.8.8.8"))
        XCTAssertNil(FormattingHelpers.parseLanAddress("127.0.0.1"))
        XCTAssertNil(FormattingHelpers.parseLanAddress("192.168.01.2"))
        XCTAssertNil(FormattingHelpers.parseLanAddress("not-an-ip"))
    }

    func testRoomIdAndUrls() {
        XCTAssertTrue(FormattingHelpers.validRoomId("12345"))
        XCTAssertTrue(FormattingHelpers.validRoomId("abc_DEF-9"))
        XCTAssertFalse(FormattingHelpers.validRoomId("___"))
        XCTAssertFalse(FormattingHelpers.validRoomId("123?a=b"))
        XCTAssertEqual(FormattingHelpers.roomUrl(site: "bilibili", id: "123")?.absoluteString, "https://live.bilibili.com/123")
        XCTAssertEqual(FormattingHelpers.roomUrl(site: "douyu", id: "999")?.absoluteString, "https://www.douyu.com/999")
        XCTAssertEqual(FormattingHelpers.roomUrl(site: "huya", id: "abc")?.absoluteString, "https://www.huya.com/abc")
        XCTAssertEqual(FormattingHelpers.roomUrl(site: "douyin", id: "888")?.absoluteString, "https://live.douyin.com/888")
        XCTAssertNil(FormattingHelpers.roomUrl(site: "unknown", id: "123"))
    }

    func testFormattingHelpers() {
        XCTAssertEqual(FormattingHelpers.audienceLabel(950), "950")
        XCTAssertEqual(FormattingHelpers.audienceLabel(12500), "1.2万")
        XCTAssertEqual(FormattingHelpers.audienceLabel(20000), "2万")
        XCTAssertEqual(FormattingHelpers.audienceLabel(150_000_000), "1.5亿")
        XCTAssertEqual(FormattingHelpers.liveDuration(startedAt: 1000, now: 1030), "开播了不足1分钟")
        XCTAssertEqual(FormattingHelpers.liveDuration(startedAt: 1000, now: 4600), "开播了1小时")
        XCTAssertEqual(FormattingHelpers.liveDuration(startedAt: 1000, now: 5500), "开播了1小时15分钟")
        XCTAssertEqual(FormattingHelpers.historyLabel(watchedAt: "2026-12-23T14:25:00Z", today: "2026-12-23"), "14:25")
        XCTAssertEqual(FormattingHelpers.historyLabel(watchedAt: "2026-10-01T08:00:00Z", today: "2026-12-23"), "10-01 08:00")
        XCTAssertEqual(FormattingHelpers.historyLabel(watchedAt: "2025-10-01T08:00:00Z", today: "2026-12-23"), "2025-10-01 08:00")
    }
}
