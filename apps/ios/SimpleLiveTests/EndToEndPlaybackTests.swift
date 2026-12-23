import AVFoundation
import CoreMedia
import UIKit
import XCTest
@testable import SimpleLive

final class EndToEndPlaybackTests: XCTestCase {
    private func loadDemoData(name: String, ext: String) throws -> Data {
        let url = try XCTUnwrap(
            Bundle.main.url(forResource: name, withExtension: ext, subdirectory: "demo"),
            "Missing debug demo fixture \(name).\(ext) in app bundle"
        )
        return try Data(contentsOf: url)
    }

    func testFlvDemoDemuxesAndDecodesWithVideoToolbox() async throws {
        let data = try loadDemoData(name: "demo", ext: "flv")
        let demuxer = FlvStreamDemuxer()
        let engine = SampleBufferEngine()

        let firstFrameExp = expectation(description: "FLV first frame")
        final class FirstFrameHolder: @unchecked Sendable {
            var diag: MediaDiagnostics?
            var fired = false
        }
        let holder = FirstFrameHolder()
        engine.onFirstFrame = { diag in
            if !holder.fired {
                holder.fired = true
                holder.diag = diag
                firstFrameExp.fulfill()
            }
        }
        engine.configure(container: "FLV", bufferProfile: .lowLatency, audioOnly: false)

        let events = try demuxer.push(data)
        XCTAssertFalse(events.isEmpty)
        engine.handle(events)
        let tail = try demuxer.finish()
        if !tail.isEmpty { engine.handle(tail) }

        await fulfillment(of: [firstFrameExp], timeout: 10.0)
        let health = await engine.snapshotHealth()
        let diag = holder.diag ?? health.diagnostics
        XCTAssertEqual(diag.container, "FLV")
        XCTAssertEqual(diag.videoCodec, "AVC")
        XCTAssertGreaterThan(diag.width ?? 0, 0)
        XCTAssertGreaterThan(diag.height ?? 0, 0)
        XCTAssertGreaterThan(diag.sampleRateHz ?? 0, 0)

        let snapshot = await engine.snapshotter.captureLatestImage()
        let image = try XCTUnwrap(snapshot, "VideoToolbox failed to decode FLV GOP snapshot")
        let cg = try XCTUnwrap(image.cgImage)
        XCTAssertEqual(cg.width, diag.width)
        XCTAssertEqual(cg.height, diag.height)

        engine.flushAndReset()
    }

    func testMpegTsDemoDemuxesAndDecodesWithVideoToolbox() async throws {
        let data = try loadDemoData(name: "demo", ext: "ts")
        let demuxer = MpegTsDemuxer()
        let engine = SampleBufferEngine()

        let firstFrameExp = expectation(description: "MPEG-TS first frame")
        final class FirstFrameHolder: @unchecked Sendable {
            var diag: MediaDiagnostics?
            var fired = false
        }
        let holder = FirstFrameHolder()
        engine.onFirstFrame = { diag in
            if !holder.fired {
                holder.fired = true
                holder.diag = diag
                firstFrameExp.fulfill()
            }
        }
        engine.configure(container: "MPEGTS", bufferProfile: .lowLatency, audioOnly: false)

        var events = try demuxer.push(data)
        events.append(contentsOf: try demuxer.finish())
        XCTAssertFalse(events.isEmpty)
        engine.handle(events)

        await fulfillment(of: [firstFrameExp], timeout: 10.0)
        let health = await engine.snapshotHealth()
        let diag = holder.diag ?? health.diagnostics
        XCTAssertEqual(diag.container, "MPEGTS")
        XCTAssertEqual(diag.videoCodec, "AVC")
        XCTAssertGreaterThan(diag.width ?? 0, 0)
        XCTAssertGreaterThan(diag.height ?? 0, 0)

        let snapshot = await engine.snapshotter.captureLatestImage()
        let image = try XCTUnwrap(snapshot, "VideoToolbox failed to decode MPEG-TS GOP snapshot")
        let cg = try XCTUnwrap(image.cgImage)
        XCTAssertEqual(cg.width, diag.width)
        XCTAssertEqual(cg.height, diag.height)

        engine.flushAndReset()
    }

    @MainActor
    func testLivePlayerControllerDemoLifecyclePauseResumeAudioOnlyBackgroundClose() async throws {
        let controller = LivePlayerController()
        defer { controller.close() }
        controller.configureMetadata(title: "FLV Lifecycle Test", artist: "Simple Live")
        controller.playDemo(filename: "demo.flv", bufferProfile: .lowLatency)

        let playing = await waitUntil(timeout: 10.0) { controller.phase == .playing }
        XCTAssertTrue(playing, "Expected LivePlayerController to reach .playing, got \(controller.phase)")

        controller.pause()
        XCTAssertEqual(controller.phase, .paused)

        controller.resume()
        let resumed = await waitUntil(timeout: 5.0) { controller.phase == .playing }
        XCTAssertTrue(resumed)

        controller.setAudioOnly(true)
        XCTAssertTrue(controller.isAudioOnly)
        controller.setAudioOnly(false)
        XCTAssertFalse(controller.isAudioOnly)

        controller.handleBackground(keepListening: true)
        XCTAssertTrue(controller.isAudioOnly)
        controller.handleForeground()
        XCTAssertFalse(controller.isAudioOnly)

        controller.handleBackground(keepListening: false)
        XCTAssertEqual(controller.phase, .suspended)
        controller.handleForeground()
        let reconnected = await waitUntil(timeout: 10.0) { controller.phase == .playing }
        XCTAssertTrue(reconnected, "Expected foreground resume to restart demo playback")

        let phaseBeforeClose = controller.phase
        controller.close()
        controller.pause()
        controller.resume()
        XCTAssertEqual(controller.phase, phaseBeforeClose)
    }

    @MainActor
    func testLivePlayerControllerTsDemoAndCancellation() async throws {
        let controller = LivePlayerController()
        defer { controller.close() }
        controller.playDemo(filename: "demo.ts", bufferProfile: .lowLatency)

        let playing = await waitUntil(timeout: 10.0) { controller.phase == .playing }
        XCTAssertTrue(playing, "Expected TS demo to reach .playing, got \(controller.phase)")

        controller.stop()
        XCTAssertEqual(controller.phase, .idle)
    }

    func testFlvStreamDemuxerCancelAndMalformedInput() {
        let cancelledDemuxer = FlvStreamDemuxer()
        cancelledDemuxer.cancel()
        XCTAssertThrowsError(try cancelledDemuxer.push(Data([0x46, 0x4c, 0x56, 0x01]))) { error in
            guard case DemuxError.cancelled = error else {
                return XCTFail("Expected DemuxError.cancelled, got \(error)")
            }
        }

        let badDemuxer = FlvStreamDemuxer()
        let garbage = Data("NOT_AN_FLV_STREAM_HEADER_1234567890".utf8)
        XCTAssertThrowsError(try badDemuxer.push(garbage)) { error in
            guard case DemuxError.malformed = error else {
                return XCTFail("Expected DemuxError.malformed, got \(error)")
            }
        }
    }

    func testSampleBufferEngineBurstFeedingDropsZeroPFramesAndRespectsStartupBuffer() async throws {
        let data = try loadDemoData(name: "demo", ext: "flv")
        let demuxer = FlvStreamDemuxer()
        var events = try demuxer.push(data)
        events.append(contentsOf: try demuxer.finish())

        // Extract config events and the first 3 video samples (~100ms worth)
        var configEvents: [DemuxEvent] = []
        var videoSamples: [DemuxEvent] = []
        for event in events {
            switch event {
            case .header, .avcConfig, .hevcConfig:
                configEvents.append(event)
            case .sample(let isVideo, _, _, _, _, _, _, _) where isVideo:
                videoSamples.append(event)
            default:
                break
            }
        }
        guard let firstKey = videoSamples.first else {
            return XCTFail("No video samples found in demo.flv")
        }

        let engine = SampleBufferEngine()
        let firstFrameExp = expectation(description: "preview frame displayed")
        final class Flag: @unchecked Sendable { var done = false }
        let flag = Flag()
        engine.onFirstFrame = { _ in
            if !flag.done {
                flag.done = true
                firstFrameExp.fulfill()
            }
        }
        // Use .balanced (targetBufferMs = 600ms)
        engine.configure(container: "FLV", bufferProfile: .balanced, audioOnly: false)

        // Feed config + 3 short video frames spanning only 80ms (< 600ms startup buffer)
        var shortBurst = configEvents
        guard case .sample(let v, let cfgId, let tl, _, _, _, let payload, let annexB) = firstKey else {
            return XCTFail("Unexpected sample shape")
        }
        for i in 0..<3 {
            let pts = Int64(i * 40_000)
            shortBurst.append(.sample(video: v, configId: cfgId, timeline: tl, dtsUs: pts, ptsUs: pts, keyframe: true, data: payload, isAnnexB: annexB))
        }
        engine.handle(shortBurst)
        await fulfillment(of: [firstFrameExp], timeout: 5.0)

        let earlyHealth = await engine.snapshotHealth()
        XCTAssertTrue(earlyHealth.hasFirstFrame, "Frame 0 preview should render immediately")
        XCTAssertFalse(earlyHealth.startedClock, "Clock must NOT start after only 80ms on .balanced (600ms target)")
        XCTAssertEqual(earlyHealth.diagnostics.droppedFrames, 0)

        // Now burst additional frames crossing 600ms target (up to 1.2s)
        var fillBurst: [DemuxEvent] = []
        for i in 3..<31 {
            let pts = Int64(i * 40_000)
            fillBurst.append(.sample(video: v, configId: cfgId, timeline: tl, dtsUs: pts, ptsUs: pts, keyframe: true, data: payload, isAnnexB: annexB))
        }
        engine.handle(fillBurst)

        let filled = await waitUntilNonMain(timeout: 3.0) {
            await engine.snapshotHealth().startedClock
        }
        let filledHealth = await engine.snapshotHealth()
        XCTAssertTrue(filled && filledHealth.startedClock, "Clock should start once bufferedStartupMs >= 600ms")
        XCTAssertEqual(filledHealth.diagnostics.droppedFrames, 0, "Burst feeding must drop zero frames mid-GOP")
        engine.flushAndReset()
    }

    func testSampleBufferEngineBFrameAndNegativeCtsSafety() async throws {
        let data = try loadDemoData(name: "demo", ext: "flv")
        let demuxer = FlvStreamDemuxer()
        let events = try demuxer.push(data)

        var configEvents: [DemuxEvent] = []
        var keySample: (Int64, Int64, Data, Bool)?
        for event in events {
            switch event {
            case .header, .avcConfig, .hevcConfig:
                configEvents.append(event)
            case .sample(let isVideo, let cfgId, let tl, _, _, let keyframe, let payload, let annexB) where isVideo && keyframe && keySample == nil:
                keySample = (cfgId, tl, payload, annexB)
            default:
                break
            }
        }
        let (cfgId, tl, payload, annexB) = try XCTUnwrap(keySample)

        let engine = SampleBufferEngine()
        final class FailureBox: @unchecked Sendable { var issue: PlaybackIssue? }
        let failureBox = FailureBox()
        engine.onFailure = { issue in failureBox.issue = issue }
        engine.configure(container: "FLV", bufferProfile: .lowLatency, audioOnly: false)

        // Mix normal, B-frame (dts < pts), and slightly negative CTS (dts > pts) timings
        var batch = configEvents
        let pairs: [(dts: Int64, pts: Int64)] = [
            (0, 0),
            (33_000, 100_000),   // B-frame reorder (dts < pts)
            (66_000, 33_000),    // slight negative CTS (dts > pts)
            (100_000, 66_000),   // slight negative CTS (dts > pts)
            (133_000, 133_000),
            (166_000, 200_000),
            (200_000, 166_000),
            (300_000, 300_000),
        ]
        for (idx, p) in pairs.enumerated() {
            batch.append(.sample(
                video: true,
                configId: cfgId,
                timeline: tl,
                dtsUs: p.dts,
                ptsUs: p.pts,
                keyframe: idx == 0,
                data: payload,
                isAnnexB: annexB
            ))
        }
        engine.handle(batch)

        let rendered = await waitUntilNonMain(timeout: 5.0) {
            await engine.snapshotHealth().hasFirstFrame
        }
        let health = await engine.snapshotHealth()
        XCTAssertNil(failureBox.issue, "Unexpected playback failure: \(String(describing: failureBox.issue))")
        XCTAssertTrue(rendered && health.hasFirstFrame)
        XCTAssertEqual(health.diagnostics.droppedFrames, 0)
        engine.flushAndReset()
    }

    func testSampleBufferEngineBackpressureUnblocksOnFlush() async throws {
        let data = try loadDemoData(name: "demo", ext: "flv")
        let demuxer = FlvStreamDemuxer()
        let events = try demuxer.push(data)

        var configEvents: [DemuxEvent] = []
        var keySample: (Int64, Int64, Data, Bool)?
        for event in events {
            switch event {
            case .header, .avcConfig, .hevcConfig:
                configEvents.append(event)
            case .sample(let isVideo, let cfgId, let tl, _, _, let keyframe, let payload, let annexB) where isVideo && keyframe && keySample == nil:
                keySample = (cfgId, tl, payload, annexB)
            default:
                break
            }
        }
        let (cfgId, tl, payload, annexB) = try XCTUnwrap(keySample)

        let engine = SampleBufferEngine()
        engine.configure(container: "FLV", bufferProfile: .stable, audioOnly: false)
        engine.setPaused(true)

        var hugeBurst = configEvents
        for i in 0..<245 {
            let pts = Int64(i * 40_000)
            hugeBurst.append(.sample(video: true, configId: cfgId, timeline: tl, dtsUs: pts, ptsUs: pts, keyframe: true, data: payload, isAnnexB: annexB))
        }
        engine.handle(hugeBurst)
        _ = await engine.snapshotHealth()

        final class UnblockFlag: @unchecked Sendable {
            private let lock = NSLock()
            private var value = false
            func set() { lock.lock(); value = true; lock.unlock() }
            func get() -> Bool { lock.lock(); defer { lock.unlock() }; return value }
        }
        let flag = UnblockFlag()
        let waiterTask = Task {
            await engine.waitForBufferCapacity()
            flag.set()
        }

        try? await Task.sleep(nanoseconds: 150_000_000)
        XCTAssertFalse(flag.get(), "waitForBufferCapacity() should suspend while >220 frames are pending")

        engine.flushAndReset()
        await waiterTask.value
        XCTAssertTrue(flag.get(), "flushAndReset() must wake backpressure waiters immediately")
    }

    func testSampleBufferEngineRebufferStarvationRecoversBackToPlaying() async throws {
        let data = try loadDemoData(name: "demo", ext: "flv")
        let demuxer = FlvStreamDemuxer()
        let events = try demuxer.push(data)

        var configEvents: [DemuxEvent] = []
        var keySample: (Int64, Int64, Data, Bool)?
        for event in events {
            switch event {
            case .header, .avcConfig, .hevcConfig:
                configEvents.append(event)
            case .sample(let isVideo, let cfgId, let tl, _, _, let keyframe, let payload, let annexB) where isVideo && keyframe && keySample == nil:
                keySample = (cfgId, tl, payload, annexB)
            default:
                break
            }
        }
        let (cfgId, tl, payload, annexB) = try XCTUnwrap(keySample)

        let engine = SampleBufferEngine()
        engine.configure(container: "FLV", bufferProfile: .lowLatency, audioOnly: false)

        // Feed ~400ms (above lowLatency 250ms target) so playback starts cleanly.
        var initial = configEvents
        for i in 0..<11 {
            let pts = Int64(i * 40_000)
            initial.append(.sample(video: true, configId: cfgId, timeline: tl, dtsUs: pts, ptsUs: pts, keyframe: true, data: payload, isAnnexB: annexB))
        }
        engine.handle(initial)

        let started = await waitUntilNonMain(timeout: 2.0) {
            await engine.snapshotHealth().startedClock
        }
        XCTAssertTrue(started, "Clock should start after initial 400ms batch")

        // Let the clock starve past 400ms + 150ms tolerance so engine enters rebuffering.
        let enteredRebuffer = await waitUntilNonMain(timeout: 2.5) {
            await engine.snapshotHealth().rebuffering
        }
        XCTAssertTrue(enteredRebuffer, "Engine should enter rebuffering when starved")

        // Feed ~520ms fresh frames (above lowLatency 300ms resume target).
        // Because drainVideoQueue must NOT drain during rebuffering, it must cleanly accumulate and resume.
        var recovery: [DemuxEvent] = []
        for i in 11..<25 {
            let pts = Int64(i * 40_000)
            recovery.append(.sample(video: true, configId: cfgId, timeline: tl, dtsUs: pts, ptsUs: pts, keyframe: true, data: payload, isAnnexB: annexB))
        }
        engine.handle(recovery)

        let recovered = await waitUntilNonMain(timeout: 2.0) {
            let h = await engine.snapshotHealth()
            return !h.rebuffering && (h.diagnostics.playbackRate ?? 0) >= 1.0
        }
        let finalHealth = await engine.snapshotHealth()
        XCTAssertTrue(recovered, "Engine must exit rebuffering and restore rate>=1.0 (rebuffering=\(finalHealth.rebuffering), rate=\(String(describing: finalHealth.diagnostics.playbackRate)))")
        engine.flushAndReset()
    }

    private func waitUntilNonMain(timeout: TimeInterval, predicate: () async -> Bool) async -> Bool {
        let deadline = CFAbsoluteTimeGetCurrent() + timeout
        while CFAbsoluteTimeGetCurrent() < deadline {
            if await predicate() { return true }
            try? await Task.sleep(nanoseconds: 50_000_000)
        }
        return await predicate()
    }

    func testAudioTimelineAlignerProducesZeroGapZeroOverlapForFlv1msTimestamps() throws {
        // Test both 48 kHz and 44.1 kHz FLV 1ms quantized AAC timestamps (0, 21, 43, 64, 85, 107 ms...)
        for rate in [48_000, 44_100] {
            var aligner = AudioTimelineAligner(sampleRate: rate)
            var previousEnd: CMTime?
            let aacAsc = AnnexBConverter.makeAudioSpecificConfig(sampleRate: rate, channels: 2)
            let audioFormat = try XCTUnwrap(AnnexBConverter.makeAACFormatDescription(sampleRate: rate, channels: 2, asc: aacAsc))

            for frame in 0..<200 {
                // Simulate FLV integer-millisecond quantization
                let flvMs = Int64(((Double(frame) * 1024.0 * 1000.0) / Double(rate)).rounded())
                let incomingPtsUs = flvMs * 1_000
                let aligned = aligner.nextTimestamp(incomingPtsUs: incomingPtsUs)
                XCTAssertEqual(aligned.pts.timescale, CMTimeScale(rate))
                XCTAssertEqual(aligned.duration.value, 1024)
                XCTAssertEqual(aligned.duration.timescale, CMTimeScale(rate))
                if let prevEnd = previousEnd {
                    XCTAssertEqual(aligned.pts, prevEnd, "Sample \(frame) at \(rate)Hz must be strictly contiguous with 0 gap and 0 overlap")
                }
                previousEnd = CMTimeAdd(aligned.pts, aligned.duration)

                if frame == 0 {
                    let fakeAac = Data(repeating: 0x21, count: 64)
                    let sb = try XCTUnwrap(SampleBufferEngine.makeAudioSampleBuffer(
                        payload: fakeAac,
                        format: audioFormat,
                        pts: aligned.pts,
                        duration: aligned.duration
                    ))
                    XCTAssertEqual(CMSampleBufferGetPresentationTimeStamp(sb), aligned.pts)
                    let dur = CMSampleBufferGetDuration(sb)
                    XCTAssertEqual(dur.value, 1024)
                    XCTAssertEqual(dur.timescale, CMTimeScale(rate))
                }
            }

            // Simulate a real +200ms stream discontinuity: must re-anchor forward without moving backwards.
            let beforeGap = try XCTUnwrap(previousEnd)
            let beforeGapUs = (beforeGap.value * 1_000_000) / Int64(rate)
            let afterGap = aligner.nextTimestamp(incomingPtsUs: beforeGapUs + 200_000)
            XCTAssertGreaterThan(afterGap.pts.value, beforeGap.value)
            let jumpedUs = (afterGap.pts.value * 1_000_000) / Int64(rate)
            XCTAssertLessThan(abs(jumpedUs - (beforeGapUs + 200_000)), 1_000)
        }
    }

    func testVideoFrameReorderBufferEmitsStrictlyMonotonicPtsForBFrameGop() {
        var reorder = VideoFrameReorderBuffer<Int>()
        // Out-of-order B-frame GOP including decode/presentation offset
        let input: [(dts: Int64, pts: Int64)] = [
            (0, 0),
            (33_000, 100_000),
            (66_000, 33_000),
            (100_000, 66_000),
            (133_000, 200_000),
            (166_000, 133_000),
            (200_000, 166_000),
        ]
        var emitted: [(pts: Int64, dur: Int64)] = []
        for (idx, item) in input.enumerated() {
            reorder.noteInputTiming(dtsUs: item.dts, ptsUs: item.pts)
            XCTAssertTrue(reorder.insert(ptsUs: item.pts, frame: idx))
            while let out = reorder.popReady(forceFlush: false) {
                emitted.append((out.ptsUs, out.durationUs))
            }
        }
        while let out = reorder.popReady(forceFlush: true) {
            emitted.append((out.ptsUs, out.durationUs))
        }
        XCTAssertEqual(emitted.map(\.pts), [0, 33_000, 66_000, 100_000, 133_000, 166_000, 200_000])
        for i in 0..<(emitted.count - 1) {
            XCTAssertEqual(emitted[i].dur, emitted[i + 1].pts - emitted[i].pts)
        }
    }

    @MainActor
    func testLivePublicRoomRealStreamSmoothPlayback() async throws {
        let req = SiteRequest()
        let page: RoomPage
        do {
            page = try await FFIWork.run {
                try req.recommend(site: "bilibili", page: 1)
            }
        } catch {
            throw XCTSkip("Public network unreachable for live stream test: \(error)")
        }

        var selectedEntry: RoomEntry?
        for room in page.rooms.prefix(4) {
            if let entry = try? await FFIWork.run({ try req.openRoom(site: room.site, id: room.id) }),
               entry.ticket != nil,
               !entry.sources.isEmpty {
                selectedEntry = entry
                break
            }
        }
        guard let entry = selectedEntry, let ticket = entry.ticket else {
            throw XCTSkip("No playable public Bilibili live room returned")
        }

        let controller = LivePlayerController()
        defer { controller.close() }
        controller.configureMetadata(title: entry.room.displayTitle, artist: entry.room.displayName)
        controller.play(
            ticket: ticket,
            sourceIndex: 0,
            sourceCount: entry.sources.count,
            sameRoom: false,
            bufferProfile: .balanced
        )

        let reachedPlaying = await waitUntil(timeout: 15.0) {
            controller.phase == .playing
        }
        XCTAssertTrue(reachedPlaying, "Real live room failed to reach .playing (phase=\(controller.phase), status=\(controller.statusMessage))")

        // Play for 6 seconds and inspect smoothness & pure 1.00x audio rate metrics
        try? await Task.sleep(nanoseconds: 6_000_000_000)
        let health = await controller.engine.snapshotHealth()
        print(String(format: "[LIVE] %@ %@ %@x%@ fps=%.1f recv=%lld KiB buf=%lld ms rate=%.2f dropped=%d",
                     health.diagnostics.container ?? "?",
                     health.diagnostics.videoCodec ?? "?",
                     "\(health.diagnostics.width ?? 0)",
                     "\(health.diagnostics.height ?? 0)",
                     health.diagnostics.packetFps ?? -1,
                     health.diagnostics.receivedBytes / 1024,
                     health.diagnostics.bufferedMs ?? -1,
                     health.diagnostics.playbackRate ?? -1,
                     health.diagnostics.droppedFrames))

        XCTAssertTrue(controller.phase == .playing || controller.phase == .buffering,
                      "Expected active playback after 6s, got \(controller.phase)")
        XCTAssertGreaterThan(health.diagnostics.receivedBytes, 100_000)
        XCTAssertNotNil(health.diagnostics.videoCodec)
        XCTAssertGreaterThan(health.diagnostics.width ?? 0, 0)
        if !health.rebuffering {
            XCTAssertEqual(health.diagnostics.playbackRate ?? 0, 1.0, accuracy: 0.001, "Live playback must stay at pure 1.00x rate (no time-pitch distortion)")
            if let fps = health.diagnostics.packetFps {
                XCTAssertGreaterThanOrEqual(fps, 10.0, "Expected decoded output FPS >= 10, got \(fps)")
            }
            XCTAssertLessThan(health.diagnostics.droppedFrames, 15, "Unexpected excessive frame drops: \(health.diagnostics.droppedFrames)")
        }
    }

    @MainActor
    private func waitUntil(timeout: TimeInterval, predicate: () -> Bool) async -> Bool {
        let deadline = CFAbsoluteTimeGetCurrent() + timeout
        while CFAbsoluteTimeGetCurrent() < deadline {
            if predicate() { return true }
            try? await Task.sleep(nanoseconds: 50_000_000)
        }
        return predicate()
    }
}
