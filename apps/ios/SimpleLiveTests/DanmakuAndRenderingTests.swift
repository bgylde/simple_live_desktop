import UIKit
import XCTest
@testable import SimpleLive

final class DanmakuAndRenderingTests: XCTestCase {
    @MainActor
    func testInlineEmotesPreserveUTF16PositionsAndInvalidImageFallback() throws {
        let text = "🙂[红][红][缺]尾"
        let item = ChatItem(text: text, color: -1, placement: "scroll")
        let update = ChatUpdate(batch: ChatBatch(items: [item], dropped: 0), reconnecting: false, revision: 0, rows: [])
        let spans = [
            ChatImageSpan(startUtf16: 2, endUtf16: 5, image: 0),
            ChatImageSpan(startUtf16: 5, endUtf16: 8, image: 0),
            ChatImageSpan(startUtf16: 8, endUtf16: 11, image: 1),
        ]
        let batch = RichChatUpdate(
            update: update, decorations: [ChatDecoration(index: 0, blockable: false, spans: spans)],
            images: [ChatImage(id: 1, width: 1, height: 1, rgba: Data([255, 0, 0, 255]))]
        )
        let emotes = try XCTUnwrap(ChatEmoteCache().resolve(batch)[0])
        XCTAssertEqual(emotes.count, 2)
        XCTAssertTrue(emotes[0].image === emotes[1].image)
        let font = UIFont.systemFont(ofSize: 18)
        let layout = EmoteLayout(text: text, emotes: emotes, font: font)
        XCTAssertEqual(layout.words.map { $0.text as String }, ["🙂", "[缺]尾"])
        let bitmap = try XCTUnwrap(DanmakuRenderUIView.rasterize(
            text: text, emotes: emotes, rgb: 0xffffff, alpha: 1, font: font, scale: 1, drawOutline: true
        ))
        XCTAssertEqual(bitmap.width, Int(ceil(layout.width) + 2 * DanmakuRenderUIView.rasterPadding(for: font)))
    }

    @MainActor
    func testHiddenImageBatchAndEmptyTextDoNotStallNextOverlay() {
        let controller = DanmakuOverlayController()
        controller.updateViewport(CGSize(width: 800, height: 450))
        controller.configure(enabled: true, settings: DanmakuSettings(blockEmotes: true), blockedWords: [])
        let image = ChatItem(text: "[笑]", color: -1, placement: "scroll")
        let update = ChatUpdate(batch: ChatBatch(items: [image, image], dropped: 0), reconnecting: false, revision: 0, rows: [])
        controller.handleUpdate(update, blockable: [0, 1])
        XCTAssertTrue(controller.sprites.isEmpty)
        controller.ingestOverlayItems([ChatItem(text: "正文", color: -1, placement: "scroll")])
        XCTAssertEqual(controller.sprites.map { $0.text }, ["正文"])
        controller.ingestOverlayItems([ChatItem(text: "", color: -1, placement: "scroll")])
        controller.ingestOverlayItems([image, ChatItem(text: "后续", color: -1, placement: "scroll")], hidden: [0])
        XCTAssertEqual(controller.sprites.map { $0.text }, ["正文", "后续"])
    }

    @MainActor
    func testPortraitChatSuppressesScrollingWithoutReplayingHiddenItems() {
        let controller = DanmakuOverlayController()
        controller.updateViewport(CGSize(width: 390, height: 720))
        controller.configure(enabled: true, settings: DanmakuSettings(), blockedWords: [])
        controller.setScrollingSuppressed(true)
        controller.ingestOverlayItems([ChatItem(text: "清屏期间", color: -1, placement: "scroll")])
        XCTAssertTrue(controller.sprites.isEmpty)
        controller.setScrollingSuppressed(false)
        controller.ingestOverlayItems([ChatItem(text: "恢复后", color: -1, placement: "scroll")])
        XCTAssertEqual(controller.sprites.map(\.text), ["恢复后"])
        controller.setScrollingSuppressed(true)
        XCTAssertTrue(controller.sprites.isEmpty)
    }

    @MainActor
    func testDanmakuOverlayIngestFiltersBlockedWordsAndPatterns() {
        let controller = DanmakuOverlayController()
        controller.updateViewport(CGSize(width: 800, height: 450))
        var settings = DanmakuSettings()
        settings.patterns = ["^\\d+$"]
        controller.configure(enabled: true, settings: settings, blockedWords: ["广告"])

        let items = [
            ChatItem(text: "这是一条广告消息", color: -1, placement: "scroll"),
            ChatItem(text: "123456", color: -1, placement: "scroll"),
            ChatItem(text: "正常弹幕一", color: -1, placement: "scroll"),
            ChatItem(text: "正常弹幕二", color: Int32(bitPattern: 0xff00_ffaa), placement: "scroll"),
        ]
        controller.ingestOverlayItems(items)

        XCTAssertEqual(controller.sprites.count, 2)
        XCTAssertEqual(controller.sprites.map(\.text), ["正常弹幕一", "正常弹幕二"])

        controller.clearSprites()
        XCTAssertTrue(controller.sprites.isEmpty)

        controller.ingestOverlayItems([ChatItem(text: "再来一条", color: -1, placement: "scroll")])
        XCTAssertEqual(controller.sprites.count, 1)

        controller.configure(enabled: false, settings: settings, blockedWords: ["广告"])
        XCTAssertTrue(controller.sprites.isEmpty)
    }

    @MainActor
    func testChatHistoryTrimmingPreservesActiveSuperChats() {
        let controller = DanmakuOverlayController()
        controller.configure(enabled: false, settings: DanmakuSettings(), blockedWords: [])
        controller.setChatListening(showChat: true, superChatOnly: false)

        let now = Int64(Date().timeIntervalSince1970)
        var items: [ChatItem] = []
        var rows: [ChatDetail] = []

        // 2 active SuperChats
        rows.append(.superChat(
            messageId: "sc-active-1", user: "VIP1", text: "Active SC 1",
            price: 30, startTime: now - 10, endTime: now + 600,
            color: -1, bottomColor: Int32(bitPattern: 0xff22_4466)
        ))
        rows.append(.superChat(
            messageId: "sc-active-2", user: "VIP2", text: "Active SC 2",
            price: 100, startTime: now - 5, endTime: now + 600,
            color: -1, bottomColor: Int32(bitPattern: 0xff88_2222)
        ))
        // 1 expired SuperChat
        rows.append(.superChat(
            messageId: "sc-expired", user: "Old", text: "Expired SC",
            price: 50, startTime: now - 1200, endTime: now - 600,
            color: -1, bottomColor: Int32(bitPattern: 0xff44_4444)
        ))

        // 320 normal messages (exceeds maxChatHistory = 300)
        for i in 0..<320 {
            items.append(ChatItem(text: "msg \(i)", color: -1, placement: "scroll"))
            rows.append(.message(index: Int32(i), user: "User\(i)"))
        }

        controller.handleUpdate(ChatUpdate(
            batch: ChatBatch(items: items, dropped: 0),
            reconnecting: false,
            revision: 0,
            rows: rows
        ))

        XCTAssertLessThanOrEqual(controller.lines.count, DanmakuOverlayController.maxChatHistory)
        let activeIds = Set(controller.lines.compactMap { $0.superChat?.messageId })
        XCTAssertTrue(activeIds.contains("sc-active-1"))
        XCTAssertTrue(activeIds.contains("sc-active-2"))
        XCTAssertFalse(activeIds.contains("sc-expired"))

        let seqs = controller.lines.map(\.sequence)
        XCTAssertEqual(seqs, seqs.sorted())
    }

    func testOverlayLoadLevelsAndTargetFps() {
        XCTAssertTrue(OverlayLoadLevel.normal.drawOutline)
        XCTAssertTrue(OverlayLoadLevel.balanced.drawOutline)
        XCTAssertFalse(OverlayLoadLevel.saver.drawOutline)

        XCTAssertEqual(OverlayLoadLevel.normal.effectiveFps(target: 120), 120)
        XCTAssertEqual(OverlayLoadLevel.balanced.effectiveFps(target: 120), 60)
        XCTAssertEqual(OverlayLoadLevel.saver.effectiveFps(target: 120), 30)

        XCTAssertEqual(OverlayLoadLevel.normal.visibleLimit(target: 120), 120)
        XCTAssertEqual(OverlayLoadLevel.normal.visibleLimit(target: 60), 96)
        XCTAssertEqual(OverlayLoadLevel.balanced.visibleLimit(target: 120), 64)
        XCTAssertEqual(OverlayLoadLevel.saver.visibleLimit(target: 120), 36)
    }

    @MainActor
    func testDanmakuRasterizationUprightOrientationAndInkKey() throws {
        // InkKey collision regression check (blue channel LSB must NOT collide with outline bit)
        let k1 = DanmakuInkKey(rgb: 0x00ff_fffe, opacity: 85, drawOutline: false, fontSize: 18, fontWeight: 4)
        let k2 = DanmakuInkKey(rgb: 0x00ff_ffff, opacity: 85, drawOutline: true, fontSize: 18, fontWeight: 4)
        let k3 = DanmakuInkKey(rgb: 0x00ff_ffff, opacity: 85, drawOutline: false, fontSize: 18, fontWeight: 4)
        let k4 = DanmakuInkKey(rgb: 0x00ff_ffff, opacity: 85, drawOutline: false, fontSize: 22, fontWeight: 4)
        XCTAssertNotEqual(k1, k2)
        XCTAssertNotEqual(k2, k3)
        XCTAssertNotEqual(k3, k4)

        // Render an asymmetric "T" glyph via GPU-pooled CALayer sprites and confirm top half has more ink than bottom half.
        let controller = DanmakuOverlayController()
        var settings = DanmakuSettings()
        settings.size = 40
        settings.fontWeight = 9
        settings.opacity = 100
        settings.adaptive = false
        controller.configure(enabled: true, settings: settings, blockedWords: [])

        let viewSize = CGSize(width: 120, height: 100)
        controller.updateViewport(viewSize)
        let view = DanmakuRenderUIView(controller: controller)
        view.frame = CGRect(origin: .zero, size: viewSize)
        view.contentScaleFactor = 2.0
        view.layoutIfNeeded()

        let nowMs = CACurrentMediaTime() * 1000
        controller.sprites = [
            DanmakuSprite(
                text: "T",
                colorArgb: -1,
                fromX: 30,
                toX: 30,
                centerY: 50,
                width: 40,
                startMs: nowMs,
                durationMs: 10_000,
                cachedImage: nil,
                cachedInkKey: nil
            )
        ]

        view.renderFrame(atMs: nowMs + 16)
        CATransaction.flush()
        XCTAssertEqual(view.activeLayerCount, 1)

        let format = UIGraphicsImageRendererFormat()
        format.scale = 1.0
        format.opaque = false
        let renderer = UIGraphicsImageRenderer(size: viewSize, format: format)
        let image = renderer.image { rendererCtx in
            view.layer.render(in: rendererCtx.cgContext)
        }
        let cg = try XCTUnwrap(image.cgImage)
        let width = cg.width
        let height = cg.height
        let bytesPerRow = width * 4
        var pixels = [UInt8](repeating: 0, count: bytesPerRow * height)
        let space = CGColorSpaceCreateDeviceRGB()
        guard let bitmapCtx = CGContext(
            data: &pixels,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: bytesPerRow,
            space: space,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            return XCTFail("Unable to create bitmap context")
        }
        bitmapCtx.draw(cg, in: CGRect(x: 0, y: 0, width: width, height: height))

        var topInk = 0
        var bottomInk = 0
        let midY = height / 2
        for y in 0..<height {
            for x in 0..<width {
                let alpha = pixels[y * bytesPerRow + x * 4 + 3]
                if alpha > 20 {
                    if y < midY {
                        topInk += 1
                    } else {
                        bottomInk += 1
                    }
                }
            }
        }
        XCTAssertGreaterThan(topInk, bottomInk, "Expected upright 'T' glyph (topInk=\(topInk), bottomInk=\(bottomInk))")
    }

    @MainActor
    func testDanmakuRetinaScaleOutlineAndMotionClockSpeedAlignment() throws {
        let controller = DanmakuOverlayController()
        controller.updateViewport(CGSize(width: 800, height: 450))
        var settings = DanmakuSettings()
        settings.size = 18
        settings.speed = 100
        settings.opacity = 85
        settings.adaptive = false
        controller.configure(enabled: true, settings: settings, blockedWords: [])

        // 3x Retina rasterization produces 3x pixel dimensions and crisp opaque colored fill + dark outline.
        let font = controller.makeFont()
        let padding = DanmakuRenderUIView.rasterPadding(for: font)
        let text = "弹幕"
        let textSize = (text as NSString).size(withAttributes: [.font: font])
        let expectedW = Int((ceil(textSize.width) + padding * 2) * 3.0)
        let expectedH = Int((ceil(textSize.height) + padding * 2) * 3.0)
        let cg = try XCTUnwrap(DanmakuRenderUIView.rasterize(
            text: text,
            rgb: 0x00ff_ff00,
            alpha: 1.0,
            font: font,
            scale: 3.0,
            drawOutline: true
        ))
        XCTAssertEqual(cg.width, expectedW, accuracy: 3)
        XCTAssertEqual(cg.height, expectedH, accuracy: 3)

        let bytesPerRow = cg.width * 4
        var pixels = [UInt8](repeating: 0, count: bytesPerRow * cg.height)
        guard let ctx = CGContext(
            data: &pixels,
            width: cg.width,
            height: cg.height,
            bitsPerComponent: 8,
            bytesPerRow: bytesPerRow,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            return XCTFail("Unable to create bitmap context")
        }
        ctx.draw(cg, in: CGRect(x: 0, y: 0, width: cg.width, height: cg.height))

        var opaqueYellowFill = 0
        var darkOutline = 0
        for i in stride(from: 0, to: pixels.count, by: 4) {
            let r = pixels[i], g = pixels[i + 1], b = pixels[i + 2], a = pixels[i + 3]
            if a > 220 && r > 200 && g > 200 && b < 80 {
                opaqueYellowFill += 1
            } else if a > 200 && r < 40 && g < 40 && b < 40 {
                darkOutline += 1
            }
        }
        XCTAssertGreaterThan(opaqueYellowFill, 200, "Expected opaque colored glyph fill (got \(opaqueYellowFill))")
        XCTAssertGreaterThan(darkOutline, 200, "Expected crisp dark outer outline around glyph (got \(darkOutline))")

        // Motion clock scales elapsed time cleanly by speed (50%, 100%, 200%)
        let baseWall = CACurrentMediaTime() * 1000
        let m0 = controller.currentMotionMs(wallMs: baseWall)
        let m100 = controller.currentMotionMs(wallMs: baseWall + 1000)
        XCTAssertEqual(m100 - m0, 1000.0, accuracy: 5.0)

        settings.speed = 200
        controller.configure(enabled: true, settings: settings, blockedWords: [])
        let f0 = controller.currentMotionMs(wallMs: baseWall + 1000)
        let f200 = controller.currentMotionMs(wallMs: baseWall + 2000)
        XCTAssertEqual(f200 - f0, 2000.0, accuracy: 5.0)

        settings.speed = 50
        controller.configure(enabled: true, settings: settings, blockedWords: [])
        let s0 = controller.currentMotionMs(wallMs: baseWall + 2000)
        let s50 = controller.currentMotionMs(wallMs: baseWall + 3000)
        XCTAssertEqual(s50 - s0, 500.0, accuracy: 5.0)
    }

    @MainActor
    func testDanmakuRenderViewDeallocatesWithoutRetainCycle() {
        weak var weakView: DanmakuRenderUIView?
        autoreleasepool {
            let controller = DanmakuOverlayController()
            controller.updateViewport(CGSize(width: 400, height: 200))
            let view = DanmakuRenderUIView(controller: controller)
            weakView = view
            view.setActive(true)
            controller.ingestOverlayItems([ChatItem(text: "生命周期测试", color: -1, placement: "scroll")])
            view.setActive(false)
            XCTAssertEqual(view.activeLayerCount, 0)
            controller.onSpritesChanged = nil
        }
        XCTAssertNil(weakView, "DanmakuRenderUIView should not leak via CADisplayLink retain cycle")
    }
}
