import XCTest
@testable import SimpleLive

final class PinnedMessageTests: XCTestCase {
    @MainActor
    func testPinnedTranscriptionUpdatesTheOriginalRowAndKeepsDistinctIds() throws {
        let controller = DanmakuOverlayController()
        controller.setChatListening(showChat: true, superChatOnly: false)
        let now = Int64(Date().timeIntervalSince1970)

        deliver([
            .pinned(
                messageId: "voice-007", user: "访客", text: "语音待转写", priceLabel: nil,
                displayFrom: now, endTime: now + 60, color: -1, bottomColor: -2, placeholder: true
            )
        ], to: controller)
        let placeholder = try XCTUnwrap(controller.lines.first)

        deliver([
            .pinned(
                messageId: "voice-007", user: "访客", text: "语音转写完成", priceLabel: nil,
                displayFrom: now, endTime: now + 60, color: -1, bottomColor: -2, placeholder: false
            ),
            .pinned(
                messageId: "headline-008", user: "观众", text: "语音转写完成", priceLabel: "1.5虎牙币",
                displayFrom: now, endTime: now + 120, color: -3, bottomColor: -4, placeholder: false
            )
        ], to: controller)

        XCTAssertEqual(controller.lines.count, 2)
        let updated = try XCTUnwrap(controller.lines.first { $0.superChat?.messageId == "voice-007" })
        XCTAssertEqual(updated.sequence, placeholder.sequence)
        XCTAssertEqual(updated.receivedAtUptimeMs, placeholder.receivedAtUptimeMs)
        XCTAssertEqual(updated.text, "语音转写完成")
        XCTAssertFalse(updated.superChat?.placeholder ?? true)
        XCTAssertEqual(controller.lines.filter { $0.text == "语音转写完成" }.count, 2)
        XCTAssertEqual(controller.lines.first { $0.superChat?.messageId == "headline-008" }?.superChat?.priceLabel, "1.5虎牙币")
    }

    @MainActor
    func testUntimedPinnedStaysInBoundedHistoryWithoutEnteringFloatingCards() {
        let controller = DanmakuOverlayController()
        controller.setChatListening(showChat: true, superChatOnly: false)
        let now = Int64(Date().timeIntervalSince1970)
        var items: [ChatItem] = []
        var rows: [ChatDetail] = [
            .pinned(
                messageId: nil, user: "观众", text: "无期限历史", priceLabel: nil,
                displayFrom: now, endTime: nil, color: -1, bottomColor: -2, placeholder: false
            )
        ]
        for index in 0..<320 {
            items.append(ChatItem(text: "普通弹幕\(index)", color: -1, placement: "scroll"))
            rows.append(.message(index: Int32(index), user: "观众\(index)"))
        }

        deliver(rows, items: items, to: controller)

        XCTAssertLessThanOrEqual(controller.lines.count, DanmakuOverlayController.maxChatHistory)
        XCTAssertTrue(controller.activeSuperChats.isEmpty)
        XCTAssertTrue(controller.normalMessages.contains { $0.text == "普通弹幕319" })
        XCTAssertTrue(controller.lines.contains { $0.text == "无期限历史" })
    }

    @MainActor
    func testTimedPinnedExpiresWithoutAnotherChatUpdate() async {
        let controller = DanmakuOverlayController()
        controller.setChatListening(showChat: true, superChatOnly: false)
        let now = Int64(Date().timeIntervalSince1970)
        deliver([
            .pinned(
                messageId: "headline-expiring", user: "观众", text: "有期限头条", priceLabel: "2虎牙币",
                displayFrom: now, endTime: now + 2, color: -1, bottomColor: -2, placeholder: false
            )
        ], to: controller)

        XCTAssertEqual(controller.activeSuperChats.count, 1)
        try? await Task.sleep(nanoseconds: 2_200_000_000)
        XCTAssertTrue(controller.activeSuperChats.isEmpty)
    }

    @MainActor
    func testBilibiliSuperChatKeepsItsExistingPriceAndDeadline() {
        let controller = DanmakuOverlayController()
        controller.setChatListening(showChat: true, superChatOnly: false)
        let now = Int64(Date().timeIntervalSince1970)
        deliver([
            .superChat(
                messageId: "bili-sc-1", user: "充电用户", text: "B 站留言",
                price: 30, startTime: now - 2, endTime: now + 30, color: -1, bottomColor: -2
            )
        ], to: controller)

        XCTAssertEqual(controller.activeSuperChats.count, 1)
        XCTAssertEqual(controller.activeSuperChats.first?.superChat?.price, 30)
        XCTAssertEqual(controller.activeSuperChats.first?.superChat?.priceLabel, "¥30")
    }

    @MainActor
    private func deliver(_ rows: [ChatDetail], items: [ChatItem] = [], to controller: DanmakuOverlayController) {
        controller.handleUpdate(ChatUpdate(
            batch: ChatBatch(items: items, dropped: 0),
            reconnecting: false,
            revision: 0,
            rows: rows
        ))
    }
}
