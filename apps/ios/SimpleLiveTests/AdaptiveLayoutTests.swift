import XCTest
@testable import SimpleLive

final class AdaptiveLayoutTests: XCTestCase {
    func testIPhonePortraitAndDuoOuterDisplay() {
        let ctx = AdaptiveLayoutContext(
            containerSize: CGSize(width: 393, height: 852),
            horizontalSizeClass: .compact,
            verticalSizeClass: .regular
        )
        XCTAssertEqual(AdaptiveLayoutCalculator.navigationChrome(for: ctx), .bottomTabBar)
        XCTAssertFalse(AdaptiveLayoutCalculator.useSplitMine(for: ctx))
        XCTAssertEqual(AdaptiveLayoutCalculator.roomGridColumns(availableWidth: 369), 2)
        if case .stacked(let h, _) = AdaptiveLayoutCalculator.playerArrangement(
            context: ctx, fullscreenRequested: false, landscapePanelRequested: false, pipActive: false
        ) {
            XCTAssertGreaterThan(h, 200)
        } else {
            XCTFail("Expected stacked player arrangement on phone portrait")
        }
    }

    func testIPhoneLandscapeImmersive() {
        let ctx = AdaptiveLayoutContext(
            containerSize: CGSize(width: 852, height: 393),
            horizontalSizeClass: .compact,
            verticalSizeClass: .compact
        )
        XCTAssertEqual(
            AdaptiveLayoutCalculator.playerArrangement(
                context: ctx, fullscreenRequested: false, landscapePanelRequested: false, pipActive: false
            ),
            .immersive
        )
        if case .sideBySide(let w, _) = AdaptiveLayoutCalculator.playerArrangement(
            context: ctx, fullscreenRequested: false, landscapePanelRequested: true, pipActive: false
        ) {
            XCTAssertGreaterThan(w, 400)
        } else {
            XCTFail("Expected sideBySide when landscape panel is requested")
        }
    }

    func testIPadLandscapeUnfolded() {
        let ctx = AdaptiveLayoutContext(
            containerSize: CGSize(width: 1366, height: 1024),
            horizontalSizeClass: .regular,
            verticalSizeClass: .regular
        )
        XCTAssertEqual(AdaptiveLayoutCalculator.navigationChrome(for: ctx), .sidebarAdaptable)
        XCTAssertTrue(AdaptiveLayoutCalculator.useSplitMine(for: ctx))
        XCTAssertGreaterThanOrEqual(AdaptiveLayoutCalculator.roomGridColumns(availableWidth: 1100), 5)
        XCTAssertEqual(AdaptiveLayoutCalculator.listGridColumns(availableWidth: 1000), 2)
        if case .sideBySide(let videoWidth, _) = AdaptiveLayoutCalculator.playerArrangement(
            context: ctx, fullscreenRequested: false, landscapePanelRequested: false, pipActive: false
        ) {
            XCTAssertGreaterThan(videoWidth, 900)
        } else {
            XCTFail("Expected sideBySide on iPad landscape")
        }
    }

    func testIPhoneDuoBookPoseVerticalHinge() {
        let hinge = FoldDivision(axis: .vertical, rect: CGRect(x: 420, y: 0, width: 20, height: 680))
        let ctx = AdaptiveLayoutContext(
            containerSize: CGSize(width: 860, height: 680),
            horizontalSizeClass: .regular,
            verticalSizeClass: .regular,
            division: hinge
        )
        let arrangement = AdaptiveLayoutCalculator.playerArrangement(
            context: ctx, fullscreenRequested: true, landscapePanelRequested: false, pipActive: false
        )
        XCTAssertEqual(arrangement, .sideBySide(videoWidth: 420, gap: 20))
        let split = AdaptiveLayoutCalculator.splitDirectoryRects(for: ctx)
        XCTAssertEqual(split?.axis, .vertical)
        XCTAssertEqual(split?.primary.width, 420)
        XCTAssertEqual(split?.secondary.minX, 440)
    }

    func testIPhoneDuoTabletopPoseHorizontalHinge() {
        let hinge = FoldDivision(axis: .horizontal, rect: CGRect(x: 0, y: 380, width: 680, height: 12))
        let ctx = AdaptiveLayoutContext(
            containerSize: CGSize(width: 680, height: 800),
            horizontalSizeClass: .regular,
            verticalSizeClass: .regular,
            division: hinge
        )
        let arrangement = AdaptiveLayoutCalculator.playerArrangement(
            context: ctx, fullscreenRequested: false, landscapePanelRequested: false, pipActive: false
        )
        XCTAssertEqual(arrangement, .stacked(videoHeight: 380, gap: 12))
        let split = AdaptiveLayoutCalculator.splitDirectoryRects(for: ctx)
        XCTAssertEqual(split?.axis, .horizontal)
        XCTAssertEqual(split?.primary.height, 380)
        XCTAssertEqual(split?.secondary.minY, 392)
    }

    func testPipForcesImmersive() {
        let ctx = AdaptiveLayoutContext(
            containerSize: CGSize(width: 393, height: 852),
            horizontalSizeClass: .compact,
            verticalSizeClass: .regular
        )
        XCTAssertEqual(
            AdaptiveLayoutCalculator.playerArrangement(
                context: ctx, fullscreenRequested: false, landscapePanelRequested: true, pipActive: true
            ),
            .immersive
        )
    }

    @MainActor
    func testOrientationPolicyPhoneVsPadAndDuo() {
        // Phone outside room -> portrait only
        XCTAssertEqual(
            OrientationController.resolvedMask(isPhone: true, isWideOrDuo: false, inRoom: false, direction: .auto, settledInPortrait: true),
            .portrait
        )
        // Phone inside room portrait (settled) -> allButUpsideDown so physical rotation works
        XCTAssertEqual(
            OrientationController.resolvedMask(isPhone: true, isWideOrDuo: false, inRoom: true, direction: .auto, settledInPortrait: true),
            .allButUpsideDown
        )
        XCTAssertEqual(FullscreenDirection.auto.resolved(aspect: nil), .auto)
        XCTAssertEqual(FullscreenDirection.auto.resolved(aspect: 1), .auto)
        XCTAssertEqual(FullscreenDirection.auto.resolved(aspect: 9.0 / 16), .portrait)
        XCTAssertEqual(FullscreenDirection.auto.resolved(aspect: 4.0 / 3), .landscape)
        XCTAssertEqual(FullscreenDirection.portrait.resolved(aspect: 2), .portrait)
        XCTAssertEqual(FullscreenDirection.landscape.resolved(aspect: nil), .landscape)
        XCTAssertEqual(
            OrientationController.resolvedMask(isPhone: true, isWideOrDuo: false, inRoom: true, direction: .portrait, settledInPortrait: true),
            .portrait
        )
        // Phone fullscreen forced -> landscape
        XCTAssertEqual(
            OrientationController.resolvedMask(isPhone: true, isWideOrDuo: false, inRoom: true, direction: .landscape, settledInPortrait: false),
            .landscape
        )
        // Phone exiting fullscreen (not yet settled) -> portrait
        XCTAssertEqual(
            OrientationController.resolvedMask(isPhone: true, isWideOrDuo: false, inRoom: true, direction: .auto, settledInPortrait: false),
            .portrait
        )
        // iPad and iPhone Duo wide -> always all orientations
        XCTAssertEqual(
            OrientationController.resolvedMask(isPhone: false, isWideOrDuo: false, inRoom: false, direction: .auto, settledInPortrait: true),
            .all
        )
        XCTAssertEqual(
            OrientationController.resolvedMask(isPhone: true, isWideOrDuo: true, inRoom: true, direction: .landscape, settledInPortrait: false),
            .all
        )
    }

    func testEdgeSwipeBackPolicy() {
        // Starts at left edge moving clearly right
        XCTAssertTrue(EdgeSwipeBackPolicy.shouldBegin(startX: 12, velocityX: 300, velocityY: 40))
        // Rejects drags starting away from left edge
        XCTAssertFalse(EdgeSwipeBackPolicy.shouldBegin(startX: 80, velocityX: 300, velocityY: 0))
        // Rejects vertical drags starting near edge (e.g. control center/scroll)
        XCTAssertFalse(EdgeSwipeBackPolicy.shouldBegin(startX: 10, velocityX: 100, velocityY: 200))
        // Rejects leftward swipes
        XCTAssertFalse(EdgeSwipeBackPolicy.shouldBegin(startX: 10, velocityX: -200, velocityY: 0))

        // Distance completion threshold (400pt wide -> 112pt)
        XCTAssertTrue(EdgeSwipeBackPolicy.shouldComplete(translationX: 130, velocityX: 50, containerWidth: 400))
        XCTAssertFalse(EdgeSwipeBackPolicy.shouldComplete(translationX: 60, velocityX: 100, containerWidth: 400))
        // Flick velocity completion threshold
        XCTAssertTrue(EdgeSwipeBackPolicy.shouldComplete(translationX: 40, velocityX: 700, containerWidth: 400))
        XCTAssertFalse(EdgeSwipeBackPolicy.shouldComplete(translationX: 18, velocityX: 900, containerWidth: 400))
    }
}
