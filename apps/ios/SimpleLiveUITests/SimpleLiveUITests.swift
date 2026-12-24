import XCTest

final class SimpleLiveUITests: XCTestCase {
    override func setUpWithError() throws {
        continueAfterFailure = false
    }

    private func launchAndPrepare() -> XCUIApplication {
        let app = XCUIApplication()
        app.launch()
        dismissDisclaimerIfPresent(in: app)
        return app
    }

    private func dismissDisclaimerIfPresent(in app: XCUIApplication) {
        let ack = app.buttons["我知道了"]
        if ack.waitForExistence(timeout: 3.0) {
            ack.tap()
            _ = ack.waitForNonExistence(timeout: 2.0)
        }
    }

    private func tapMainTab(_ title: String, in app: XCUIApplication) {
        let tabBarBtn = app.tabBars.buttons[title]
        if tabBarBtn.waitForExistence(timeout: 1.5) {
            tabBarBtn.tap()
            return
        }
        // iPadOS 18+/26 top floating tab bar or sidebar button
        let matching = app.buttons[title]
        if matching.waitForExistence(timeout: 3.0) {
            matching.firstMatch.tap()
            return
        }
        let cell = app.cells.staticTexts[title]
        if cell.waitForExistence(timeout: 2.0) {
            cell.firstMatch.tap()
            return
        }
        XCTFail("Could not locate main tab '\(title)'")
    }

    private func popBackIfNeeded(in app: XCUIApplication) {
        let back = app.navigationBars.buttons.element(boundBy: 0)
        if back.exists && back.isHittable {
            back.tap()
        }
    }

    private func findMenuRow(_ title: String, in app: XCUIApplication) -> XCUIElement {
        for _ in 0..<4 {
            let btn = app.buttons[title]
            if btn.exists && btn.isHittable { return btn }
            let txt = app.staticTexts[title]
            if txt.exists && txt.isHittable { return txt }
            app.swipeUp()
        }
        return app.buttons[title].exists ? app.buttons[title] : app.staticTexts[title]
    }

    private func swipeFromLeftEdge(in app: XCUIApplication, toX: CGFloat = 0.72, yRatio: CGFloat = 0.5) {
        let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.015, dy: yRatio))
        let end = app.coordinate(withNormalizedOffset: CGVector(dx: toX, dy: yRatio))
        start.press(forDuration: 0.01, thenDragTo: end)
    }

    private func waitForCondition(timeout: TimeInterval, _ predicate: () -> Bool) -> Bool {
        let deadline = CFAbsoluteTimeGetCurrent() + timeout
        while CFAbsoluteTimeGetCurrent() < deadline {
            if predicate() { return true }
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        }
        return predicate()
    }

    private func openOfflineFlvDemo(in app: XCUIApplication) {
        tapMainTab("我的", in: app)
        let other = findMenuRow("其他设置", in: app)
        XCTAssertTrue(other.waitForExistence(timeout: 3.0))
        other.firstMatch.tap()
        XCTAssertTrue(app.navigationBars["其他设置"].waitForExistence(timeout: 3.0) || app.staticTexts["配置管理"].waitForExistence(timeout: 3.0))
        let demoBtn = findMenuRow("本地播放测试 · FLV", in: app)
        XCTAssertTrue(demoBtn.waitForExistence(timeout: 3.0))
        demoBtn.firstMatch.tap()
        XCTAssertTrue(app.buttons["room.backButton"].waitForExistence(timeout: 5.0), "Room player back button did not appear")
    }

    func testPortraitFullscreenChatAndExit() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .phone)
        let app = XCUIApplication()
        app.launchArguments += ["-fullscreenDirection", "portrait", "-portraitMessages", "chat"]
        app.launch()
        dismissDisclaimerIfPresent(in: app)
        openOfflineFlvDemo(in: app)
        let fullscreen = app.buttons["room.fullscreenButton"]
        XCTAssertTrue(fullscreen.waitForExistence(timeout: 4))
        fullscreen.tap()

        let chat = app.buttons["room.portraitChatButton"]
        XCTAssertTrue(chat.waitForExistence(timeout: 4))
        XCTAssertGreaterThan(app.frame.height, app.frame.width)
        let messages = app.scrollViews["room.chatScrollView"]
        XCTAssertTrue(messages.waitForExistence(timeout: 3))
        XCTAssertGreaterThan(messages.frame.minY, app.frame.height * 0.5)
        XCTAssertLessThanOrEqual(messages.frame.maxY, chat.frame.minY)
        chat.tap()
        let drawer = app.otherElements["room.fullscreenDrawer"]
        XCTAssertTrue(drawer.waitForExistence(timeout: 3))
        XCTAssertGreaterThan(drawer.frame.minY, app.frame.height * 0.2)
        XCTAssertGreaterThan(drawer.frame.width, app.frame.width * 0.9)
        app.buttons["room.drawerCloseButton"].tap()
        XCTAssertTrue(drawer.waitForNonExistence(timeout: 3))

        let center = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.45))
        center.tap()
        XCTAssertTrue(chat.waitForNonExistence(timeout: 2))
        XCTAssertFalse(messages.exists)
        center.tap()
        XCTAssertTrue(chat.waitForExistence(timeout: 2))
        XCTAssertTrue(messages.waitForExistence(timeout: 2))

        app.buttons["更多"].tap()
        app.buttons["切换到横屏"].tap()
        XCTAssertTrue(waitForCondition(timeout: 4) { app.frame.width > app.frame.height })
        let more = app.buttons["room.moreButton"]
        if !more.isHittable { center.tap() }
        more.tap()
        app.buttons["切换到竖屏"].tap()
        XCTAssertTrue(waitForCondition(timeout: 4) { app.frame.height > app.frame.width && chat.exists })
        app.buttons["room.immersiveBackButton"].tap()
        XCTAssertTrue(app.buttons["room.backButton"].waitForExistence(timeout: 3))
    }

    func testRoomFullscreenLandscapeRotationAndLeftEdgeSwipeBack() {
        let app = launchAndPrepare()
        let isPhone = UIDevice.current.userInterfaceIdiom == .phone
        openOfflineFlvDemo(in: app)

        if isPhone {
            XCTAssertGreaterThan(app.frame.height, app.frame.width, "Phone room should start in portrait")
            XCTAssertGreaterThanOrEqual(
                app.buttons["room.backButton"].frame.minY,
                40,
                "Portrait room top bar must sit cleanly below status bar / Dynamic Island safe area (frame=\(app.buttons["room.backButton"].frame))"
            )
        }

        // Wait a moment for demo playback to render, then tap fullscreen
        sleep(1)
        let fsBtn = app.buttons["room.fullscreenButton"]
        if !fsBtn.exists || !fsBtn.isHittable {
            app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.22)).tap()
        }
        XCTAssertTrue(fsBtn.waitForExistence(timeout: 3.0), "Fullscreen button should exist")
        fsBtn.tap()

        if isPhone {
            let rotated = waitForCondition(timeout: 4.0) {
                app.frame.width > app.frame.height
            }
            XCTAssertTrue(rotated, "Expected fullscreen on iPhone to rotate into landscape (frame=\(app.frame))")

            let immBack = app.buttons["room.immersiveBackButton"]
            if !immBack.exists || !immBack.isHittable {
                app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
            }
            if immBack.waitForExistence(timeout: 2.0) {
                XCTAssertGreaterThanOrEqual(
                    immBack.frame.minX,
                    36,
                    "Fullscreen immersive back button must respect left Dynamic Island safe area (frame=\(immBack.frame))"
                )
            }

            // Open danmaku settings in fullscreen -> must appear as a RIGHT-SIDE drawer (not full-screen modal sheet)
            let dmBtn = app.buttons["room.danmakuSettingsButton"]
            if dmBtn.waitForExistence(timeout: 2.0) && dmBtn.isHittable {
                dmBtn.tap()
                let drawerClose = app.buttons["room.drawerCloseButton"]
                XCTAssertTrue(drawerClose.waitForExistence(timeout: 3.0), "Fullscreen drawer close button should appear")
                let drawer = app.otherElements["room.fullscreenDrawer"]
                if drawer.exists {
                    XCTAssertGreaterThan(
                        drawer.frame.minX,
                        app.frame.width * 0.30,
                        "Fullscreen settings must open as a right-side drawer, not full-width modal (drawer=\(drawer.frame), screen=\(app.frame))"
                    )
                } else {
                    XCTAssertGreaterThan(
                        drawerClose.frame.minX,
                        app.frame.width * 0.50,
                        "Fullscreen drawer close button must sit on the right half (frame=\(drawerClose.frame))"
                    )
                }
                drawerClose.tap()
                XCTAssertTrue(drawerClose.waitForNonExistence(timeout: 2.5), "Fullscreen drawer should dismiss cleanly")
            }

            // First left-edge swipe in fullscreen should exit fullscreen and rotate back to portrait
            swipeFromLeftEdge(in: app, toX: 0.55)
            let returnedPortrait = waitForCondition(timeout: 4.0) {
                app.frame.height > app.frame.width && app.buttons["room.backButton"].exists
            }
            XCTAssertTrue(returnedPortrait, "Expected left-edge swipe in fullscreen to exit back to portrait room")
        } else {
            // iPad stays unlocked; fullscreen hides top bar and shows immersive back button
            XCTAssertTrue(app.buttons["room.immersiveBackButton"].waitForExistence(timeout: 3.0) || !app.buttons["room.backButton"].exists)
            swipeFromLeftEdge(in: app, toX: 0.55)
            XCTAssertTrue(app.buttons["room.backButton"].waitForExistence(timeout: 4.0))
        }

        // Second left-edge swipe directly inside the chat list area (yRatio = 0.72) should close the room completely
        swipeFromLeftEdge(in: app, toX: 0.72, yRatio: 0.72)
        let closed = waitForCondition(timeout: 4.0) {
            !app.buttons["room.backButton"].exists
        }
        XCTAssertTrue(closed, "Expected left-edge swipe inside chat area to dismiss room player")
    }

    func testRealLiveRoomOpenAndSwipeBack() throws {
        let app = launchAndPrepare()
        tapMainTab("首页", in: app)

        let firstCard = app.buttons["home.roomCard"].firstMatch
        guard firstCard.waitForExistence(timeout: 10.0) else {
            throw XCTSkip("No live room cards loaded from public network")
        }
        firstCard.tap()

        let roomBack = app.buttons["room.backButton"]
        XCTAssertTrue(roomBack.waitForExistence(timeout: 6.0), "Room view did not open from Home card")
        if UIDevice.current.userInterfaceIdiom == .phone {
            XCTAssertGreaterThanOrEqual(
                roomBack.frame.minY,
                40,
                "Live room top bar must sit cleanly below status bar / Dynamic Island safe area (frame=\(roomBack.frame))"
            )
        }
        sleep(4)
        XCTAssertTrue(app.state == .runningForeground, "App crashed during real live room playback")

        swipeFromLeftEdge(in: app, toX: 0.72, yRatio: 0.72)
        let returnedHome = waitForCondition(timeout: 4.0) {
            !roomBack.exists && app.buttons["搜索"].exists
        }
        XCTAssertTrue(returnedHome, "Expected left-edge swipe inside live chat area to close room and return to Home")
    }

    func testPushedPagesSupportLeftEdgeSwipeBack() {
        let app = launchAndPrepare()
        tapMainTab("首页", in: app)

        // Push SearchView and pop via left-edge swipe
        let searchBtn = app.buttons["搜索"]
        XCTAssertTrue(searchBtn.waitForExistence(timeout: 4.0))
        searchBtn.firstMatch.tap()
        let hasInput = app.searchFields.firstMatch.waitForExistence(timeout: 3.0) ||
            app.textFields.firstMatch.waitForExistence(timeout: 3.0)
        XCTAssertTrue(hasInput, "Expected search input")
        swipeFromLeftEdge(in: app, toX: 0.72)
        XCTAssertTrue(searchBtn.waitForExistence(timeout: 4.0), "Expected left-edge swipe to pop SearchView")

        // On iPhone, also verify Mine -> 外观设置 left-edge swipe-back
        if UIDevice.current.userInterfaceIdiom == .phone {
            tapMainTab("我的", in: app)
            let appearance = app.buttons["外观设置"].exists ? app.buttons["外观设置"] : app.staticTexts["外观设置"]
            XCTAssertTrue(appearance.waitForExistence(timeout: 3.0))
            appearance.firstMatch.tap()
            XCTAssertTrue(app.navigationBars["外观设置"].waitForExistence(timeout: 3.0))
            swipeFromLeftEdge(in: app, toX: 0.72)
            XCTAssertTrue(app.staticTexts["Simple Live"].waitForExistence(timeout: 4.0), "Expected left-edge swipe to pop 外观设置")
        }
    }

    func testLaunchDismissDisclaimerAndNavigateAllTabs() {
        let app = launchAndPrepare()

        tapMainTab("关注", in: app)
        XCTAssertTrue(app.navigationBars["关注用户"].waitForExistence(timeout: 3.0) || app.navigationBars["关注"].waitForExistence(timeout: 1.5))

        tapMainTab("分类", in: app)
        XCTAssertTrue(app.navigationBars["分类"].waitForExistence(timeout: 3.0) || app.staticTexts["分类"].waitForExistence(timeout: 3.0))

        tapMainTab("我的", in: app)
        XCTAssertTrue(app.staticTexts["Simple Live"].waitForExistence(timeout: 3.0))

        tapMainTab("首页", in: app)
        XCTAssertTrue(app.navigationBars["首页"].waitForExistence(timeout: 3.0) || app.buttons["搜索"].waitForExistence(timeout: 3.0))
    }

    func testSettingsScreensAndOfflineFlvDemoPlayer() {
        let app = launchAndPrepare()
        tapMainTab("我的", in: app)

        let isIPadSplit = app.staticTexts["关于"].waitForExistence(timeout: 1.0) && app.staticTexts["Simple Live"].exists

        let appearance = app.buttons["外观设置"].exists ? app.buttons["外观设置"] : app.staticTexts["外观设置"]
        XCTAssertTrue(appearance.waitForExistence(timeout: 3.0))
        appearance.firstMatch.tap()
        XCTAssertTrue(app.navigationBars["外观设置"].waitForExistence(timeout: 3.0) || app.staticTexts["外观设置"].exists)
        if !isIPadSplit { popBackIfNeeded(in: app) }

        let playback = app.buttons["直播设置"].exists ? app.buttons["直播设置"] : app.staticTexts["直播设置"]
        XCTAssertTrue(playback.waitForExistence(timeout: 3.0))
        playback.firstMatch.tap()
        XCTAssertTrue(app.navigationBars["直播设置"].waitForExistence(timeout: 3.0) || app.staticTexts["直播设置"].exists)
        if !isIPadSplit { popBackIfNeeded(in: app) }

        let danmaku = app.buttons["弹幕设置"].exists ? app.buttons["弹幕设置"] : app.staticTexts["弹幕设置"]
        XCTAssertTrue(danmaku.waitForExistence(timeout: 3.0))
        danmaku.firstMatch.tap()
        XCTAssertTrue(app.navigationBars["弹幕设置"].waitForExistence(timeout: 3.0) || app.staticTexts["弹幕设置"].exists)
        if !isIPadSplit { popBackIfNeeded(in: app) }

        let other = findMenuRow("其他设置", in: app)
        XCTAssertTrue(other.waitForExistence(timeout: 3.0))
        other.firstMatch.tap()
        XCTAssertTrue(app.navigationBars["其他设置"].waitForExistence(timeout: 3.0) || app.staticTexts["配置管理"].waitForExistence(timeout: 3.0))

        let demoBtn = findMenuRow("本地播放测试 · FLV", in: app)
        XCTAssertTrue(demoBtn.waitForExistence(timeout: 3.0))
        demoBtn.firstMatch.tap()

        let roomBack = app.buttons["room.backButton"]
        XCTAssertTrue(roomBack.waitForExistence(timeout: 5.0), "Room player back button did not appear")
        XCTAssertTrue(app.staticTexts["room.title"].waitForExistence(timeout: 3.0))

        sleep(2)
        XCTAssertTrue(app.state == .runningForeground, "App crashed or exited during offline FLV playback")
        roomBack.tap()
        XCTAssertTrue(other.waitForExistence(timeout: 5.0) || demoBtn.waitForExistence(timeout: 5.0))
    }

    func testSearchEntryFlow() {
        let app = launchAndPrepare()
        tapMainTab("首页", in: app)

        let searchBtn = app.buttons["搜索"]
        XCTAssertTrue(searchBtn.waitForExistence(timeout: 4.0))
        searchBtn.firstMatch.tap()

        let hasSearchField = app.searchFields.firstMatch.waitForExistence(timeout: 3.0) ||
            app.textFields.firstMatch.waitForExistence(timeout: 3.0)
        XCTAssertTrue(hasSearchField, "Expected search input field to appear")

        popBackIfNeeded(in: app)
    }

    func testPerfAppLaunch() {
        let opts = XCTMeasureOptions()
        opts.iterationCount = 5
        measure(metrics: [XCTApplicationLaunchMetric()], options: opts) {
            XCUIApplication().launch()
        }
    }

    func testPerfTabNavigationAndMemory() {
        let app = launchAndPrepare()
        let opts = XCTMeasureOptions()
        opts.iterationCount = 3
        measure(metrics: [XCTClockMetric(), XCTCPUMetric(application: app), XCTMemoryMetric(application: app)], options: opts) {
            tapMainTab("关注", in: app)
            tapMainTab("分类", in: app)
            tapMainTab("我的", in: app)
            tapMainTab("首页", in: app)
        }
    }
}
