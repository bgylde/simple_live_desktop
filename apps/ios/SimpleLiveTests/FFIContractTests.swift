import XCTest
@testable import SimpleLive

final class FFIContractTests: XCTestCase {
    func testCoreApiVersionAndSample() {
        XCTAssertEqual(coreApiVersion(), 2)
        let sample = contractSample()
        XCTAssertEqual(sample.room.site, "huya")
        XCTAssertEqual(sample.room.id, "123")
        XCTAssertEqual(sample.room.title, "测试 🌅")
        XCTAssertEqual(sample.items.count, 2)
        XCTAssertEqual(sample.items[0].color, -1)
        XCTAssertEqual(UInt32(bitPattern: sample.items[1].color), 0xffaa_bbcc)
        XCTAssertEqual(sample.items[1].placement, "top")
    }

    func testLibraryFollowHistoryKeywordsAndUndo() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let db = try LiveLibrary(path: dir.appendingPathComponent("test.db").path)
        let room = contractSample().room

        XCTAssertFalse(try db.followed(site: room.site, id: room.id))
        try db.follow(room: room, enabled: true)
        XCTAssertTrue(try db.followed(site: room.site, id: room.id))

        try db.watched(room: room)
        let history = try db.watchHistory(page: 1)
        XCTAssertEqual(history.records.count, 1)

        try db.saveKeywords(data: Data("[\"屏蔽词\"]".utf8))
        XCTAssertEqual(try db.keywords(), ["屏蔽词"])
        let undone = try db.undo()
        XCTAssertGreaterThanOrEqual(undone, 1)
        XCTAssertTrue(try db.keywords().isEmpty)
    }

    func testQrAndOverlayLayout() throws {
        let qr = try encodeQr(text: "192.168.1.10")
        XCTAssertGreaterThan(qr.side, 8)
        XCTAssertEqual(qr.modules.count, Int(qr.side * qr.side))

        XCTAssertTrue(validOverlayPatterns(patterns: ["^666+$"]))
        XCTAssertFalse(validOverlayPatterns(patterns: ["[unclosed"]))

        let layout = try XCTUnwrap(createOverlayLayout(config: OverlayConfig(
            widthDp: 800,
            heightDp: 450,
            fontDp: 18,
            areaPercent: 50,
            blocked: ["广告"],
            patterns: []
        )))
        let items = [
            ChatItem(text: "广告消息", color: -1, placement: "scroll"),
            ChatItem(text: "测试弹幕", color: -1, placement: "scroll"),
        ]
        let needed = try XCTUnwrap(layout.prepare(batchId: 1, nowMs: 0, items: items))
        XCTAssertEqual(needed, [1])
        let frame = try XCTUnwrap(layout.place(batchId: 1, nowMs: 0, widthsDp: [0, 80]))
        XCTAssertEqual(frame.added.count, 1)
        XCTAssertEqual(frame.blocked, 1)
    }

    func testMultiPlatformAccountFfiContract() throws {
        let snapshots = allAccountSnapshots()
        XCTAssertEqual(snapshots.count, 4)
        for site in ["bilibili", "douyu", "huya", "douyin"] {
            let cfg = try accountWebConfig(site: site)
            XCTAssertEqual(cfg.site, site)
            XCTAssertTrue(cfg.loginUrl.hasPrefix("https://"))
            XCTAssertFalse(cfg.allowedHosts.isEmpty)
            XCTAssertFalse(cfg.cookieUrls.isEmpty)
            XCTAssertFalse(cfg.requiredCookies.isEmpty)
            XCTAssertEqual(cfg.nativeQr, site == "bilibili")
            XCTAssertFalse(accountValidateCookies(site: site, rawCookie: "foo=bar"))
        }
        XCTAssertTrue(accountValidateCookies(site: "bilibili", rawCookie: "SESSDATA=sample"))
        XCTAssertTrue(accountValidateCookies(site: "douyu", rawCookie: "acf_uid=1; acf_auth=ok"))
    }
}
