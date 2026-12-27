import UIKit
import XCTest
@testable import SimpleLive

final class StorageSettingsAndSyncTests: XCTestCase {
    private func makeTempDir() throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("sl-tests-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    func testLibraryActorFullCrudTagsHistoryUndo() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let actor = LibraryActor(databasePath: dir.appendingPathComponent("lib.db").path)
        let room1 = RoomInfo(site: "bilibili", id: "100", title: "房间1", anchor: "主播1", cover: "", avatar: "", online: 10, live: true)
        let room2 = RoomInfo(site: "huya", id: "200", title: "房间2", anchor: "主播2", cover: "", avatar: "", online: 20, live: false)

        try await actor.setFollow(room: room1, enabled: true)
        try await actor.setFollow(room: room2, enabled: true)
        let followed1 = try await actor.isFollowed(site: "bilibili", id: "100")
        XCTAssertTrue(followed1)
        let favorites = try await actor.favorites()
        XCTAssertEqual(favorites.count, 2)

        try await actor.setFollow(room: room2, enabled: false)
        let favoritesAfter = try await actor.favorites()
        XCTAssertEqual(favoritesAfter.count, 1)

        // Tags export + CAS save + stale CAS rejection
        let initialTags = try await actor.tagsData()
        let nextTags = Data("""
        [{"id":"tag-1","tag":"常用","userId":[]}]
        """.utf8)
        try await actor.saveTags(expected: initialTags, next: nextTags)
        let updatedTags = try await actor.tagsData()
        XCTAssertTrue(String(decoding: updatedTags, as: UTF8.self).contains("常用"))

        do {
            try await actor.saveTags(expected: initialTags, next: Data("[]".utf8))
            XCTFail("Expected stale CAS saveTags to throw")
        } catch {
            // Expected conflict error
        }

        // Watch history CRUD
        try await actor.recordWatch(room: room1)
        try await actor.recordWatch(room: room2)
        let history1 = try await actor.watchHistory()
        XCTAssertEqual(history1.count, 2)
        try await actor.removeHistory(site: "huya", id: "200")
        let history2 = try await actor.watchHistory()
        XCTAssertEqual(history2.count, 1)
        try await actor.clearHistory()
        let history3 = try await actor.watchHistory()
        XCTAssertTrue(history3.isEmpty)

        // Keywords + undo
        try await actor.saveKeywords(["测试屏蔽A", "测试屏蔽B"])
        let savedWords = try await actor.keywords()
        XCTAssertEqual(savedWords, ["测试屏蔽A", "测试屏蔽B"])
        let undone = try await actor.undo()
        XCTAssertGreaterThanOrEqual(undone, 1)
        let undoneWords = try await actor.keywords()
        XCTAssertTrue(undoneWords.isEmpty)
    }

    func testAppSettingsPersistenceClampingAndReset() throws {
        let suiteName = "com.simple-live.tests.settings.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let settings = AppSettings(defaults: defaults)
        settings.themeMode = .dark
        settings.autoUpdateFollowDuration = 5000 // clamped to 1439
        settings.updateFollowThreadCount = 99 // clamped to 20
        settings.timerMinutes = 0 // clamped to 1
        settings.roomTimerMinutes = 2000 // clamped to 1439
        settings.homeOrder = ["follow", "unknown", "recommend", "follow"]
        settings.siteOrder = ["huya", "invalid", "bilibili"]
        settings.danmaku = DanmakuSettings(
            size: 100, // clamped to 40
            speed: 77, // invalid -> 100
            area: 5, // clamped to 10
            opacity: 200, // clamped to 100
            fps: 120,
            color: false,
            messages: false,
            superChats: true,
            patterns: ["^test$"],
            adaptive: false,
            topMargin: 80, // clamped to 48
            bottomMargin: -5, // clamped to 0
            fontWeight: 12 // clamped to 9
        )
        settings.chatAppearance = ChatAppearance(size: 50, gap: -3, bubbles: true)

        XCTAssertEqual(settings.followWorkerLimit(), 20)
        settings.updateFollowThreadCount = 0
        XCTAssertEqual(settings.followWorkerLimit(), AppSettings.automaticFollowWorkers)

        // Reload from same UserDefaults
        let reloaded = AppSettings(defaults: defaults)
        XCTAssertEqual(reloaded.themeMode, .dark)
        XCTAssertEqual(reloaded.autoUpdateFollowDuration, 1439)
        XCTAssertEqual(reloaded.timerMinutes, 1)
        XCTAssertEqual(reloaded.roomTimerMinutes, 1439)
        XCTAssertEqual(reloaded.homeOrder.prefix(2), ["follow", "recommend"])
        XCTAssertEqual(reloaded.homeOrder.count, HomePageId.defaultOrder.count)
        XCTAssertEqual(reloaded.siteOrder.prefix(2), ["huya", "bilibili"])
        XCTAssertEqual(reloaded.siteOrder.count, PlatformInfo.defaultOrder.count)
        XCTAssertEqual(reloaded.danmaku.size, 40)
        XCTAssertEqual(reloaded.danmaku.speed, 100)
        XCTAssertEqual(reloaded.danmaku.area, 10)
        XCTAssertEqual(reloaded.danmaku.opacity, 100)
        XCTAssertEqual(reloaded.danmaku.topMargin, 48)
        XCTAssertEqual(reloaded.danmaku.bottomMargin, 0)
        XCTAssertEqual(reloaded.danmaku.fontWeight, 9)
        XCTAssertEqual(reloaded.danmaku.patterns, ["^test$"])
        XCTAssertEqual(reloaded.chatAppearance.size, 36)
        XCTAssertEqual(reloaded.chatAppearance.gap, 0)
        XCTAssertTrue(reloaded.chatAppearance.bubbles)

        // Reset preserves regex patterns
        reloaded.resetProfile()
        XCTAssertEqual(reloaded.themeMode, .system)
        XCTAssertEqual(reloaded.danmaku.size, 16)
        XCTAssertEqual(reloaded.danmaku.patterns, ["^test$"])
    }

    func testPlaybackDiagnosticsLogDeduplicationRotationAndPrivacy() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let suiteName = "com.simple-live.tests.diag.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let settings = AppSettings(defaults: defaults)
        let log = PlaybackDiagnosticsLog(settings: settings, directory: dir)

        // Disabled writes nothing
        log.recordStart(bufferProfile: .balanced)
        let empty = await log.readLines()
        XCTAssertEqual(empty, [])

        log.setEnabled(true)
        // Deduplicate consecutive identical events
        log.recordStart(bufferProfile: .balanced)
        log.recordStart(bufferProfile: .balanced)
        let dedupLines = await log.readLines()
        XCTAssertEqual(dedupLines?.count, 1)

        // Trigger rotation past 64 KiB
        for i in 0..<1200 {
            log.recordState(
                phase: i % 2 == 0 ? "PLAYING" : "BUFFERING",
                attempt: i,
                retries: i % 3,
                switches: i % 2,
                downgrades: 0,
                audioOnly: false,
                container: "FLV",
                codec: "AVC",
                failure: nil
            )
        }
        let rawLines = await log.readLines()
        let allLines = try XCTUnwrap(rawLines)
        XCTAssertGreaterThan(allLines.count, 500)

        let activeUrl = dir.appendingPathComponent("playback.log")
        let previousUrl = dir.appendingPathComponent("playback.previous.log")
        XCTAssertTrue(FileManager.default.fileExists(atPath: activeUrl.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: previousUrl.path))
        let activeSize = try FileManager.default.attributesOfItem(atPath: activeUrl.path)[.size] as? Int ?? 0
        let prevSize = try FileManager.default.attributesOfItem(atPath: previousUrl.path)[.size] as? Int ?? 0
        XCTAssertLessThanOrEqual(activeSize, 64 * 1024)
        XCTAssertLessThanOrEqual(prevSize, 64 * 1024)

        // Ensure no URLs or credentials leak into log
        let joined = allLines.joined(separator: "\n")
        XCTAssertFalse(joined.contains("http://"))
        XCTAssertFalse(joined.contains("https://"))
        XCTAssertFalse(joined.contains("SESSDATA"))

        let cleared = await log.clear()
        XCTAssertTrue(cleared)
        XCTAssertFalse(FileManager.default.fileExists(atPath: activeUrl.path))
        XCTAssertFalse(FileManager.default.fileExists(atPath: previousUrl.path))
    }

    func testExportZipAndPreviewImportRoundTrip() throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let srcDb = try LiveLibrary(path: dir.appendingPathComponent("src.db").path)
        for i in 0..<5 {
            let room = RoomInfo(site: "bilibili", id: "\(1000 + i)", title: "T\(i)", anchor: "A\(i)", cover: "", avatar: "", online: Int64(i), live: true)
            try srcDb.follow(room: room, enabled: true)
            try srcDb.watched(room: room)
        }
        try srcDb.saveKeywords(data: Data("[\"屏蔽1\",\"屏蔽2\"]".utf8))

        let backup = try srcDb.listBackup()
        var zipData = Data()
        while true {
            let chunk = try backup.readChunk()
            if chunk.isEmpty { break }
            zipData.append(chunk)
        }
        XCTAssertGreaterThan(zipData.count, 50)

        let imp = ZipImport()
        try imp.append(chunk: zipData)
        let choices = try imp.finish()
        XCTAssertTrue(choices.contains(.favorites))
        XCTAssertTrue(choices.contains(.keywords))

        let dstDb = try LiveLibrary(path: dir.appendingPathComponent("dst.db").path)
        let summary = try imp.preview(library: dstDb, collection: .favorites)
        XCTAssertEqual(summary.added, 5)
        let updated = try dstDb.merge(plan: summary.plan)
        XCTAssertEqual(updated, 5)
        let importedRooms = try dstDb.rooms(history: false, page: 1)
        XCTAssertEqual(importedRooms.rooms.count, 5)

        let kwImp = ZipImport()
        try kwImp.append(chunk: zipData)
        _ = try kwImp.finish()
        let kwSummary = try kwImp.preview(library: dstDb, collection: .keywords)
        XCTAssertEqual(kwSummary.added, 2)
        _ = try dstDb.merge(plan: kwSummary.plan)
        XCTAssertEqual(try dstDb.keywords(), ["屏蔽1", "屏蔽2"])
    }

    func testLanReceiverLifecycleAndLoopback() throws {
        let receiver = try startLanReceiver(name: "iOS Test", platform: "ios", version: "1.0.4")
        defer { receiver.stop() }

        let status = try receiver.status()
        XCTAssertTrue(status.receiving)
        XCTAssertNil(try receiver.peekPending())

        if let addr = status.addresses.first {
            XCTAssertNotNil(FormattingHelpers.parseLanAddress(addr))
            let qr = try encodeQr(text: status.addresses.joined(separator: ";"))
            XCTAssertGreaterThan(qr.side, 8)

            let dir = try makeTempDir()
            defer { try? FileManager.default.removeItem(at: dir) }
            let srcDb = try LiveLibrary(path: dir.appendingPathComponent("lan-src.db").path)
            let room = RoomInfo(site: "huya", id: "555", title: "LAN Room", anchor: "LAN", cover: "", avatar: "", online: 1, live: true)
            try srcDb.follow(room: room, enabled: true)

            let req = SiteRequest()
            let peer = try req.peer(address: addr)
            try req.sendListWithOverlay(peer: peer, library: srcDb, collection: .favorites, overlay: false)

            let pending = try receiver.peekPending()
            XCTAssertEqual(pending?.count, 1)

            let dstDb = try LiveLibrary(path: dir.appendingPathComponent("lan-dst.db").path)
            let incoming = try receiver.receiveNext(library: dstDb)
            if case .list(let summary) = incoming {
                XCTAssertEqual(summary.collection, .favorites)
                XCTAssertEqual(summary.added, 1)
            } else {
                XCTFail("Expected .list incoming payload from loopback LAN sync")
            }
        }
    }

    func testRequestSlotCancelsSupersededAndCardCoverCache() async {
        let slot = RequestSlot()
        let firstTask = Task { () -> Result<Int, Error> in
            do {
                let value = try await slot.run { _ -> Int in
                    Thread.sleep(forTimeInterval: 0.3)
                    return 1
                }
                return .success(value)
            } catch {
                return .failure(error)
            }
        }
        try? await Task.sleep(nanoseconds: 50_000_000)
        let second = try? await slot.run { _ in 2 }
        XCTAssertEqual(second, 2)

        let firstResult = await firstTask.value
        if case .success = firstResult {
            XCTFail("Expected superseded first request to be cancelled")
        }

        let renderer = UIGraphicsImageRenderer(size: CGSize(width: 10, height: 10))
        let img = renderer.image { ctx in
            UIColor.red.setFill()
            ctx.fill(CGRect(x: 0, y: 0, width: 10, height: 10))
        }
        CardCoverCache.shared.set(img, forKey: "unit-test-key")
        XCTAssertNotNil(CardCoverCache.shared.image(forKey: "unit-test-key"))
        CardCoverCache.shared.removeAll()
        XCTAssertNil(CardCoverCache.shared.image(forKey: "unit-test-key"))
    }

    @MainActor
    func testUpdateCheckerBundleMetadataAndErrorMessages() throws {
        let suiteName = "com.simple-live.tests.update.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let checker = UpdateChecker(settings: AppSettings(defaults: defaults))
        let expectedVersion = try XCTUnwrap(Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String)
        let expectedBuildRaw = try XCTUnwrap(Bundle.main.infoDictionary?["CFBundleVersion"] as? String)
        let expectedBuild = try XCTUnwrap(UInt64(expectedBuildRaw))
        XCTAssertFalse(expectedVersion.isEmpty)
        XCTAssertEqual(checker.versionName, expectedVersion)
        XCTAssertGreaterThanOrEqual(expectedBuild, 1)
        XCTAssertEqual(checker.buildNumber, expectedBuild)

        let allErrors: [LiveError] = [
            .Cancelled, .InvalidInput, .NotFound, .Offline, .Forbidden,
            .VerificationRequired, .Expired, .Unsupported, .RateLimited,
            .Timeout, .Network, .Malformed, .Storage
        ]
        for err in allErrors {
            XCTAssertFalse(err.publicMessage.isEmpty)
        }
    }

    func testUnifiedSyncV2WebDavValidationZipApplyAllAndLanV2Loopback() throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let req = SiteRequest()
        let httpsInfo = try req.davValidateAddress(input: "https://dav.example.com/root")
        XCTAssertFalse(httpsInfo.isPlainHttp)
        let privateInfo = try req.davValidateAddress(input: "http://192.168.1.20:5244/dav")
        XCTAssertTrue(privateInfo.isPlainHttp)
        XCTAssertThrowsError(try req.davValidateAddress(input: "http://dav.example.com/root"))

        let srcDb = try LiveLibrary(path: dir.appendingPathComponent("v2-src.db").path)
        let room = RoomInfo(site: "bilibili", id: "8888", title: "V2 Room", anchor: "V2 Anchor", cover: "", avatar: "", online: 1, live: true)
        try srcDb.follow(room: room, enabled: true)
        try srcDb.saveKeywords(data: Data("[\"V2屏蔽词\"]".utf8))
        let backup = try srcDb.listBackup()
        var zipData = Data()
        while true {
            let chunk = try backup.readChunk()
            if chunk.isEmpty { break }
            zipData.append(chunk)
        }

        let dstDb = try LiveLibrary(path: dir.appendingPathComponent("v2-dst.db").path)
        let zip = ZipImport()
        try zip.append(chunk: zipData)
        _ = try zip.finish()
        let zipReport = try zip.applyAll(library: dstDb, overlay: false)
        XCTAssertTrue(zipReport.localChanged)
        XCTAssertTrue(try dstDb.followed(site: "bilibili", id: "8888"))
        XCTAssertEqual(try dstDb.keywords(), ["V2屏蔽词"])
        let undone = try dstDb.undo()
        XCTAssertGreaterThanOrEqual(undone, 1)

        let peerDb = try LiveLibrary(path: dir.appendingPathComponent("v2-peer.db").path)
        let receiver = try startLanReceiverV2(library: peerDb, name: "iOS V2 Test", platform: "ios", version: "1.1.0", askBeforeWrite: false)
        defer { receiver.stop() }
        let status = try receiver.status()
        XCTAssertTrue(status.receiving)
        if let addr = status.addresses.first {
            let peer = try req.peer(address: addr)
            XCTAssertTrue(peer.supportsV2())
            let syncReport = try req.lanSyncV2(
                peer: peer,
                library: srcDb,
                scope: SyncScopeFfi(favorites: true, history: true, keywords: true),
                mode: .bidirectional,
                localName: "iOS Sender",
                localPlatform: "ios",
                localVersion: "1.1.0"
            )
            XCTAssertTrue(syncReport.remoteChanged)
            XCTAssertTrue(try peerDb.followed(site: "bilibili", id: "8888"))

            try req.sendWebdavConfig(peer: peer, url: "http://192.168.1.20:5244", username: "demo", password: Data("secret".utf8))
            let incoming = try receiver.receiveNextV3(library: peerDb)
            if case .webDavConfig(let cfg) = incoming {
                XCTAssertEqual(cfg.url(), "http://192.168.1.20:5244")
                XCTAssertEqual(cfg.username(), "demo")
                XCTAssertTrue(cfg.isPlainHttp())
                let taken = try cfg.takePassword()
                XCTAssertEqual(String(decoding: taken, as: UTF8.self), "secret")
            } else {
                XCTFail("Expected .webDavConfig incoming payload")
            }
        }
    }

    func testWebDavAndLanSettingsDefaultsAndPersistence() throws {
        let suiteName = "com.simple-live.tests.syncv2.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let settings = AppSettings(defaults: defaults)
        XCTAssertFalse(settings.davConfigured)
        XCTAssertFalse(settings.davAutoOnStart)
        XCTAssertFalse(settings.davAutoOnChange)
        XCTAssertFalse(settings.lanAskBeforeWrite)

        settings.saveDavConfig(url: "http://192.168.1.10:5244", username: "u", hasPassword: true)
        settings.davAutoOnStart = true
        settings.davAutoOnChange = true
        settings.lanAskBeforeWrite = true
        settings.recordDavSync(summary: "已同步", remoteChanged: true, localChanged: false)

        let reloaded = AppSettings(defaults: defaults)
        XCTAssertTrue(reloaded.davConfigured)
        XCTAssertTrue(reloaded.davIsPlainHttp)
        XCTAssertEqual(reloaded.davUsername, "u")
        XCTAssertTrue(reloaded.davHasPassword)
        XCTAssertTrue(reloaded.davAutoOnStart)
        XCTAssertTrue(reloaded.davAutoOnChange)
        XCTAssertTrue(reloaded.lanAskBeforeWrite)
        XCTAssertEqual(reloaded.davLastSyncSummary, "已同步")

        reloaded.clearDavConfig()
        XCTAssertFalse(reloaded.davConfigured)
        XCTAssertFalse(reloaded.davAutoOnStart)
        XCTAssertFalse(reloaded.davAutoOnChange)
    }

    func testLibraryActorResolvesSymlinkedContainerDirectory() async throws {
        let base = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: base) }

        let realDir = base.appendingPathComponent("real-container", isDirectory: true)
        let linkDir = base.appendingPathComponent("symlink-container", isDirectory: true)
        try FileManager.default.createDirectory(at: realDir, withIntermediateDirectories: true)
        try FileManager.default.createSymbolicLink(at: linkDir, withDestinationURL: realDir)

        let resolvedPath = LibraryActor.resolveDatabasePath(in: linkDir)
        let actor = LibraryActor(databasePath: resolvedPath)
        let room = RoomInfo(site: "bilibili", id: "300", title: "测试", anchor: "主播", cover: "", avatar: "", online: 1, live: true)
        try await actor.setFollow(room: room, enabled: true)
        let followed = try await actor.isFollowed(site: "bilibili", id: "300")
        XCTAssertTrue(followed)

        let linkDb = realDir.appendingPathComponent("alias.db")
        try FileManager.default.createSymbolicLink(atPath: linkDb.path, withDestinationPath: resolvedPath)
        let symlinkActor = LibraryActor(databasePath: linkDb.path)
        do {
            _ = try await symlinkActor.favorites()
            XCTFail("Expected symlinked database file to be rejected by NOFOLLOW")
        } catch {
            // Expected rejection
        }
    }
}
