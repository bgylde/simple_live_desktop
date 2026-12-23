import AVFoundation
import CoreMedia
import CoreVideo
import Foundation
import VideoToolbox

/// Maintains a sample-accurate, gapless, overlap-free AAC presentation timeline in exact
/// `sampleRate` units. FLV timestamps are quantized to integer milliseconds (`0, 21, 43, 64...`),
/// whereas AAC-LC frames are strictly `1024 / sampleRate` seconds; stepping by an exact sample
/// cursor eliminates the ~47 Hz alternating overlaps and silence dropouts that cause crackling.
struct AudioTimelineAligner {
    static let samplesPerFrame: Int64 = 1024
    static let maxContinuityDriftUs: Int64 = 60_000

    private(set) var sampleRate: Int
    private var nextSampleIndex: Int64?

    init(sampleRate: Int = 48_000) {
        self.sampleRate = max(8_000, sampleRate)
    }

    mutating func reset(sampleRate: Int) {
        self.sampleRate = max(8_000, sampleRate)
        self.nextSampleIndex = nil
    }

    mutating func nextTimestamp(incomingPtsUs: Int64) -> (pts: CMTime, duration: CMTime, ptsUs: Int64, durationUs: Int64) {
        let rate = Int64(max(8_000, sampleRate))
        let rounding: Int64 = incomingPtsUs >= 0 ? 500_000 : -500_000
        let incomingIndex = (incomingPtsUs * rate + rounding) / 1_000_000

        let cursor: Int64
        if let expected = nextSampleIndex {
            let expectedUs = (expected * 1_000_000) / rate
            let driftUs = incomingPtsUs - expectedUs
            if abs(driftUs) > Self.maxContinuityDriftUs {
                // Only re-anchor on genuine stream discontinuities, and never step backwards
                // into PCM samples already queued in CoreAudio.
                cursor = max(expected, incomingIndex)
            } else {
                cursor = expected
            }
        } else {
            cursor = incomingIndex
        }

        let pts = CMTime(value: cursor, timescale: CMTimeScale(rate))
        let duration = CMTime(value: Self.samplesPerFrame, timescale: CMTimeScale(rate))
        let ptsUs = (cursor * 1_000_000) / rate
        let durationUs = (Self.samplesPerFrame * 1_000_000) / rate
        nextSampleIndex = cursor + Self.samplesPerFrame
        return (pts, duration, ptsUs, durationUs)
    }
}

/// Small PTS-sorted reorder queue converting decode-order hardware VideoToolbox outputs
/// into strictly monotonic presentation-order frames with computed per-frame durations.
struct VideoFrameReorderBuffer<Frame> {
    private(set) var entries: [(ptsUs: Int64, frame: Frame)] = []
    private(set) var requiredReorderDepth: Int = 0
    private var maxInputPtsUs: Int64 = .min
    private(set) var lastEmittedPtsUs: Int64?
    private var smoothedDurationUs: Int64 = 33_333

    var count: Int { entries.count }
    var isEmpty: Bool { entries.isEmpty }
    var minPtsUs: Int64? { entries.first?.ptsUs }
    var maxPtsUs: Int64? { entries.last?.ptsUs }

    var bufferedDurationMs: Int64 {
        guard let first = entries.first, let last = entries.last, last.ptsUs >= first.ptsUs else {
            return 0
        }
        return (last.ptsUs - first.ptsUs) / 1_000
    }

    mutating func reset() {
        entries.removeAll(keepingCapacity: true)
        requiredReorderDepth = 0
        maxInputPtsUs = .min
        lastEmittedPtsUs = nil
        smoothedDurationUs = 33_333
    }

    mutating func markEmitted(ptsUs: Int64) {
        if let prev = lastEmittedPtsUs {
            lastEmittedPtsUs = max(prev, ptsUs)
        } else {
            lastEmittedPtsUs = ptsUs
        }
    }

    mutating func noteInputTiming(dtsUs: Int64, ptsUs: Int64) {
        if ptsUs != dtsUs || (maxInputPtsUs != .min && ptsUs < maxInputPtsUs) {
            requiredReorderDepth = max(requiredReorderDepth, 4)
        }
        if maxInputPtsUs == .min || ptsUs > maxInputPtsUs {
            maxInputPtsUs = ptsUs
        }
    }

    /// Returns `false` if the frame arrived behind `lastEmittedPtsUs` (dropped) or duplicates an existing PTS.
    @discardableResult
    mutating func insert(ptsUs: Int64, frame: Frame) -> Bool {
        if let last = lastEmittedPtsUs, ptsUs <= last {
            requiredReorderDepth = min(requiredReorderDepth + 2, 8)
            return false
        }
        var insertIndex = entries.count
        while insertIndex > 0 && entries[insertIndex - 1].ptsUs > ptsUs {
            insertIndex -= 1
        }
        if insertIndex > 0 && entries[insertIndex - 1].ptsUs == ptsUs {
            return false
        }
        entries.insert((ptsUs: ptsUs, frame: frame), at: insertIndex)
        return true
    }

    mutating func popReady(forceFlush: Bool = false) -> (ptsUs: Int64, durationUs: Int64, frame: Frame)? {
        guard !entries.isEmpty else { return nil }
        guard forceFlush || entries.count > max(1, requiredReorderDepth) else { return nil }

        let item = entries.removeFirst()
        let durationUs: Int64
        if let next = entries.first {
            let delta = next.ptsUs - item.ptsUs
            if (8_000...100_000).contains(delta) {
                smoothedDurationUs = (smoothedDurationUs * 3 + delta) / 4
                durationUs = delta
            } else {
                durationUs = smoothedDurationUs
            }
        } else {
            durationUs = smoothedDurationUs
        }
        lastEmittedPtsUs = item.ptsUs
        return (item.ptsUs, durationUs, item.frame)
    }
}

/// Hardware VideoToolbox decoder owned strictly by `SampleBufferEngine.videoDecodeQueue`.
/// Outputs zero-copy GPU IOSurface `CVPixelBuffer` frames (supporting both 8-bit SDR and 10-bit HDR).
private final class HardwareVideoDecoder {
    private final class Collector {
        var frames: [(ptsUs: Int64, pixelBuffer: CVPixelBuffer)] = []
    }

    private var session: VTDecompressionSession?
    private var activeFormat: CMVideoFormatDescription?
    private let collector = Collector()

    deinit {
        invalidate()
    }

    func reset() {
        invalidate()
    }

    func invalidate() {
        if let session {
            VTDecompressionSessionWaitForAsynchronousFrames(session)
            VTDecompressionSessionInvalidate(session)
        }
        session = nil
        activeFormat = nil
        collector.frames.removeAll()
    }

    enum DecodeOutput {
        case frames([(ptsUs: Int64, pixelBuffer: CVPixelBuffer)])
        case failure(OSStatus)
    }

    func decode(
        payload: Data,
        isAnnexB: Bool,
        isHevc: Bool,
        format: CMVideoFormatDescription,
        ptsUs: Int64
    ) -> DecodeOutput {
        let avcc = isAnnexB
            ? AnnexBConverter.toLengthPrefixed(payload, isHevc: isHevc, stripParameterSets: true)
            : payload
        guard !avcc.isEmpty else { return .frames([]) }

        if let current = activeFormat, !CFEqual(current, format) {
            invalidate()
        }
        if session == nil {
            let createStatus = createSession(format: format)
            guard createStatus == noErr else { return .failure(createStatus) }
        }
        guard let session else { return .failure(kVTInvalidSessionErr) }

        guard let sampleBuffer = makeCompressedSampleBuffer(payload: avcc, format: format, ptsUs: ptsUs) else {
            return .frames([])
        }

        collector.frames.removeAll(keepingCapacity: true)
        var infoFlags: VTDecodeInfoFlags = []
        let status = VTDecompressionSessionDecodeFrame(
            session,
            sampleBuffer: sampleBuffer,
            flags: [],
            frameRefcon: nil,
            infoFlagsOut: &infoFlags
        )

        if status != noErr {
            collector.frames.removeAll(keepingCapacity: true)
            if status == kVTInvalidSessionErr || status == kVTVideoDecoderMalfunctionErr {
                invalidate()
            }
            return .failure(status)
        }

        let output = collector.frames
        collector.frames.removeAll(keepingCapacity: true)
        return .frames(output)
    }

    private func createSession(format: CMVideoFormatDescription) -> OSStatus {
        let attrs: [String: Any] = [
            kCVPixelBufferIOSurfacePropertiesKey as String: [:] as [String: Any],
        ]
        let callback: VTDecompressionOutputCallback = { refCon, _, status, _, imageBuffer, presentationTimeStamp, _ in
            guard status == noErr, let refCon, let pixelBuffer = imageBuffer else { return }
            let collector = Unmanaged<Collector>.fromOpaque(refCon).takeUnretainedValue()
            let ptsUs: Int64
            if presentationTimeStamp.isNumeric {
                ptsUs = CMTimeConvertScale(presentationTimeStamp, timescale: 1_000_000, method: .default).value
            } else {
                ptsUs = 0
            }
            collector.frames.append((ptsUs: ptsUs, pixelBuffer: pixelBuffer))
        }
        var record = VTDecompressionOutputCallbackRecord(
            decompressionOutputCallback: callback,
            decompressionOutputRefCon: Unmanaged.passUnretained(collector).toOpaque()
        )
        var created: VTDecompressionSession?
        let status = VTDecompressionSessionCreate(
            allocator: kCFAllocatorDefault,
            formatDescription: format,
            decoderSpecification: nil,
            imageBufferAttributes: attrs as CFDictionary,
            outputCallback: &record,
            decompressionSessionOut: &created
        )
        guard status == noErr, let created else { return status }
        VTSessionSetProperty(created, key: kVTDecompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        session = created
        activeFormat = format
        return noErr
    }

    private func makeCompressedSampleBuffer(
        payload: Data,
        format: CMVideoFormatDescription,
        ptsUs: Int64
    ) -> CMSampleBuffer? {
        var blockBuffer: CMBlockBuffer?
        let length = payload.count
        var status = CMBlockBufferCreateWithMemoryBlock(
            allocator: kCFAllocatorDefault,
            memoryBlock: nil,
            blockLength: length,
            blockAllocator: kCFAllocatorDefault,
            customBlockSource: nil,
            offsetToData: 0,
            dataLength: length,
            flags: 0,
            blockBufferOut: &blockBuffer
        )
        guard status == kCMBlockBufferNoErr, let block = blockBuffer else { return nil }
        status = payload.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return kCMBlockBufferBadPointerParameterErr }
            return CMBlockBufferReplaceDataBytes(with: base, blockBuffer: block, offsetIntoDestination: 0, dataLength: length)
        }
        guard status == kCMBlockBufferNoErr else { return nil }

        var timing = CMSampleTimingInfo(
            duration: .invalid,
            presentationTimeStamp: CMTime(value: ptsUs, timescale: 1_000_000),
            decodeTimeStamp: .invalid
        )
        var sampleSize = length
        var sampleBuffer: CMSampleBuffer?
        status = CMSampleBufferCreateReady(
            allocator: kCFAllocatorDefault,
            dataBuffer: block,
            formatDescription: format,
            sampleCount: 1,
            sampleTimingEntryCount: 1,
            sampleTimingArray: &timing,
            sampleSizeEntryCount: 1,
            sampleSizeArray: &sampleSize,
            sampleBufferOut: &sampleBuffer
        )
        return status == noErr ? sampleBuffer : nil
    }
}

/// Low-level live playback engine backed by:
/// - Hardware `VTDecompressionSession` (zero-copy GPU `CVPixelBuffer`) + PTS-sorted reorder buffer
///   feeding strictly monotonic uncompressed frames to `AVSampleBufferDisplayLayer`.
/// - Sample-accurate contiguous `AudioTimelineAligner` + `CMAudioSampleBufferCreateReadyWithPacketDescriptions`
///   feeding `AVSampleBufferAudioRenderer` at pure `1.00×` rate (zero `.timeDomain` pitch-stretch crackling).
/// - Primed start/resume sequencing: both audio and video renderers are primed while `rate == 0.0`
///   before `AVSampleBufferRenderSynchronizer` advances to `1.0`.
public final class SampleBufferEngine: @unchecked Sendable {
    public struct HealthSnapshot: Sendable {
        public let diagnostics: MediaDiagnostics
        public let secondsSinceVideo: Double
        public let secondsSinceAudio: Double
        public let hasFirstFrame: Bool
        public let hasAudio: Bool
        public let startedClock: Bool
        public let rebuffering: Bool
        public let pendingVideoCount: Int
        public let pendingAudioCount: Int
    }

    private struct QueuedCompressedVideo {
        let payload: Data
        let format: CMVideoFormatDescription
        let isHevc: Bool
        let isAnnexB: Bool
        let dtsUs: Int64
        let ptsUs: Int64
        let keyframe: Bool
    }

    private struct QueuedAudio {
        let sampleBuffer: CMSampleBuffer
        let pts: CMTime
        let ptsUs: Int64
        let durationUs: Int64
    }

    private static let maxPendingVideoCount = 360
    private static let resumePendingVideoCount = 240
    private static let maxPendingAudioCount = 420
    private static let resumePendingAudioCount = 280
    private static let maxPendingBatches = 16
    private static let maxPreVideoAudioUs: Int64 = 3_000_000
    private static let audioLeadPruneToleranceUs: Int64 = 25_000
    private static let videoLookaheadUs: Int64 = 250_000
    private static let audioLookaheadUs: Int64 = 600_000
    private static let videoLateDropUs: Int64 = 120_000
    private static let maxDecodePipelineDepth = 10
    private static let maxPrimeVideoFrames = 6
    private static let maxPrimeAudioPackets = 20
    private static let compactionMinHead = 64

    public let displayLayer = AVSampleBufferDisplayLayer()
    public let snapshotter = FrameSnapshotter()

    private let audioRenderer = AVSampleBufferAudioRenderer()
    private let synchronizer = AVSampleBufferRenderSynchronizer()
    private let queue = DispatchQueue(label: "com.simplelive.samplebuffer", qos: .userInteractive)
    private let videoDecodeQueue = DispatchQueue(label: "com.simplelive.videotoolbox", qos: .userInteractive)
    private let videoDecoder = HardwareVideoDecoder()

    // Backpressure coordination (NSCondition for zero-overhead GCD thread wait + async waiters)
    private let capacityCondition = NSCondition()
    private var capacityFull = false
    private var pendingBatches = 0
    private var capacityWaiters: [UUID: CheckedContinuation<Void, Never>] = [:]

    // Queues
    private var pendingVideo: [QueuedCompressedVideo] = []
    private var pendingVideoHead = 0
    private var decodedReorder = VideoFrameReorderBuffer<CVPixelBuffer>()
    private var inFlightDecodeCount = 0
    private var decodeGeneration: UInt64 = 0

    private var pendingAudio: [QueuedAudio] = []
    private var pendingAudioHead = 0
    private var audioAligner = AudioTimelineAligner()
    private var videoRequesting = false
    private var audioRequesting = false

    // Format & timeline state
    private var videoFormat: CMVideoFormatDescription?
    private var audioFormat: CMAudioFormatDescription?
    private var videoIsHevc = false
    private var currentVideoConfigId: Int64 = -1
    private var currentAudioConfigId: Int64 = -1
    private var currentTimeline: Int64 = -1

    // Clock & playback state
    private var activeSession = false
    private var startedClock = false
    private var rebuffering = false
    private var rebufferStartedAt = 0.0
    private var clockStartedAt = 0.0
    private var awaitingKeyframe = true
    private var audioOnly = false
    private var paused = false
    private var bufferProfile: BufferProfile = .balanced
    private var clockBasePtsUs: Int64?
    private var firstVideoWallTime = 0.0
    private var maxQueuedVideoPtsUs: Int64 = .min
    private var maxEnqueuedVideoPtsUs: Int64 = .min
    private var lastVideoEnqueueWallTime = 0.0
    private var currentRate: Float = 0.0
    private var previewFrameDisplayed = false
    private var previewPtsUs: Int64?
    private var isDeallocating = false

    // Diagnostics & stats
    private var decodedFrameCounter = 0
    private var lastComputedFps: Double?
    private var fpsWindowStart = CFAbsoluteTimeGetCurrent()
    private var openStartedAt = CFAbsoluteTimeGetCurrent()
    private var firstFrameReported = false
    private var lastFrameWallTime = CFAbsoluteTimeGetCurrent()
    private var lastAudioWallTime = CFAbsoluteTimeGetCurrent()
    private var submittedVideoFrames = 0
    private var droppedFrames = 0
    private var sampleRateHz: Int?
    private var channels: Int?
    private var videoWidth: Int?
    private var videoHeight: Int?
    private var videoCodecName: String?
    private var containerName: String?
    private var hasAudioTrack = false
    private var receivedBytes: Int64 = 0

    // Health timer & notification observers
    private var healthTimer: DispatchSourceTimer?
    private var audioFlushObserver: NSObjectProtocol?

    public var onFirstFrame: ((MediaDiagnostics) -> Void)?
    public var onBuffering: ((Bool) -> Void)?
    public var onDiagnostics: ((MediaDiagnostics) -> Void)?
    public var onFailure: ((PlaybackIssue) -> Void)?

    public init() {
        displayLayer.videoGravity = .resizeAspect
        displayLayer.preventsDisplaySleepDuringVideoPlayback = true
        synchronizer.addRenderer(displayLayer)
        synchronizer.addRenderer(audioRenderer)
        synchronizer.delaysRateChangeUntilHasSufficientMediaData = false

        audioFlushObserver = NotificationCenter.default.addObserver(
            forName: NSNotification.Name.AVSampleBufferAudioRendererWasFlushedAutomatically,
            object: audioRenderer,
            queue: nil
        ) { [weak self] _ in
            guard let self else { return }
            self.queue.async { [weak self] in
                self?.handleAudioRendererFlushed()
            }
        }
    }

    deinit {
        isDeallocating = true
        if let observer = audioFlushObserver {
            NotificationCenter.default.removeObserver(observer)
            audioFlushObserver = nil
        }
        healthTimer?.cancel()
        healthTimer = nil
        displayLayer.stopRequestingMediaData()
        audioRenderer.stopRequestingMediaData()
        let decoder = videoDecoder
        videoDecodeQueue.async {
            decoder.invalidate()
        }
        wakeAllCapacityWaiters()
    }

    // MARK: - Container-Aware Thresholds

    private var isSegmentedContainer: Bool {
        containerName == "MPEGTS" || containerName == "FMP4"
    }

    private var effectiveTargetBufferMs: Int64 {
        isSegmentedContainer ? max(bufferProfile.targetBufferMs, 800) : bufferProfile.targetBufferMs
    }

    private var effectiveResumeBufferMs: Int64 {
        isSegmentedContainer ? max(bufferProfile.resumeBufferMs, 900) : bufferProfile.resumeBufferMs
    }

    private var effectiveMaxDropAheadMs: Int64 {
        let base: Int64
        switch bufferProfile {
        case .lowLatency: base = 5_000
        case .balanced: base = 8_000
        case .stable: base = 12_000
        }
        return isSegmentedContainer ? max(base, 12_000) : base
    }

    // MARK: - Public Control API

    public func configure(container: String, bufferProfile: BufferProfile, audioOnly: Bool) {
        queue.async { [weak self] in
            guard let self else { return }
            self.resetInternal()
            self.activeSession = true
            self.containerName = container
            self.bufferProfile = bufferProfile
            self.audioOnly = audioOnly
            self.openStartedAt = CFAbsoluteTimeGetCurrent()
            self.startHealthTimer()
        }
    }

    public func setAudioOnly(_ enabled: Bool) {
        queue.async { [weak self] in
            guard let self else { return }
            if self.audioOnly == enabled { return }
            self.audioOnly = enabled
            if enabled {
                self.invalidateVideoPipeline()
                self.pendingVideo.removeAll()
                self.pendingVideoHead = 0
                self.displayLayer.flushAndRemoveImage()
                self.updateBackpressureState()
            } else {
                self.invalidateVideoPipeline()
                self.displayLayer.flush()
                self.awaitingKeyframe = true
                self.previewFrameDisplayed = false
                self.previewPtsUs = nil
            }
        }
    }

    public func setPaused(_ paused: Bool) {
        queue.async { [weak self] in
            guard let self else { return }
            self.paused = paused
            if self.startedClock {
                if paused {
                    self.currentRate = 0.0
                    self.synchronizer.setRate(0.0, time: self.synchronizer.currentTime())
                } else if !self.rebuffering {
                    self.currentRate = 1.0
                    self.synchronizer.setRate(1.0, time: self.synchronizer.currentTime())
                    self.pumpVideoDecode()
                    self.drainVideoQueue()
                    self.drainAudioQueue()
                }
            }
            self.updateBackpressureState()
        }
    }

    public func addReceivedBytes(_ count: Int64) {
        queue.async { [weak self] in
            self?.receivedBytes += count
        }
    }

    public func handle(_ events: [DemuxEvent]) {
        capacityCondition.lock()
        pendingBatches += 1
        capacityCondition.unlock()
        queue.async { [weak self] in
            guard let self else { return }
            defer {
                self.capacityCondition.lock()
                self.pendingBatches = max(0, self.pendingBatches - 1)
                self.capacityCondition.unlock()
                self.updateBackpressureState()
            }
            for event in events {
                self.process(event)
            }
            self.pumpVideoDecode()
            self.evaluatePlaybackState()
            self.drainVideoQueue()
            self.drainAudioQueue()
        }
    }

    public func flushAndReset() {
        wakeAllCapacityWaiters()
        queue.async { [weak self] in
            self?.resetInternal()
        }
    }

    /// Blocks a dedicated GCD stream reader thread (zero Swift cooperative pool overhead)
    /// while pending queues or in-flight batches are above the high-water mark.
    public func waitForBufferCapacitySync(isCancelled: () -> Bool) {
        if isCancelled() || isDeallocating { return }
        capacityCondition.lock()
        defer { capacityCondition.unlock() }
        while (capacityFull || pendingBatches >= Self.maxPendingBatches) && !isCancelled() && !isDeallocating {
            capacityCondition.wait(until: Date().addingTimeInterval(0.05))
        }
    }

    /// Suspends an async caller when pending FIFO queues exceed the high-water mark.
    public func waitForBufferCapacity() async {
        if Task.isCancelled || isDeallocating { return }
        let waiterId = UUID()
        await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                capacityCondition.lock()
                if !(capacityFull || pendingBatches >= Self.maxPendingBatches) || Task.isCancelled || isDeallocating {
                    capacityCondition.unlock()
                    continuation.resume()
                    return
                }
                capacityWaiters[waiterId] = continuation
                capacityCondition.unlock()
            }
        } onCancel: { [weak self] in
            self?.resumeCapacityWaiter(id: waiterId)
        }
    }

    public func snapshotHealth() async -> HealthSnapshot {
        await withCheckedContinuation { continuation in
            queue.async { [weak self] in
                guard let self else {
                    continuation.resume(returning: HealthSnapshot(
                        diagnostics: MediaDiagnostics(),
                        secondsSinceVideo: 0,
                        secondsSinceAudio: 0,
                        hasFirstFrame: false,
                        hasAudio: false,
                        startedClock: false,
                        rebuffering: false,
                        pendingVideoCount: 0,
                        pendingAudioCount: 0
                    ))
                    return
                }
                let now = CFAbsoluteTimeGetCurrent()
                let diag = self.buildDiagnostics()
                continuation.resume(returning: HealthSnapshot(
                    diagnostics: diag,
                    secondsSinceVideo: now - self.lastFrameWallTime,
                    secondsSinceAudio: now - self.lastAudioWallTime,
                    hasFirstFrame: self.firstFrameReported,
                    hasAudio: self.hasAudioTrack,
                    startedClock: self.startedClock,
                    rebuffering: self.rebuffering,
                    pendingVideoCount: self.pendingVideoCount + self.decodedReorder.count,
                    pendingAudioCount: self.pendingAudioCount
                ))
            }
        }
    }

    // MARK: - FIFO Helpers

    private var pendingVideoCount: Int {
        max(0, pendingVideo.count - pendingVideoHead)
    }

    private var pendingAudioCount: Int {
        max(0, pendingAudio.count - pendingAudioHead)
    }

    private var pendingVideoDurationMs: Int64 {
        guard pendingVideoHead + 1 < pendingVideo.count else { return 0 }
        let first = pendingVideo[pendingVideoHead]
        guard let last = pendingVideo.last else { return 0 }
        return max(0, (last.dtsUs - first.dtsUs) / 1_000)
    }

    private var totalVideoBufferedMs: Int64 {
        let compressedMs = pendingVideoDurationMs
        let decodedMs = decodedReorder.bufferedDurationMs
        if let minDecoded = decodedReorder.minPtsUs, maxQueuedVideoPtsUs != .min, maxQueuedVideoPtsUs >= minDecoded {
            return max(compressedMs + decodedMs, (maxQueuedVideoPtsUs - minDecoded) / 1_000)
        }
        return compressedMs + decodedMs
    }

    private var pendingAudioDurationMs: Int64 {
        guard pendingAudioHead + 1 < pendingAudio.count else { return 0 }
        let first = pendingAudio[pendingAudioHead]
        guard let last = pendingAudio.last else { return 0 }
        return max(0, (last.ptsUs + last.durationUs - first.ptsUs) / 1_000)
    }

    private func popVideo() -> QueuedCompressedVideo? {
        guard pendingVideoHead < pendingVideo.count else { return nil }
        let item = pendingVideo[pendingVideoHead]
        pendingVideoHead += 1
        if pendingVideoHead == pendingVideo.count {
            pendingVideo.removeAll(keepingCapacity: true)
            pendingVideoHead = 0
        } else if pendingVideoHead > Self.compactionMinHead && pendingVideoHead * 2 >= pendingVideo.count {
            pendingVideo.removeFirst(pendingVideoHead)
            pendingVideoHead = 0
        }
        return item
    }

    private func popAudio() -> QueuedAudio? {
        guard pendingAudioHead < pendingAudio.count else { return nil }
        let item = pendingAudio[pendingAudioHead]
        pendingAudioHead += 1
        if pendingAudioHead == pendingAudio.count {
            pendingAudio.removeAll(keepingCapacity: true)
            pendingAudioHead = 0
        } else if pendingAudioHead > Self.compactionMinHead && pendingAudioHead * 2 >= pendingAudio.count {
            pendingAudio.removeFirst(pendingAudioHead)
            pendingAudioHead = 0
        }
        return item
    }

    private func pruneAudioOlderThan(_ minEndPtsUs: Int64) {
        while pendingAudioHead < pendingAudio.count {
            let item = pendingAudio[pendingAudioHead]
            if item.ptsUs + item.durationUs < minEndPtsUs {
                pendingAudioHead += 1
            } else {
                break
            }
        }
        if pendingAudioHead == pendingAudio.count {
            pendingAudio.removeAll(keepingCapacity: true)
            pendingAudioHead = 0
        } else if pendingAudioHead > Self.compactionMinHead && pendingAudioHead * 2 >= pendingAudio.count {
            pendingAudio.removeFirst(pendingAudioHead)
            pendingAudioHead = 0
        }
    }

    // MARK: - Backpressure

    private func updateBackpressureState() {
        let shouldThrottle: Bool
        if !activeSession {
            shouldThrottle = false
        } else {
            let vCount = pendingVideoCount + decodedReorder.count
            let aCount = pendingAudioCount
            let vDurMs = totalVideoBufferedMs
            let highWaterMs = max(effectiveTargetBufferMs + 3_500, isSegmentedContainer ? 8_000 : 4_500)
            let lowWaterMs = max(effectiveTargetBufferMs + 1_800, isSegmentedContainer ? 4_500 : 2_400)

            capacityCondition.lock()
            let wasFull = capacityFull
            capacityCondition.unlock()

            if wasFull {
                let drained = vDurMs <= lowWaterMs &&
                    vCount <= Self.resumePendingVideoCount &&
                    aCount <= Self.resumePendingAudioCount
                shouldThrottle = !drained
            } else {
                shouldThrottle = vDurMs >= highWaterMs ||
                    vCount >= Self.maxPendingVideoCount ||
                    aCount >= Self.maxPendingAudioCount
            }
        }

        let toWake: [CheckedContinuation<Void, Never>]
        capacityCondition.lock()
        let changed = (capacityFull != shouldThrottle)
        capacityFull = shouldThrottle
        let canWakeBatches = pendingBatches < Self.maxPendingBatches
        if !shouldThrottle && canWakeBatches {
            toWake = capacityWaiters.isEmpty ? [] : Array(capacityWaiters.values)
            capacityWaiters.removeAll()
            capacityCondition.broadcast()
        } else if changed {
            toWake = []
            capacityCondition.broadcast()
        } else {
            toWake = []
        }
        capacityCondition.unlock()

        for waiter in toWake {
            waiter.resume()
        }
    }

    private func resumeCapacityWaiter(id: UUID) {
        capacityCondition.lock()
        let waiter = capacityWaiters.removeValue(forKey: id)
        capacityCondition.unlock()
        waiter?.resume()
    }

    private func wakeAllCapacityWaiters() {
        capacityCondition.lock()
        capacityFull = false
        let waiters = Array(capacityWaiters.values)
        capacityWaiters.removeAll()
        capacityCondition.broadcast()
        capacityCondition.unlock()
        for waiter in waiters {
            waiter.resume()
        }
    }

    // MARK: - Timer & Reset

    private func startHealthTimer() {
        healthTimer?.cancel()
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + .milliseconds(30), repeating: .milliseconds(30))
        timer.setEventHandler { [weak self] in
            guard let self, self.activeSession else { return }
            self.pumpVideoDecode()
            self.evaluatePlaybackState()
            self.drainVideoQueue()
            self.drainAudioQueue()
            self.updateBackpressureState()
        }
        healthTimer = timer
        timer.resume()
    }

    private func invalidateVideoPipeline() {
        decodeGeneration &+= 1
        decodedReorder.reset()
        inFlightDecodeCount = 0
        let decoder = videoDecoder
        videoDecodeQueue.async {
            decoder.reset()
        }
    }

    private func stopVideoRequesting() {
        if videoRequesting {
            displayLayer.stopRequestingMediaData()
            videoRequesting = false
        }
    }

    private func stopAudioRequesting() {
        if audioRequesting {
            audioRenderer.stopRequestingMediaData()
            audioRequesting = false
        }
    }

    private func resetInternal() {
        activeSession = false
        healthTimer?.cancel()
        healthTimer = nil
        stopVideoRequesting()
        stopAudioRequesting()
        invalidateVideoPipeline()
        pendingVideo.removeAll()
        pendingVideoHead = 0
        pendingAudio.removeAll()
        pendingAudioHead = 0
        audioAligner.reset(sampleRate: 48_000)
        displayLayer.flushAndRemoveImage()
        audioRenderer.flush()
        currentRate = 0.0
        synchronizer.setRate(0.0, time: .zero)
        videoFormat = nil
        audioFormat = nil
        currentVideoConfigId = -1
        currentAudioConfigId = -1
        currentTimeline = -1
        startedClock = false
        rebuffering = false
        rebufferStartedAt = 0.0
        clockStartedAt = 0.0
        awaitingKeyframe = true
        previewFrameDisplayed = false
        previewPtsUs = nil
        clockBasePtsUs = nil
        firstVideoWallTime = 0.0
        maxQueuedVideoPtsUs = .min
        maxEnqueuedVideoPtsUs = .min
        lastVideoEnqueueWallTime = 0.0
        firstFrameReported = false
        submittedVideoFrames = 0
        droppedFrames = 0
        decodedFrameCounter = 0
        lastComputedFps = nil
        fpsWindowStart = CFAbsoluteTimeGetCurrent()
        lastFrameWallTime = CFAbsoluteTimeGetCurrent()
        lastAudioWallTime = CFAbsoluteTimeGetCurrent()
        receivedBytes = 0
        hasAudioTrack = false
        sampleRateHz = nil
        channels = nil
        videoWidth = nil
        videoHeight = nil
        videoCodecName = nil
        snapshotter.reset()
        wakeAllCapacityWaiters()
    }

    private func handleAudioRendererFlushed() {
        stopAudioRequesting()
        guard activeSession else { return }
        if startedClock, let syncUs = currentSyncPtsUs() {
            pruneAudioOlderThan(syncUs - 40_000)
        }
        drainAudioQueue()
        updateBackpressureState()
    }

    // MARK: - Event Processing

    private func process(_ event: DemuxEvent) {
        switch event {
        case .header(let audio, _):
            hasAudioTrack = hasAudioTrack || audio

        case .avcConfig(let id, let w, let h, let sps, let pps):
            guard let desc = AnnexBConverter.makeH264FormatDescription(sps: sps, pps: pps) else {
                onFailure?(PlaybackIssue(stage: .demux, reason: .unsupported, detail: "avc_format"))
                return
            }
            videoFormat = desc
            videoIsHevc = false
            currentVideoConfigId = id
            videoCodecName = "AVC"
            let dims = CMVideoFormatDescriptionGetDimensions(desc)
            videoWidth = w > 0 ? Int(w) : Int(dims.width)
            videoHeight = h > 0 ? Int(h) : Int(dims.height)
            awaitingKeyframe = true
            invalidateVideoPipeline()

        case .hevcConfig(let id, let w, let h, _, let vps, let sps, let pps):
            guard let desc = AnnexBConverter.makeHEVCFormatDescription(vps: vps, sps: sps, pps: pps) else {
                onFailure?(PlaybackIssue(stage: .demux, reason: .unsupported, detail: "hevc_format"))
                return
            }
            videoFormat = desc
            videoIsHevc = true
            currentVideoConfigId = id
            videoCodecName = "HEVC"
            let dims = CMVideoFormatDescriptionGetDimensions(desc)
            videoWidth = w > 0 ? Int(w) : Int(dims.width)
            videoHeight = h > 0 ? Int(h) : Int(dims.height)
            awaitingKeyframe = true
            invalidateVideoPipeline()

        case .aacConfig(let id, let rate, let ch, let asc):
            guard let desc = AnnexBConverter.makeAACFormatDescription(sampleRate: Int(rate), channels: Int(ch), asc: asc) else {
                onFailure?(PlaybackIssue(stage: .audioOutput, reason: .unsupported, detail: "aac_format"))
                return
            }
            audioFormat = desc
            currentAudioConfigId = id
            sampleRateHz = Int(rate)
            channels = Int(ch)
            audioAligner.reset(sampleRate: Int(rate))
            hasAudioTrack = true

        case .sample(let isVideo, let configId, let timeline, let dtsUs, let ptsUs, let keyframe, let data, let isAnnexB):
            if currentTimeline != -1 && timeline != currentTimeline {
                stopVideoRequesting()
                stopAudioRequesting()
                invalidateVideoPipeline()
                pendingVideo.removeAll(keepingCapacity: true)
                pendingVideoHead = 0
                pendingAudio.removeAll(keepingCapacity: true)
                pendingAudioHead = 0
                audioAligner.reset(sampleRate: sampleRateHz ?? 48_000)
                displayLayer.flush()
                audioRenderer.flush()
                currentRate = 0.0
                synchronizer.setRate(0.0, time: .zero)
                startedClock = false
                rebuffering = false
                clockBasePtsUs = nil
                previewFrameDisplayed = false
                previewPtsUs = nil
                maxQueuedVideoPtsUs = .min
                maxEnqueuedVideoPtsUs = .min
                awaitingKeyframe = true
            }
            currentTimeline = timeline
            if isVideo {
                queueVideoSample(configId: configId, dtsUs: dtsUs, ptsUs: ptsUs, keyframe: keyframe, data: data, isAnnexB: isAnnexB)
            } else {
                queueAudioSample(configId: configId, ptsUs: ptsUs, data: data)
            }

        case .videoEnd:
            break
        }
    }

    private func queueVideoSample(configId: Int64, dtsUs: Int64, ptsUs: Int64, keyframe: Bool, data: Data, isAnnexB: Bool) {
        guard !audioOnly, let format = videoFormat, configId == currentVideoConfigId, !data.isEmpty else { return }

        if awaitingKeyframe {
            guard keyframe else {
                droppedFrames += 1
                return
            }
            awaitingKeyframe = false
        }

        decodedReorder.noteInputTiming(dtsUs: dtsUs, ptsUs: ptsUs)

        if maxQueuedVideoPtsUs == .min || ptsUs > maxQueuedVideoPtsUs {
            maxQueuedVideoPtsUs = ptsUs
        }

        if clockBasePtsUs == nil {
            clockBasePtsUs = ptsUs
            firstVideoWallTime = CFAbsoluteTimeGetCurrent()
            pruneAudioOlderThan(ptsUs - Self.audioLeadPruneToleranceUs)
        }

        pendingVideo.append(QueuedCompressedVideo(
            payload: data,
            format: format,
            isHevc: videoIsHevc,
            isAnnexB: isAnnexB,
            dtsUs: dtsUs,
            ptsUs: ptsUs,
            keyframe: keyframe
        ))
    }

    private func queueAudioSample(configId: Int64, ptsUs: Int64, data: Data) {
        guard let format = audioFormat, configId == currentAudioConfigId, !data.isEmpty else { return }

        if audioRenderer.status == .failed {
            stopAudioRequesting()
            audioRenderer.flush()
        }

        let aligned = audioAligner.nextTimestamp(incomingPtsUs: ptsUs)
        guard let sample = Self.makeAudioSampleBuffer(
            payload: data,
            format: format,
            pts: aligned.pts,
            duration: aligned.duration
        ) else {
            return
        }

        lastAudioWallTime = CFAbsoluteTimeGetCurrent()
        pendingAudio.append(QueuedAudio(
            sampleBuffer: sample,
            pts: aligned.pts,
            ptsUs: aligned.ptsUs,
            durationUs: aligned.durationUs
        ))

        if audioOnly {
            if clockBasePtsUs == nil {
                clockBasePtsUs = aligned.ptsUs
            }
        } else if awaitingKeyframe {
            // Keep only the most recent 3s of audio until the first video IDR anchors the clock.
            pruneAudioOlderThan(aligned.ptsUs - Self.maxPreVideoAudioUs)
        }
    }

    // MARK: - Hardware Decode Pipeline

    private func pumpVideoDecode() {
        guard activeSession, !audioOnly, !paused else { return }

        let targetDepth = (!startedClock && !previewFrameDisplayed)
            ? max(6, decodedReorder.requiredReorderDepth + 2)
            : max(Self.maxDecodePipelineDepth, decodedReorder.requiredReorderDepth + 4)

        while (inFlightDecodeCount + decodedReorder.count) < targetDepth, let packet = popVideo() {
            let gen = decodeGeneration
            inFlightDecodeCount += 1
            let decoder = videoDecoder
            videoDecodeQueue.async { [weak self] in
                let result = decoder.decode(
                    payload: packet.payload,
                    isAnnexB: packet.isAnnexB,
                    isHevc: packet.isHevc,
                    format: packet.format,
                    ptsUs: packet.ptsUs
                )
                guard let self else { return }
                self.queue.async { [weak self] in
                    self?.handleDecodeResult(result, generation: gen)
                }
            }
        }
    }

    private func handleDecodeResult(
        _ result: HardwareVideoDecoder.DecodeOutput,
        generation: UInt64
    ) {
        guard generation == decodeGeneration else { return }
        inFlightDecodeCount = max(0, inFlightDecodeCount - 1)
        guard activeSession, !audioOnly else { return }

        switch result {
        case .failure(let status):
            if status == kVTInvalidSessionErr || status == kVTVideoDecoderMalfunctionErr {
                awaitingKeyframe = true
            }
            droppedFrames += 1
        case .frames(let frames):
            let now = CFAbsoluteTimeGetCurrent()
            for item in frames {
                snapshotter.recordPixelBuffer(item.pixelBuffer)
                decodedFrameCounter += 1
                lastFrameWallTime = now

                if !previewFrameDisplayed && !startedClock {
                    previewFrameDisplayed = true
                    previewPtsUs = item.ptsUs
                    clockBasePtsUs = item.ptsUs
                    firstVideoWallTime = now
                    pruneAudioOlderThan(item.ptsUs - Self.audioLeadPruneToleranceUs)

                    let previewTime = CMTime(value: item.ptsUs, timescale: 1_000_000)
                    synchronizer.setRate(0.0, time: previewTime)
                    if let sample = Self.makeImageSampleBuffer(
                        pixelBuffer: item.pixelBuffer,
                        ptsUs: item.ptsUs,
                        durationUs: 33_333,
                        displayImmediately: true
                    ) {
                        displayLayer.enqueue(sample)
                        submittedVideoFrames += 1
                        maxEnqueuedVideoPtsUs = item.ptsUs
                        lastVideoEnqueueWallTime = now
                    }
                    decodedReorder.markEmitted(ptsUs: item.ptsUs)
                    reportFirstFrameIfNeeded()
                } else {
                    if !startedClock, let pPts = previewPtsUs, item.ptsUs <= pPts {
                        // Discard pre-IDR RASL frames older than the displayed preview frame.
                        continue
                    }
                    if !decodedReorder.insert(ptsUs: item.ptsUs, frame: item.pixelBuffer) {
                        droppedFrames += 1
                    }
                }
            }
        }

        evaluatePlaybackState()
        drainVideoQueue()
        drainAudioQueue()
        pumpVideoDecode()
        updateBackpressureState()
    }

    // MARK: - Clock, Buffering & Priming

    private func evaluatePlaybackState() {
        guard activeSession else { return }

        if !startedClock {
            tryStartSynchronizer()
            return
        }

        guard !paused, !audioOnly else { return }

        let now = CFAbsoluteTimeGetCurrent()
        guard let syncUs = currentSyncPtsUs() else { return }

        if rebuffering {
            let bufferedMs = totalVideoBufferedMs
            let waitElapsed = now - rebufferStartedAt
            let ready = bufferedMs >= effectiveResumeBufferMs ||
                ((pendingVideoCount + decodedReorder.count) >= 2 && waitElapsed >= 1.5)
            if ready {
                resumeFromRebuffer()
            }
            return
        }

        // Check starvation rebuffer only when all compressed, in-flight, and reordered buffers are dry.
        if pendingVideoCount == 0 && inFlightDecodeCount == 0 && decodedReorder.isEmpty &&
            maxEnqueuedVideoPtsUs != .min && syncUs > maxEnqueuedVideoPtsUs + 250_000 &&
            (now - lastVideoEnqueueWallTime) > 0.25 {
            rebuffering = true
            rebufferStartedAt = now
            currentRate = 0.0
            synchronizer.setRate(0.0, time: synchronizer.currentTime())
            onBuffering?(true)
            return
        }

        // Whole-GOP jump only when live drift genuinely exceeds high threshold.
        // Normal playback stays strictly at 1.00× (zero audio pitch-shift/time-domain distortion).
        let bufferedAheadMs = currentBufferedAheadMs(syncUs: syncUs)
        let sinceStart = now - clockStartedAt
        if bufferedAheadMs > effectiveMaxDropAheadMs && sinceStart >= 0.5 {
            _ = jumpToLatestSafeKeyframe()
        }
    }

    private func chooseStartTime(videoAnchorUs: Int64) -> CMTime {
        pruneAudioOlderThan(videoAnchorUs - Self.audioLeadPruneToleranceUs)
        if pendingAudioHead < pendingAudio.count {
            let firstAudio = pendingAudio[pendingAudioHead]
            if abs(firstAudio.ptsUs - videoAnchorUs) <= 50_000 {
                return firstAudio.pts
            }
        }
        return CMTime(value: videoAnchorUs, timescale: 1_000_000)
    }

    private func primeAndStartClock(at startTime: CMTime) {
        currentRate = 0.0
        synchronizer.setRate(0.0, time: startTime)
        startedClock = true
        rebuffering = false
        clockStartedAt = CFAbsoluteTimeGetCurrent()

        // Prime both audio and video renderers BEFORE starting the synchronizer clock
        // so CoreAudio never underruns on the initial render callback.
        drainAudioQueue(priming: true)
        drainVideoQueue(priming: true)

        if !paused {
            currentRate = 1.0
            synchronizer.setRate(1.0, time: startTime)
        }
    }

    private func tryStartSynchronizer() {
        guard let basePtsUs = clockBasePtsUs else { return }

        if audioOnly {
            let bufferedMs = pendingAudioDurationMs
            if bufferedMs >= effectiveTargetBufferMs {
                let startTime = chooseStartTime(videoAnchorUs: basePtsUs)
                primeAndStartClock(at: startTime)
                reportFirstFrameIfNeeded()
            }
            return
        }

        let latestVideoPtsUs = maxQueuedVideoPtsUs == .min ? maxEnqueuedVideoPtsUs : maxQueuedVideoPtsUs
        let bufferedStartupMs = max(totalVideoBufferedMs, max(0, (latestVideoPtsUs - basePtsUs) / 1_000))
        let totalVideoFrames = submittedVideoFrames + pendingVideoCount + decodedReorder.count
        let wallElapsedMs = (CFAbsoluteTimeGetCurrent() - firstVideoWallTime) * 1_000.0
        let fallbackReady = totalVideoFrames >= 2 && wallElapsedMs >= Double(min(effectiveTargetBufferMs, 900))

        guard bufferedStartupMs >= effectiveTargetBufferMs || fallbackReady else {
            return
        }

        var videoAnchorUs = decodedReorder.minPtsUs ?? basePtsUs
        if pendingVideoHead < pendingVideo.count {
            let inspectEnd = min(pendingVideo.count, pendingVideoHead + 8)
            for idx in pendingVideoHead..<inspectEnd {
                if pendingVideo[idx].ptsUs < videoAnchorUs {
                    videoAnchorUs = pendingVideo[idx].ptsUs
                }
            }
        }
        if let prev = previewPtsUs {
            videoAnchorUs = max(videoAnchorUs, prev)
        }
        clockBasePtsUs = videoAnchorUs

        let startTime = chooseStartTime(videoAnchorUs: videoAnchorUs)
        primeAndStartClock(at: startTime)
    }

    private func resumeFromRebuffer() {
        let videoAnchorUs: Int64
        if let minDecoded = decodedReorder.minPtsUs {
            videoAnchorUs = minDecoded
        } else if pendingVideoHead < pendingVideo.count {
            let inspectEnd = min(pendingVideo.count, pendingVideoHead + 8)
            var minPts = pendingVideo[pendingVideoHead].ptsUs
            for idx in (pendingVideoHead + 1)..<inspectEnd {
                if pendingVideo[idx].ptsUs < minPts {
                    minPts = pendingVideo[idx].ptsUs
                }
            }
            videoAnchorUs = minPts
        } else {
            videoAnchorUs = maxEnqueuedVideoPtsUs == .min ? (clockBasePtsUs ?? 0) : maxEnqueuedVideoPtsUs
        }

        stopAudioRequesting()
        audioRenderer.flush()
        let startTime = chooseStartTime(videoAnchorUs: videoAnchorUs)
        primeAndStartClock(at: startTime)
        pumpVideoDecode()
        onBuffering?(false)
    }

    /// Jumps forward cleanly to the latest keyframe in `pendingVideo` that keeps roughly
    /// `effectiveTargetBufferMs` behind the live tail. Never drops individual P/B frames mid-GOP.
    private func jumpToLatestSafeKeyframe() -> Bool {
        guard pendingVideoCount > 0, maxQueuedVideoPtsUs != .min else { return false }
        let desiredAnchorUs = maxQueuedVideoPtsUs - effectiveTargetBufferMs * 1_000

        var targetIndex: Int?
        var latestKeyframeIndex: Int?
        for idx in pendingVideoHead..<pendingVideo.count {
            let item = pendingVideo[idx]
            if item.keyframe {
                latestKeyframeIndex = idx
                if item.ptsUs <= desiredAnchorUs {
                    targetIndex = idx
                }
            }
        }

        guard let chosen = targetIndex ?? latestKeyframeIndex, chosen > pendingVideoHead else {
            return false
        }

        let skipped = (chosen - pendingVideoHead) + decodedReorder.count
        let newAnchorUs = pendingVideo[chosen].ptsUs
        pendingVideoHead = chosen
        droppedFrames += skipped

        stopVideoRequesting()
        stopAudioRequesting()
        invalidateVideoPipeline()
        displayLayer.flush()
        audioRenderer.flush()
        maxEnqueuedVideoPtsUs = newAnchorUs
        lastVideoEnqueueWallTime = CFAbsoluteTimeGetCurrent()

        let startTime = chooseStartTime(videoAnchorUs: newAnchorUs)
        primeAndStartClock(at: startTime)
        pumpVideoDecode()
        return true
    }

    // MARK: - Queue Draining (`requestMediaDataWhenReady`)

    private func drainVideoQueue(priming: Bool = false) {
        guard activeSession, startedClock, !rebuffering, !audioOnly else { return }

        if displayLayer.status == .failed || displayLayer.requiresFlushToResumeDecoding {
            stopVideoRequesting()
            displayLayer.flush()
        }

        let syncUs = currentSyncPtsUs()
        var enqueuedThisPass = 0

        while displayLayer.isReadyForMoreMediaData {
            if priming && enqueuedThisPass >= Self.maxPrimeVideoFrames {
                break
            }
            if !priming, let syncUs, let nextPts = decodedReorder.minPtsUs,
               nextPts > syncUs + Self.videoLookaheadUs {
                break
            }
            let allowFinalFlush = !priming && pendingVideoCount == 0 && inFlightDecodeCount == 0 &&
                (decodedReorder.count == 1 || (CFAbsoluteTimeGetCurrent() - lastFrameWallTime) > 0.25)
            guard let next = decodedReorder.popReady(forceFlush: allowFinalFlush) else {
                break
            }
            if !priming, let syncUs, next.ptsUs < syncUs - Self.videoLateDropUs {
                droppedFrames += 1
                continue
            }
            guard let sample = Self.makeImageSampleBuffer(
                pixelBuffer: next.frame,
                ptsUs: next.ptsUs,
                durationUs: next.durationUs,
                displayImmediately: false
            ) else {
                droppedFrames += 1
                continue
            }
            displayLayer.enqueue(sample)
            enqueuedThisPass += 1
            submittedVideoFrames += 1
            let now = CFAbsoluteTimeGetCurrent()
            if maxEnqueuedVideoPtsUs == .min || next.ptsUs > maxEnqueuedVideoPtsUs {
                maxEnqueuedVideoPtsUs = next.ptsUs
            }
            lastVideoEnqueueWallTime = now
            reportFirstFrameIfNeeded()
        }

        pumpVideoDecode()

        if !decodedReorder.isEmpty && !videoRequesting {
            videoRequesting = true
            displayLayer.requestMediaDataWhenReady(on: queue) { [weak self] in
                guard let self else { return }
                self.drainVideoQueue()
                self.updateBackpressureState()
            }
        } else if decodedReorder.isEmpty && videoRequesting {
            stopVideoRequesting()
        }
    }

    private func drainAudioQueue(priming: Bool = false) {
        guard activeSession, startedClock, !rebuffering else { return }

        if audioRenderer.status == .failed {
            stopAudioRequesting()
            audioRenderer.flush()
        }

        let syncUs = currentSyncPtsUs()
        var enqueuedThisPass = 0

        while audioRenderer.isReadyForMoreMediaData, pendingAudioHead < pendingAudio.count {
            if priming && enqueuedThisPass >= Self.maxPrimeAudioPackets {
                break
            }
            if !priming, let syncUs {
                let next = pendingAudio[pendingAudioHead]
                if next.ptsUs > syncUs + Self.audioLookaheadUs {
                    break
                }
            }
            guard let next = popAudio() else { break }
            audioRenderer.enqueue(next.sampleBuffer)
            enqueuedThisPass += 1
            lastAudioWallTime = CFAbsoluteTimeGetCurrent()
            if audioOnly {
                reportFirstFrameIfNeeded()
            }
        }

        if pendingAudioCount > 0 && !audioRequesting {
            audioRequesting = true
            audioRenderer.requestMediaDataWhenReady(on: queue) { [weak self] in
                guard let self else { return }
                self.drainAudioQueue()
                self.updateBackpressureState()
            }
        } else if pendingAudioCount == 0 && audioRequesting {
            stopAudioRequesting()
        }
    }

    private func reportFirstFrameIfNeeded() {
        guard !firstFrameReported else { return }
        firstFrameReported = true
        let elapsedMs = Int64((CFAbsoluteTimeGetCurrent() - openStartedAt) * 1_000)
        var diag = buildDiagnostics()
        diag.firstFrameMs = max(0, elapsedMs)
        onFirstFrame?(diag)
    }

    private func currentSyncPtsUs() -> Int64? {
        guard startedClock else { return clockBasePtsUs }
        let ct = synchronizer.currentTime()
        if ct.isNumeric {
            return CMTimeConvertScale(ct, timescale: 1_000_000, method: .default).value
        }
        return clockBasePtsUs
    }

    private func currentBufferedAheadMs(syncUs: Int64) -> Int64 {
        let tailPtsUs: Int64
        if audioOnly {
            guard let last = pendingAudio.last else { return 0 }
            tailPtsUs = last.ptsUs + last.durationUs
        } else if maxQueuedVideoPtsUs != .min {
            tailPtsUs = maxQueuedVideoPtsUs
        } else if maxEnqueuedVideoPtsUs != .min {
            tailPtsUs = maxEnqueuedVideoPtsUs
        } else {
            return 0
        }
        return max(0, (tailPtsUs - syncUs) / 1_000)
    }

    // MARK: - CMSampleBuffer Builders

    static func makeImageSampleBuffer(
        pixelBuffer: CVPixelBuffer,
        ptsUs: Int64,
        durationUs: Int64,
        displayImmediately: Bool
    ) -> CMSampleBuffer? {
        var format: CMVideoFormatDescription?
        let fmtStatus = CMVideoFormatDescriptionCreateForImageBuffer(
            allocator: kCFAllocatorDefault,
            imageBuffer: pixelBuffer,
            formatDescriptionOut: &format
        )
        guard fmtStatus == noErr, let format else { return nil }

        var timing = CMSampleTimingInfo(
            duration: CMTime(value: max(1, durationUs), timescale: 1_000_000),
            presentationTimeStamp: CMTime(value: ptsUs, timescale: 1_000_000),
            decodeTimeStamp: .invalid
        )
        var sampleBuffer: CMSampleBuffer?
        let status = CMSampleBufferCreateReadyWithImageBuffer(
            allocator: kCFAllocatorDefault,
            imageBuffer: pixelBuffer,
            formatDescription: format,
            sampleTiming: &timing,
            sampleBufferOut: &sampleBuffer
        )
        guard status == noErr, let buffer = sampleBuffer else { return nil }

        if displayImmediately,
           let attachments = CMSampleBufferGetSampleAttachmentsArray(buffer, createIfNecessary: true) {
            let dict = unsafeBitCast(CFArrayGetValueAtIndex(attachments, 0), to: CFMutableDictionary.self)
            CFDictionarySetValue(
                dict,
                Unmanaged.passUnretained(kCMSampleAttachmentKey_DisplayImmediately).toOpaque(),
                Unmanaged.passUnretained(kCFBooleanTrue).toOpaque()
            )
        }
        return buffer
    }

    static func makeAudioSampleBuffer(
        payload: Data,
        format: CMAudioFormatDescription,
        pts: CMTime,
        duration: CMTime
    ) -> CMSampleBuffer? {
        var blockBuffer: CMBlockBuffer?
        let length = payload.count
        var status = CMBlockBufferCreateWithMemoryBlock(
            allocator: kCFAllocatorDefault,
            memoryBlock: nil,
            blockLength: length,
            blockAllocator: kCFAllocatorDefault,
            customBlockSource: nil,
            offsetToData: 0,
            dataLength: length,
            flags: 0,
            blockBufferOut: &blockBuffer
        )
        guard status == kCMBlockBufferNoErr, let block = blockBuffer else { return nil }
        status = payload.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return kCMBlockBufferBadPointerParameterErr }
            return CMBlockBufferReplaceDataBytes(with: base, blockBuffer: block, offsetIntoDestination: 0, dataLength: length)
        }
        guard status == kCMBlockBufferNoErr else { return nil }

        var packetDesc = AudioStreamPacketDescription(
            mStartOffset: 0,
            mVariableFramesInPacket: 0,
            mDataByteSize: UInt32(length)
        )
        var sampleBuffer: CMSampleBuffer?
        status = CMAudioSampleBufferCreateReadyWithPacketDescriptions(
            allocator: kCFAllocatorDefault,
            dataBuffer: block,
            formatDescription: format,
            sampleCount: 1,
            presentationTimeStamp: pts,
            packetDescriptions: &packetDesc,
            sampleBufferOut: &sampleBuffer
        )
        guard status == noErr, let sampleBuffer else { return nil }
        _ = duration
        return sampleBuffer
    }

    private func buildDiagnostics() -> MediaDiagnostics {
        let now = CFAbsoluteTimeGetCurrent()
        let elapsed = now - fpsWindowStart
        var diag = MediaDiagnostics()
        diag.container = containerName
        diag.videoCodec = videoCodecName
        diag.width = videoWidth
        diag.height = videoHeight
        if elapsed >= 0.5 {
            let computed = Double(decodedFrameCounter) / elapsed
            lastComputedFps = computed
            decodedFrameCounter = 0
            fpsWindowStart = now
        }
        diag.packetFps = lastComputedFps
        diag.sampleRateHz = sampleRateHz
        diag.channels = channels
        diag.droppedFrames = droppedFrames
        diag.receivedBytes = receivedBytes
        if let syncUs = currentSyncPtsUs() {
            diag.bufferedMs = currentBufferedAheadMs(syncUs: syncUs)
        } else if !audioOnly && (pendingVideoCount > 1 || decodedReorder.count > 1) {
            diag.bufferedMs = totalVideoBufferedMs
        } else if audioOnly && pendingAudioHead + 1 < pendingAudio.count {
            diag.bufferedMs = pendingAudioDurationMs
        }
        diag.playbackRate = startedClock ? currentRate : 0.0
        diag.audioOnlySource = !hasAudioTrack ? false : (videoCodecName == nil)
        return diag
    }
}
