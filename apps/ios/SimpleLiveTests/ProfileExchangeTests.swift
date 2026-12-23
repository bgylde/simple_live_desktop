import XCTest
@testable import SimpleLive

final class ProfileExchangeTests: XCTestCase {
    func testExportAndImportRoundTrip() throws {
        let suiteName = "com.simplelive.tests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let settings = AppSettings(defaults: defaults)
        settings.themeMode = .dark
        settings.videoScale = .fill
        settings.danmakuEnabled = false
        settings.bufferProfile = .lowLatency
        settings.autoListen = true // must NOT be exported

        let exported = try ProfileDocument.export(settings: settings, words: ["测试词", "/regex/"])
        let parsed = try ProfileDocument.read(data: exported)

        XCTAssertEqual(parsed.platform, "ios")
        XCTAssertEqual(parsed.words, ["测试词"]) // regex excluded
        XCTAssertNil(parsed.values["autoListen"])
        XCTAssertEqual(parsed.values["ThemeMode"], .int(2))
        XCTAssertEqual(parsed.values["ios.buffer"], .string("lowLatency"))

        let targetSuite = "com.simplelive.tests.target.\(UUID().uuidString)"
        let targetDefaults = try XCTUnwrap(UserDefaults(suiteName: targetSuite))
        defer { targetDefaults.removePersistentDomain(forName: targetSuite) }

        let target = AppSettings(defaults: targetDefaults)
        parsed.apply(to: target, selected: [.appearance, .playback])
        XCTAssertEqual(target.themeMode, .dark)
        XCTAssertEqual(target.videoScale, .fill)
        XCTAssertEqual(target.bufferProfile, .lowLatency)
        XCTAssertTrue(target.danmakuEnabled) // danmaku not selected
        XCTAssertFalse(target.autoListen) // never imported
    }

    func testRejectsAndroidRegexAndOversized() throws {
        let json = """
        {"type":"simple_live","version":1,"platform":"android","config":{"ThemeMode":1,"DanmuArea":0.6},"shield":{"normal":"normal","/^[0-9]+$/":"/^[0-9]+$/"}}
        """
        let doc = try ProfileDocument.read(data: Data(json.utf8))
        XCTAssertEqual(doc.platform, "android")
        XCTAssertEqual(doc.words, ["normal"])
        XCTAssertEqual(doc.skipped, 1)
        XCTAssertEqual(doc.values["DanmuArea"], .int(60))

        let huge = Data(repeating: 0x20, count: ProfileDocument.sizeLimit + 1)
        XCTAssertThrowsError(try ProfileDocument.read(data: huge))
    }
}
