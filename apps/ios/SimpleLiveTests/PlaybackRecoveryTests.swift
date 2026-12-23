import XCTest
@testable import SimpleLive

final class PlaybackRecoveryTests: XCTestCase {
    func testRetryThenSwitchSourceThenLowerQualityThenFail() {
        let planner = PlaybackRecoveryPlanner()
        planner.beginSession(sourceIndex: 0, sourceCount: 2, sameRoom: false)

        let netIssue = PlaybackIssue(stage: .read, reason: .network)
        guard case .retrySameSource = planner.planRecovery(for: netIssue, hasLowerQuality: true) else {
            return XCTFail("Expected retrySameSource 1")
        }
        guard case .retrySameSource = planner.planRecovery(for: netIssue, hasLowerQuality: true) else {
            return XCTFail("Expected retrySameSource 2")
        }
        guard case .switchSource(let nextIdx, _, _) = planner.planRecovery(for: netIssue, hasLowerQuality: true) else {
            return XCTFail("Expected switchSource")
        }
        XCTAssertEqual(nextIdx, 1)

        // Exhaust source 1 retries
        _ = planner.planRecovery(for: netIssue, hasLowerQuality: true)
        _ = planner.planRecovery(for: netIssue, hasLowerQuality: true)
        guard case .lowerQuality = planner.planRecovery(for: netIssue, hasLowerQuality: true) else {
            return XCTFail("Expected lowerQuality")
        }
        XCTAssertEqual(planner.stats.sourceFallbacks, 1)
        XCTAssertEqual(planner.stats.qualityFallbacks, 1)
    }

    func testExpiredRefreshesOnceAndFatalAccessDoesNotRetry() {
        let planner = PlaybackRecoveryPlanner()
        planner.beginSession(sourceIndex: 0, sourceCount: 2, sameRoom: false)

        let expired = PlaybackIssue(stage: .read, reason: .expired)
        XCTAssertEqual(planner.planRecovery(for: expired, hasLowerQuality: true), .refreshExpired)
        XCTAssertEqual(planner.planRecovery(for: expired, hasLowerQuality: true), .fail(expired))

        let forbidden = PlaybackIssue(stage: .open, reason: .forbidden)
        XCTAssertEqual(planner.planRecovery(for: forbidden, hasLowerQuality: true), .fail(forbidden))
    }

    func testUnsupportedSkipsDirectlyToNextSource() {
        let planner = PlaybackRecoveryPlanner()
        planner.beginSession(sourceIndex: 0, sourceCount: 2, sameRoom: false)

        let unsupported = PlaybackIssue(stage: .demux, reason: .unsupported)
        guard case .switchSource(let next, _, _) = planner.planRecovery(for: unsupported, hasLowerQuality: false) else {
            return XCTFail("Expected direct switchSource")
        }
        XCTAssertEqual(next, 1)
        XCTAssertEqual(planner.stats.automaticRetries, 0)
    }
}
