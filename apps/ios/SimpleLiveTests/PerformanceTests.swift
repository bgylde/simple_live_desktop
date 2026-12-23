import UIKit
import XCTest
@testable import SimpleLive

final class PerformanceTests: XCTestCase {
    private func loadDemoData(name: String, ext: String) throws -> Data {
        let url = try XCTUnwrap(
            Bundle.main.url(forResource: name, withExtension: ext, subdirectory: "demo"),
            "Missing debug demo fixture \(name).\(ext)"
        )
        return try Data(contentsOf: url)
    }

    private func makeOptions(iterations: Int = 5) -> XCTMeasureOptions {
        let opts = XCTMeasureOptions()
        opts.iterationCount = iterations
        return opts
    }

    func testPerfFlvDemoFullDemuxThroughput() throws {
        let data = try loadDemoData(name: "demo", ext: "flv")
        let chunkSize = 64 * 1024
        var lastEventCount = 0

        measure(metrics: [XCTClockMetric(), XCTCPUMetric(), XCTMemoryMetric()], options: makeOptions()) {
            let start = CFAbsoluteTimeGetCurrent()
            let demuxer = FlvStreamDemuxer()
            var eventCount = 0
            var offset = 0
            while offset < data.count {
                let end = min(offset + chunkSize, data.count)
                let slice = data.subdata(in: offset..<end)
                offset = end
                if let events = try? demuxer.push(slice) {
                    eventCount += events.count
                }
            }
            _ = try? demuxer.finish()
            let elapsed = max(0.000_001, CFAbsoluteTimeGetCurrent() - start)
            let mbPerSec = (Double(data.count) / (1024.0 * 1024.0)) / elapsed
            lastEventCount = eventCount
            print(String(format: "[PERF] FLV demux: %.2f MB in %.2f ms (%.1f MB/s, %d events)",
                         Double(data.count) / (1024.0 * 1024.0), elapsed * 1000.0, mbPerSec, eventCount))
        }
        XCTAssertGreaterThan(lastEventCount, 100)
    }

    func testPerfMpegTsDemoFullDemuxThroughput() throws {
        let data = try loadDemoData(name: "demo", ext: "ts")
        let chunkSize = 64 * 1024
        var lastEventCount = 0

        measure(metrics: [XCTClockMetric(), XCTCPUMetric(), XCTMemoryMetric()], options: makeOptions()) {
            let start = CFAbsoluteTimeGetCurrent()
            let demuxer = MpegTsDemuxer()
            var eventCount = 0
            var offset = 0
            while offset < data.count {
                let end = min(offset + chunkSize, data.count)
                let slice = data.subdata(in: offset..<end)
                offset = end
                if let events = try? demuxer.push(slice) {
                    eventCount += events.count
                }
            }
            if let tail = try? demuxer.finish() {
                eventCount += tail.count
            }
            let elapsed = max(0.000_001, CFAbsoluteTimeGetCurrent() - start)
            let mbPerSec = (Double(data.count) / (1024.0 * 1024.0)) / elapsed
            lastEventCount = eventCount
            print(String(format: "[PERF] MPEG-TS demux: %.2f MB in %.2f ms (%.1f MB/s, %d events)",
                         Double(data.count) / (1024.0 * 1024.0), elapsed * 1000.0, mbPerSec, eventCount))
        }
        XCTAssertGreaterThan(lastEventCount, 100)
    }

    func testPerfAnnexBConversion1000Frames() {
        var sample = Data([0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xc0, 0x1e, 0xd9])
        sample.append(contentsOf: [0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80])
        sample.append(contentsOf: [0x00, 0x00, 0x00, 0x01, 0x65])
        sample.append(Data(repeating: 0xab, count: 4096))
        var totalBytes = 0

        measure(metrics: [XCTClockMetric(), XCTCPUMetric(), XCTMemoryMetric()], options: makeOptions()) {
            let start = CFAbsoluteTimeGetCurrent()
            var acc = 0
            for _ in 0..<1000 {
                let converted = AnnexBConverter.toLengthPrefixed(sample, isHevc: false, stripParameterSets: true)
                acc += converted.count
            }
            totalBytes = acc
            let elapsed = (CFAbsoluteTimeGetCurrent() - start) * 1000.0
            print(String(format: "[PERF] AnnexB 1000 frames: %.2f ms (%.4f ms/frame, %d bytes)",
                         elapsed, elapsed / 1000.0, acc))
        }
        XCTAssertGreaterThan(totalBytes, 4_000_000)
    }

    func testPerfSampleBufferFirstFrameAndIngestion() throws {
        let data = try loadDemoData(name: "demo", ext: "flv")
        let demuxer = FlvStreamDemuxer()
        var events = try demuxer.push(data)
        events.append(contentsOf: try demuxer.finish())
        XCTAssertFalse(events.isEmpty)

        measure(metrics: [XCTClockMetric(), XCTCPUMetric(), XCTMemoryMetric()], options: makeOptions(iterations: 3)) {
            let engine = SampleBufferEngine()
            let exp = expectation(description: "first frame")
            final class Flag: @unchecked Sendable { var done = false }
            let flag = Flag()
            var firstFrameMs: Int64 = -1
            let start = CFAbsoluteTimeGetCurrent()
            engine.onFirstFrame = { diag in
                if !flag.done {
                    flag.done = true
                    firstFrameMs = diag.firstFrameMs ?? -1
                    exp.fulfill()
                }
            }
            engine.configure(container: "FLV", bufferProfile: .lowLatency, audioOnly: false)
            engine.handle(events)
            wait(for: [exp], timeout: 10.0)
            let sem = DispatchSemaphore(value: 0)
            Task {
                _ = await engine.snapshotHealth()
                sem.signal()
            }
            _ = sem.wait(timeout: .now() + 10.0)
            let totalMs = (CFAbsoluteTimeGetCurrent() - start) * 1000.0
            print(String(format: "[PERF] SampleBuffer ingest %d events: firstFrame=%d ms, total=%.2f ms",
                         events.count, firstFrameMs, totalMs))
            engine.flushAndReset()
        }
    }

    func testPerfVideoToolboxFrameSnapshotDecode() throws {
        let data = try loadDemoData(name: "demo", ext: "flv")
        let demuxer = FlvStreamDemuxer()
        var events = try demuxer.push(data)
        events.append(contentsOf: try demuxer.finish())

        let engine = SampleBufferEngine()
        let firstExp = expectation(description: "prime snapshotter")
        final class Flag: @unchecked Sendable { var done = false }
        let flag = Flag()
        engine.onFirstFrame = { _ in
            if !flag.done {
                flag.done = true
                firstExp.fulfill()
            }
        }
        engine.configure(container: "FLV", bufferProfile: .lowLatency, audioOnly: false)
        engine.handle(events)
        wait(for: [firstExp], timeout: 10.0)
        // Wait for all events to be enqueued into snapshotter
        let drainSem = DispatchSemaphore(value: 0)
        Task {
            _ = await engine.snapshotHealth()
            drainSem.signal()
        }
        _ = drainSem.wait(timeout: .now() + 10.0)

        measure(metrics: [XCTClockMetric(), XCTCPUMetric(), XCTMemoryMetric()], options: makeOptions(iterations: 5)) {
            let start = CFAbsoluteTimeGetCurrent()
            let sem = DispatchSemaphore(value: 0)
            final class ImgBox: @unchecked Sendable { var image: UIImage? }
            let box = ImgBox()
            Task {
                box.image = await engine.snapshotter.captureLatestImage()
                sem.signal()
            }
            _ = sem.wait(timeout: .now() + 10.0)
            let elapsedMs = (CFAbsoluteTimeGetCurrent() - start) * 1000.0
            XCTAssertNotNil(box.image)
            print(String(format: "[PERF] VideoToolbox snapshot decode: %.2f ms", elapsedMs))
        }
        engine.flushAndReset()
    }

    @MainActor
    func testPerfDanmakuOverlayLayout1000Items() throws {
        let batches = 20
        let perBatch = 50
        let total = batches * perBatch
        let sampleTexts = (0..<perBatch).map { "性能测试弹幕内容 #\($0) 6666" }
        let items = sampleTexts.map { ChatItem(text: $0, color: -1, placement: "scroll") }
        let font = UIFont.systemFont(ofSize: 16, weight: .regular)
        let attrs: [NSAttributedString.Key: Any] = [.font: font]

        measure(metrics: [XCTClockMetric(), XCTCPUMetric(), XCTMemoryMetric()], options: makeOptions()) {
            let start = CFAbsoluteTimeGetCurrent()
            let layout = try! XCTUnwrap(createOverlayLayout(config: OverlayConfig(
                widthDp: 800,
                heightDp: 450,
                fontDp: 16,
                areaPercent: 50,
                blocked: ["广告", "刷屏"],
                patterns: ["^\\d{6,}$"]
            )))
            var placed = 0
            for b in 0..<batches {
                let nowMs = Int64(b * 250)
                let batchId = Int64(b + 1)
                guard let indices = layout.prepare(batchId: batchId, nowMs: nowMs, items: items) else { continue }
                var widths = [Float](repeating: 0, count: items.count)
                for rawIdx in indices {
                    let i = Int(rawIdx)
                    widths[i] = Float(ceil((items[i].text as NSString).size(withAttributes: attrs).width) + 6)
                }
                if let frame = layout.place(batchId: batchId, nowMs: nowMs, widthsDp: widths) {
                    placed += frame.added.count
                }
            }
            let elapsedMs = (CFAbsoluteTimeGetCurrent() - start) * 1000.0
            let itemsPerSec = Double(total) / max(0.000_001, elapsedMs / 1000.0)
            print(String(format: "[PERF] Danmaku layout %d items (placed=%d): %.2f ms (%.0f items/s)",
                         total, placed, elapsedMs, itemsPerSec))
        }
    }

    @MainActor
    func testPerfDanmakuCanvasSteadyState60Frames() {
        let controller = DanmakuOverlayController()
        var settings = DanmakuSettings()
        settings.size = 16
        settings.opacity = 85
        settings.adaptive = false
        controller.configure(enabled: true, settings: settings, blockedWords: [])

        let canvasSize = CGSize(width: 1170, height: 500)
        let view = DanmakuRenderUIView(controller: controller)
        view.frame = CGRect(origin: .zero, size: canvasSize)
        view.contentScaleFactor = 2.0

        func makeSprites(count: Int) -> [DanmakuSprite] {
            let nowMs = CACurrentMediaTime() * 1000
            return (0..<count).map { i in
                DanmakuSprite(
                    text: "高帧率弹幕渲染测试 \(i)",
                    colorArgb: i % 2 == 0 ? -1 : Int32(bitPattern: 0xff66_ccff),
                    fromX: canvasSize.width,
                    toX: -200,
                    centerY: CGFloat(24 + (i % 12) * 34),
                    width: 180,
                    startMs: nowMs - Double((i % 20) * 100),
                    durationMs: 60_000,
                    cachedImage: nil,
                    cachedInkKey: nil
                )
            }
        }

        // Measure cold-cache first frame rasterization (80 sprites into pooled CALayers)
        let baseMs = CACurrentMediaTime() * 1000
        controller.sprites = makeSprites(count: 80)

        let coldStart = CFAbsoluteTimeGetCurrent()
        view.renderFrame(atMs: baseMs + 16)
        let coldMs = (CFAbsoluteTimeGetCurrent() - coldStart) * 1000.0
        XCTAssertEqual(view.activeLayerCount, 80)
        print(String(format: "[PERF] Danmaku CALayer cold raster (80 sprites): %.2f ms", coldMs))

        // Measure steady-state warm-cache 60 frames (GPU position updates only)
        var lastAvgMs = 0.0
        measure(metrics: [XCTClockMetric(), XCTCPUMetric(), XCTMemoryMetric()], options: makeOptions(iterations: 5)) {
            let start = CFAbsoluteTimeGetCurrent()
            for f in 0..<60 {
                view.renderFrame(atMs: baseMs + Double(f) * 8.33)
            }
            let elapsedMs = (CFAbsoluteTimeGetCurrent() - start) * 1000.0
            lastAvgMs = elapsedMs / 60.0
            print(String(format: "[PERF] Danmaku CALayer warm 60 frames (80 sprites): %.2f ms (%.3f ms/frame)",
                         elapsedMs, lastAvgMs))
        }
        XCTAssertLessThan(lastAvgMs, 1.5, "Expected GPU-pooled CALayer danmaku updates < 1.5ms/frame, got \(lastAvgMs)ms")
    }

    func testPerfLibraryBulkWriteQueryAndZipBackup() throws {
        measure(metrics: [XCTClockMetric(), XCTCPUMetric(), XCTMemoryMetric()], options: makeOptions(iterations: 3)) {
            let dir = FileManager.default.temporaryDirectory.appendingPathComponent("sl-perf-\(UUID().uuidString)", isDirectory: true)
            try! FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            defer { try? FileManager.default.removeItem(at: dir) }

            let start = CFAbsoluteTimeGetCurrent()
            let db = try! LiveLibrary(path: dir.appendingPathComponent("perf.db").path)
            for i in 0..<200 {
                let room = RoomInfo(site: "bilibili", id: "\(i)", title: "房间\(i)", anchor: "主播\(i)", cover: "", avatar: "", online: Int64(i * 10), live: true)
                try! db.follow(room: room, enabled: true)
                try! db.watched(room: room)
            }
            let wordsJson = try! JSONSerialization.data(withJSONObject: (0..<50).map { "屏蔽词\($0)" })
            try! db.saveKeywords(data: wordsJson)

            var totalFavs = 0
            var page: Int32 = 1
            while true {
                let res = try! db.rooms(history: false, page: page)
                totalFavs += res.rooms.count
                if !res.hasMore { break }
                page += 1
            }

            let backup = try! db.listBackup()
            var zipData = Data()
            while true {
                let chunk = try! backup.readChunk()
                if chunk.isEmpty { break }
                zipData.append(chunk)
            }

            let dstDb = try! LiveLibrary(path: dir.appendingPathComponent("dst.db").path)
            let imp = ZipImport()
            try! imp.append(chunk: zipData)
            _ = try! imp.finish()
            let summary = try! imp.preview(library: dstDb, collection: .favorites)
            let elapsedMs = (CFAbsoluteTimeGetCurrent() - start) * 1000.0
            XCTAssertEqual(totalFavs, 200)
            XCTAssertEqual(summary.added, 200)
            print(String(format: "[PERF] SQLite 200 favs+200 hist+50 kw+ZIP roundtrip: %.2f ms (zip=%d bytes)",
                         elapsedMs, zipData.count))
        }
    }

    func testPerfAdaptiveLayoutCalculations10000() {
        let contexts: [AdaptiveLayoutContext] = [
            AdaptiveLayoutContext(containerSize: CGSize(width: 393, height: 852), horizontalSizeClass: .compact, verticalSizeClass: .regular),
            AdaptiveLayoutContext(containerSize: CGSize(width: 1366, height: 1024), horizontalSizeClass: .regular, verticalSizeClass: .regular),
            AdaptiveLayoutContext(
                containerSize: CGSize(width: 860, height: 680),
                horizontalSizeClass: .regular,
                verticalSizeClass: .regular,
                division: FoldDivision(axis: .vertical, rect: CGRect(x: 420, y: 0, width: 20, height: 680))
            ),
            AdaptiveLayoutContext(
                containerSize: CGSize(width: 680, height: 800),
                horizontalSizeClass: .regular,
                verticalSizeClass: .regular,
                division: FoldDivision(axis: .horizontal, rect: CGRect(x: 0, y: 380, width: 680, height: 12))
            ),
        ]

        measure(metrics: [XCTClockMetric(), XCTCPUMetric(), XCTMemoryMetric()], options: makeOptions()) {
            let start = CFAbsoluteTimeGetCurrent()
            var acc = 0
            for i in 0..<10_000 {
                let ctx = contexts[i % contexts.count]
                let chrome = AdaptiveLayoutCalculator.navigationChrome(for: ctx)
                let cols = AdaptiveLayoutCalculator.roomGridColumns(availableWidth: ctx.containerSize.width)
                let _ = AdaptiveLayoutCalculator.playerArrangement(
                    context: ctx, fullscreenRequested: i % 3 == 0, landscapePanelRequested: i % 2 == 0, pipActive: false
                )
                let _ = AdaptiveLayoutCalculator.splitDirectoryRects(for: ctx)
                acc += cols + (chrome == .sidebarAdaptable ? 1 : 0)
            }
            let elapsedMs = (CFAbsoluteTimeGetCurrent() - start) * 1000.0
            XCTAssertGreaterThan(acc, 0)
            print(String(format: "[PERF] AdaptiveLayout 10000x: %.2f ms", elapsedMs))
        }
    }
}
