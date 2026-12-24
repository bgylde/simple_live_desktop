import Foundation
import Network
import Observation
import UIKit

@MainActor
@Observable
public final class LivePlayerController {
    public let engine = SampleBufferEngine()
    public let audioSession = AudioSessionManager()
    public let pipManager = PictureInPictureManager()

    public private(set) var phase: PlaybackPhase = .idle
    public private(set) var statusMessage: String = ""
    public private(set) var diagnostics = MediaDiagnostics()
    public private(set) var recoveryStats = PlaybackRecoveryStats()
    public private(set) var measuredAspect: CGFloat?
    public var videoAspect: CGFloat { measuredAspect ?? 16.0 / 9.0 }

    private func updateAspect(_ diag: MediaDiagnostics) {
        // 切线和重试期间保留上一次有效尺寸，不将布局占位比例当作横屏信号。
        guard let w = diag.width, let h = diag.height, w > 0, h > 0 else { return }
        if measuredAspect != diag.aspect { measuredAspect = diag.aspect }
    }
    public private(set) var isAudioOnly: Bool = false
    public private(set) var sourceIndex: Int = 0
    public private(set) var attempt: Int = 0

    public var onRequestLowerQuality: (() -> Bool)?
    public var onRequestRefreshExpired: (() -> Void)?
    public var onPlayingFirstTime: (() -> Void)?
    public var onStateChanged: ((PlaybackPhase, MediaDiagnostics, PlaybackRecoveryStats) -> Void)?

    private final class CancelFlag: @unchecked Sendable {
        private let lock = NSLock()
        private var cancelled = false

        var isCancelled: Bool {
            lock.lock()
            let v = cancelled
            lock.unlock()
            return v
        }

        func cancel() {
            lock.lock()
            cancelled = true
            lock.unlock()
        }
    }

    private let planner = PlaybackRecoveryPlanner()
    private let streamQueue = DispatchQueue(label: "com.simplelive.stream.read", qos: .userInitiated)
    private var activeTicket: PlaybackTicket?
    private var activeSourceCount = 1
    private var currentReader: StreamReader?
    private var currentDemuxer: StreamDemuxer?
    private var activeCancelFlag: CancelFlag?
    private var watchdogTask: Task<Void, Never>?
    private var retryTask: Task<Void, Never>?
    private var pathMonitor: NWPathMonitor?
    private var networkAvailable = true
    private var waitingForNetwork = false
    private var bufferProfile: BufferProfile = .balanced
    private var demoFilename: String?
    private var pausedByUser = false
    private var backgrounded = false
    private var closed = false
    private var firstFrameNotified = false
    private var nowPlayingTitle = "Simple Live"
    private var nowPlayingArtist = ""

    public init() {
        engine.onFirstFrame = { [weak self] diag in
            Task { @MainActor in
                guard let self, !self.closed else { return }
                self.diagnostics = diag
                self.updateAspect(diag)
                self.phase = .playing
                self.statusMessage = ""
                self.pipManager.updatePlaying(true)
                self.audioSession.updateNowPlaying(title: self.nowPlayingTitle, artist: self.nowPlayingArtist, isPlaying: true)
                self.notifyState()
                if !self.firstFrameNotified {
                    self.firstFrameNotified = true
                    self.onPlayingFirstTime?()
                }
            }
        }
        engine.onBuffering = { [weak self] buffering in
            Task { @MainActor in
                guard let self, !self.closed, !self.pausedByUser else { return }
                if buffering {
                    if self.phase == .playing {
                        self.phase = .buffering
                        self.statusMessage = "正在缓冲"
                        self.notifyState()
                    }
                } else {
                    if self.phase == .buffering {
                        self.phase = .playing
                        self.statusMessage = ""
                        self.notifyState()
                    }
                }
            }
        }
        engine.onFailure = { [weak self] issue in
            Task { @MainActor in
                self?.handleFailure(issue)
            }
        }
        audioSession.onInterruptionPause = { [weak self] in
            self?.pause()
        }
        audioSession.onInterruptionResume = { [weak self] in
            self?.resume()
        }
        audioSession.onRemotePlay = { [weak self] in
            self?.resume()
        }
        audioSession.onRemotePause = { [weak self] in
            self?.pause()
        }
        pipManager.onSetPlaying = { [weak self] shouldPlay in
            if shouldPlay { self?.resume() } else { self?.pause() }
        }
        pipManager.attach(to: engine.displayLayer)
        startNetworkMonitor()
    }

    public func configureMetadata(title: String, artist: String) {
        nowPlayingTitle = title
        nowPlayingArtist = artist
        if phase == .playing {
            audioSession.updateNowPlaying(title: title, artist: artist, isPlaying: true)
        }
    }

    public func play(
        ticket: PlaybackTicket,
        sourceIndex: Int,
        sourceCount: Int,
        sameRoom: Bool,
        bufferProfile: BufferProfile
    ) {
        guard !closed else { return }
        stopActiveStream()
        self.activeTicket = ticket
        self.activeSourceCount = max(1, sourceCount)
        self.demoFilename = nil
        self.bufferProfile = bufferProfile
        self.pausedByUser = false
        self.firstFrameNotified = sameRoom ? firstFrameNotified : false
        planner.beginSession(sourceIndex: sourceIndex, sourceCount: sourceCount, sameRoom: sameRoom)
        syncStats()
        startCurrentAttempt()
    }

    public func playDemo(filename: String, bufferProfile: BufferProfile) {
        #if SIMPLE_LIVE_DEBUG_DEMO
        guard !closed else { return }
        stopActiveStream()
        self.activeTicket = nil
        self.demoFilename = filename
        self.bufferProfile = bufferProfile
        self.pausedByUser = false
        planner.beginSession(sourceIndex: 0, sourceCount: 1, sameRoom: false)
        syncStats()
        startCurrentAttempt()
        #endif
    }

    public func pause() {
        guard !closed else { return }
        pausedByUser = true
        retryTask?.cancel()
        retryTask = nil
        engine.setPaused(true)
        pipManager.updatePlaying(false)
        audioSession.updateNowPlaying(title: nowPlayingTitle, artist: nowPlayingArtist, isPlaying: false)
        phase = .paused
        statusMessage = "已暂停"
        notifyState()
    }

    public func resume() {
        guard !closed else { return }
        pausedByUser = false
        engine.setPaused(false)
        if activeCancelFlag == nil && (activeTicket != nil || demoFilename != nil) {
            startCurrentAttempt()
        } else {
            phase = .playing
            statusMessage = ""
            pipManager.updatePlaying(true)
            audioSession.updateNowPlaying(title: nowPlayingTitle, artist: nowPlayingArtist, isPlaying: true)
            notifyState()
        }
    }

    public func setAudioOnly(_ enabled: Bool) {
        guard !closed else { return }
        isAudioOnly = enabled
        engine.setAudioOnly(enabled)
        notifyState()
    }

    public func handleBackground(keepListening: Bool) {
        guard !closed else { return }
        backgrounded = true
        if keepListening || pipManager.isActive {
            if !pipManager.isActive {
                isAudioOnly = true
                engine.setAudioOnly(true)
            }
        } else {
            stopActiveStream()
            phase = .suspended
            statusMessage = ""
            notifyState()
        }
    }

    public func handleForeground() {
        guard !closed else { return }
        backgrounded = false
        if isAudioOnly && !pipManager.isActive {
            isAudioOnly = false
            engine.setAudioOnly(false)
        }
        if phase == .suspended && !pausedByUser && (activeTicket != nil || demoFilename != nil) {
            startCurrentAttempt()
        }
    }

    public func stop() {
        stopActiveStream()
        activeTicket = nil
        demoFilename = nil
        phase = .idle
        statusMessage = ""
        notifyState()
    }

    public func close() {
        guard !closed else { return }
        closed = true
        pathMonitor?.cancel()
        pathMonitor = nil
        stopActiveStream()
        activeTicket = nil
        demoFilename = nil
        pipManager.detach()
        audioSession.deactivate()
    }

    private func stopActiveStream() {
        watchdogTask?.cancel()
        watchdogTask = nil
        retryTask?.cancel()
        retryTask = nil
        currentReader?.cancel()
        currentReader = nil
        currentDemuxer?.cancel()
        currentDemuxer = nil
        activeCancelFlag?.cancel()
        activeCancelFlag = nil
        waitingForNetwork = false
        engine.flushAndReset()
    }

    private func startCurrentAttempt() {
        guard !closed, !pausedByUser else { return }
        stopActiveStream()
        phase = .preparing
        statusMessage = "正在连接"
        syncStats()
        notifyState()

        if let demo = demoFilename {
            startDemoStream(filename: demo)
            return
        }
        guard let ticket = activeTicket else { return }
        let idx = Int32(planner.sourceIndex)
        let reader: StreamReader
        do {
            reader = try ticket.reader(index: idx)
        } catch let error as LiveError {
            handleFailure(Self.mapLiveError(error, stage: .open, detail: nil))
            return
        } catch {
            handleFailure(PlaybackIssue(stage: .open, reason: .network))
            return
        }

        currentReader = reader
        let cancelFlag = CancelFlag()
        activeCancelFlag = cancelFlag
        let profile = bufferProfile
        let audioOnlyFlag = isAudioOnly
        let attemptNumber = planner.attempt
        audioSession.activate()
        let audioSessionRef = audioSession
        let engineRef = engine

        streamQueue.async { [weak self] in
            do {
                _ = audioSessionRef.activateOnSessionQueueSync()
                if cancelFlag.isCancelled { return }
                let container = try reader.open()
                let demuxer: StreamDemuxer
                switch container {
                case "flv": demuxer = FlvStreamDemuxer()
                case "mpegts": demuxer = MpegTsDemuxer()
                case "fmp4": demuxer = FragmentedMp4Demuxer()
                default:
                    Task { @MainActor [weak self] in
                        self?.handleFailureIfCurrent(attemptNumber, PlaybackIssue(stage: .open, reason: .unsupported, detail: container))
                    }
                    return
                }
                var configured = false
                let sem = DispatchSemaphore(value: 0)
                Task { @MainActor [weak self] in
                    defer { sem.signal() }
                    guard let self, self.planner.attempt == attemptNumber, !self.closed, !cancelFlag.isCancelled else {
                        demuxer.cancel()
                        return
                    }
                    self.currentDemuxer = demuxer
                    self.engine.configure(container: container.uppercased(), bufferProfile: profile, audioOnly: audioOnlyFlag)
                    configured = true
                }
                _ = sem.wait(timeout: .now() + 2.0)
                guard configured, !cancelFlag.isCancelled else {
                    demuxer.cancel()
                    return
                }

                while !cancelFlag.isCancelled {
                    let chunk = try reader.read(maxBytes: 64 * 1024)
                    if cancelFlag.isCancelled { return }
                    if chunk.isEmpty {
                        let tail = try demuxer.finish()
                        if !tail.isEmpty {
                            engineRef.handle(tail)
                        }
                        Task { @MainActor [weak self] in
                            self?.handleFailureIfCurrent(attemptNumber, PlaybackIssue(stage: .endOfInput, reason: .endOfInput))
                        }
                        return
                    }
                    engineRef.addReceivedBytes(Int64(chunk.count))
                    let events = try demuxer.push(chunk)
                    if !events.isEmpty {
                        engineRef.handle(events)
                        engineRef.waitForBufferCapacitySync(isCancelled: { cancelFlag.isCancelled })
                    }
                }
            } catch let error as LiveError {
                if error == .Cancelled || cancelFlag.isCancelled { return }
                let detail = reader.failureDetail()
                Task { @MainActor [weak self] in
                    self?.handleFailureIfCurrent(attemptNumber, Self.mapLiveError(error, stage: .read, detail: detail))
                }
            } catch let error as DemuxError {
                switch error {
                case .cancelled: return
                case .unsupported(let detail):
                    Task { @MainActor [weak self] in
                        self?.handleFailureIfCurrent(attemptNumber, PlaybackIssue(stage: .demux, reason: .unsupported, detail: detail))
                    }
                case .malformed(let detail):
                    Task { @MainActor [weak self] in
                        self?.handleFailureIfCurrent(attemptNumber, PlaybackIssue(stage: .demux, reason: .malformed, detail: detail))
                    }
                }
            } catch {
                if cancelFlag.isCancelled { return }
                Task { @MainActor [weak self] in
                    self?.handleFailureIfCurrent(attemptNumber, PlaybackIssue(stage: .read, reason: .network))
                }
            }
        }

        startWatchdog(attemptNumber: attemptNumber)
    }

    private func startDemoStream(filename: String) {
        #if SIMPLE_LIVE_DEBUG_DEMO
        let attemptNumber = planner.attempt
        let profile = bufferProfile
        let audioOnlyFlag = isAudioOnly
        let url = Bundle.main.url(forResource: (filename as NSString).deletingPathExtension,
                                  withExtension: (filename as NSString).pathExtension,
                                  subdirectory: "demo")
        guard let url, let data = try? Data(contentsOf: url) else {
            handleFailure(PlaybackIssue(stage: .open, reason: .notFound, detail: "demo_missing"))
            return
        }
        let isTs = filename.hasSuffix(".ts")
        let demuxer: StreamDemuxer = isTs ? MpegTsDemuxer() : FlvStreamDemuxer()
        currentDemuxer = demuxer
        let cancelFlag = CancelFlag()
        activeCancelFlag = cancelFlag
        audioSession.activate()
        let audioSessionRef = audioSession
        let engineRef = engine

        streamQueue.async {
            _ = audioSessionRef.activateOnSessionQueueSync()
            if cancelFlag.isCancelled { return }
            engineRef.configure(container: isTs ? "MPEGTS" : "FLV", bufferProfile: profile, audioOnly: audioOnlyFlag)

            var offset = 0
            let chunkSize = 16 * 1024
            while !cancelFlag.isCancelled && offset < data.count {
                let end = min(offset + chunkSize, data.count)
                let slice = data.subdata(in: offset..<end)
                offset = end
                do {
                    engineRef.addReceivedBytes(Int64(slice.count))
                    let events = try demuxer.push(slice)
                    if !events.isEmpty {
                        engineRef.handle(events)
                        engineRef.waitForBufferCapacitySync(isCancelled: { cancelFlag.isCancelled })
                    }
                    Thread.sleep(forTimeInterval: 0.04)
                } catch {
                    return
                }
            }
            if !cancelFlag.isCancelled {
                _ = try? demuxer.finish()
            }
        }
        startWatchdog(attemptNumber: attemptNumber)
        #endif
    }

    private func startWatchdog(attemptNumber: Int) {
        watchdogTask?.cancel()
        watchdogTask = Task { [weak self] in
            let started = CFAbsoluteTimeGetCurrent()
            var lastStableMarked = false
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 1_000_000_000)
                guard let self, !self.closed, self.planner.attempt == attemptNumber, !self.pausedByUser else { return }
                let health = await self.engine.snapshotHealth()
                if self.diagnostics != health.diagnostics {
                    self.diagnostics = health.diagnostics
                }
                self.updateAspect(health.diagnostics)

                let elapsed = CFAbsoluteTimeGetCurrent() - started
                if !health.hasFirstFrame {
                    if elapsed >= 15.0 {
                        self.handleFailure(PlaybackIssue(stage: .watchdog, reason: .timeout))
                        return
                    }
                    continue
                }

                if self.phase == .playing && !lastStableMarked && elapsed >= 10.0 {
                    self.planner.markStable()
                    lastStableMarked = true
                }

                if self.isAudioOnly {
                    if health.hasAudio && health.secondsSinceAudio > 12.0 {
                        self.handleFailure(PlaybackIssue(stage: .watchdog, reason: .frozen, detail: "audio_stall"))
                        return
                    }
                } else {
                    if health.secondsSinceVideo > 12.0 {
                        self.handleFailure(PlaybackIssue(stage: .watchdog, reason: .frozen, detail: "video_stall"))
                        return
                    } else if health.secondsSinceVideo > 2.0 && self.phase == .playing {
                        self.phase = .buffering
                        self.statusMessage = "正在缓冲"
                        self.notifyState()
                    } else if health.secondsSinceVideo <= 1.0 && self.phase == .buffering {
                        self.phase = .playing
                        self.statusMessage = ""
                        self.notifyState()
                    }
                }
            }
        }
    }

    private func handleFailureIfCurrent(_ attemptNumber: Int, _ issue: PlaybackIssue) {
        guard planner.attempt == attemptNumber else { return }
        handleFailure(issue)
    }

    private func handleFailure(_ issue: PlaybackIssue) {
        guard !closed, !pausedByUser else { return }
        stopActiveStream()

        if !networkAvailable && issue.reason == .network {
            waitingForNetwork = true
            phase = .recovering
            statusMessage = "等待网络恢复"
            syncStats()
            notifyState()
            return
        }

        let hasLower = onRequestLowerQuality != nil
        let action = planner.planRecovery(for: issue, hasLowerQuality: hasLower)
        syncStats()

        switch action {
        case .retrySameSource(let delayMs, let message):
            phase = .recovering
            statusMessage = message
            notifyState()
            scheduleRetry(delayMs: delayMs)

        case .switchSource(_, let delayMs, let message):
            phase = .recovering
            statusMessage = message
            notifyState()
            scheduleRetry(delayMs: delayMs)

        case .lowerQuality(let message):
            phase = .recovering
            statusMessage = message
            notifyState()
            if onRequestLowerQuality?() != true {
                phase = .failed
                statusMessage = issue.userMessage
                notifyState()
            }

        case .refreshExpired:
            phase = .recovering
            statusMessage = "正在刷新播放地址"
            notifyState()
            onRequestRefreshExpired?()

        case .fail(let finalIssue):
            phase = .failed
            statusMessage = finalIssue.userMessage
            pipManager.updatePlaying(false)
            audioSession.updateNowPlaying(title: nowPlayingTitle, artist: nowPlayingArtist, isPlaying: false)
            notifyState()
        }
    }

    private func scheduleRetry(delayMs: Int64) {
        retryTask?.cancel()
        retryTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(max(50, delayMs)) * 1_000_000)
            guard let self, !Task.isCancelled, !self.closed, !self.pausedByUser else { return }
            self.planner.nextAttempt()
            self.startCurrentAttempt()
        }
    }

    private func startNetworkMonitor() {
        let monitor = NWPathMonitor()
        monitor.pathUpdateHandler = { [weak self] path in
            let available = path.status == .satisfied
            Task { @MainActor in
                guard let self else { return }
                self.networkAvailable = available
                if available && self.waitingForNetwork && !self.pausedByUser && !self.closed {
                    self.waitingForNetwork = false
                    self.planner.nextAttempt()
                    self.startCurrentAttempt()
                }
            }
        }
        monitor.start(queue: DispatchQueue(label: "com.simplelive.network"))
        pathMonitor = monitor
    }

    private func syncStats() {
        sourceIndex = planner.sourceIndex
        attempt = planner.attempt
        recoveryStats = planner.stats
    }

    private func notifyState() {
        onStateChanged?(phase, diagnostics, recoveryStats)
    }

    private static func mapLiveError(_ error: LiveError, stage: FailureStage, detail: String?) -> PlaybackIssue {
        switch error {
        case .Cancelled: return PlaybackIssue(stage: stage, reason: .cancelled, detail: detail)
        case .Expired: return PlaybackIssue(stage: stage, reason: .expired, detail: detail)
        case .Forbidden: return PlaybackIssue(stage: stage, reason: .forbidden, detail: detail)
        case .RateLimited: return PlaybackIssue(stage: stage, reason: .rateLimited, detail: detail)
        case .NotFound, .Offline: return PlaybackIssue(stage: stage, reason: .notFound, detail: detail)
        case .Unsupported: return PlaybackIssue(stage: stage, reason: .unsupported, detail: detail)
        case .Timeout: return PlaybackIssue(stage: stage, reason: .timeout, detail: detail)
        case .Malformed: return PlaybackIssue(stage: stage, reason: .malformed, detail: detail)
        default: return PlaybackIssue(stage: stage, reason: .network, detail: detail)
        }
    }
}
