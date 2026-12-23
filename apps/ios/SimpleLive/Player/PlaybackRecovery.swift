import Foundation

public enum PlaybackPhase: String, Sendable {
    case idle
    case preparing
    case playing
    case buffering
    case paused
    case recovering
    case suspended
    case failed
}

public enum FailureStage: String, Sendable {
    case open
    case read
    case demux
    case videoOutput
    case audioOutput
    case watchdog
    case output
    case endOfInput
}

public enum FailureReason: String, Sendable {
    case network
    case timeout
    case expired
    case forbidden
    case rateLimited
    case notFound
    case unsupported
    case malformed
    case frozen
    case decoding
    case noAudio
    case endOfInput
    case cancelled
}

public struct PlaybackIssue: Equatable, Sendable {
    public let stage: FailureStage
    public let reason: FailureReason
    public let detail: String?

    public init(stage: FailureStage, reason: FailureReason, detail: String? = nil) {
        self.stage = stage
        self.reason = reason
        self.detail = detail
    }

    public var isFatalAccess: Bool {
        switch reason {
        case .forbidden, .rateLimited, .notFound: return true
        default: return false
        }
    }

    public var userMessage: String {
        switch reason {
        case .expired: return "播放地址已过期"
        case .forbidden: return "站点拒绝访问该线路"
        case .rateLimited: return "请求过于频繁，请稍后再试"
        case .notFound: return "直播间不存在或已下播"
        case .unsupported: return "当前线路编码或格式不受支持"
        case .malformed: return "直播流数据格式异常"
        case .timeout: return "连接或缓冲超时"
        case .frozen: return "画面停止更新"
        case .decoding: return "视频解码异常"
        case .noAudio: return "当前线路没有可用音频"
        case .network, .endOfInput: return "网络连接中断"
        case .cancelled: return "播放已取消"
        }
    }
}

public enum RecoveryAction: Equatable, Sendable {
    case retrySameSource(delayMs: Int64, message: String)
    case switchSource(nextIndex: Int, delayMs: Int64, message: String)
    case lowerQuality(message: String)
    case refreshExpired
    case fail(PlaybackIssue)
}

public struct PlaybackRecoveryStats: Equatable, Sendable {
    public var automaticRetries: Int = 0
    public var sourceFallbacks: Int = 0
    public var qualityFallbacks: Int = 0
    public var lastFailure: PlaybackIssue? = nil
    public var lastFailureSession: UInt64 = 0
    public var lastFailureAttempt: Int = 0
}

public final class PlaybackRecoveryPlanner {
    public static let maxRetriesPerSource = 2
    public static let maxTotalRetries = 6

    public private(set) var session: UInt64 = 0
    public private(set) var attempt: Int = 0
    public private(set) var sourceIndex: Int = 0
    public private(set) var sourceCount: Int = 1
    public private(set) var stats = PlaybackRecoveryStats()

    private var retriesOnCurrentSource = 0
    private var triedSources = Set<Int>()
    private var expiredRefreshed = false

    public init() {}

    public func beginSession(sourceIndex: Int, sourceCount: Int, sameRoom: Bool) {
        if !sameRoom {
            session &+= 1
            stats = PlaybackRecoveryStats()
            expiredRefreshed = false
            triedSources.removeAll()
        }
        self.sourceIndex = max(0, min(sourceIndex, max(0, sourceCount - 1)))
        self.sourceCount = max(1, sourceCount)
        self.retriesOnCurrentSource = 0
        self.triedSources.insert(self.sourceIndex)
        self.attempt += 1
    }

    public func selectSource(_ index: Int) {
        guard (0..<sourceCount).contains(index) else { return }
        sourceIndex = index
        retriesOnCurrentSource = 0
        triedSources.insert(index)
        attempt += 1
    }

    public func markStable() {
        retriesOnCurrentSource = 0
    }

    public func nextAttempt() {
        attempt += 1
    }

    public func planRecovery(for issue: PlaybackIssue, hasLowerQuality: Bool) -> RecoveryAction {
        stats.lastFailure = issue
        stats.lastFailureSession = session
        stats.lastFailureAttempt = attempt

        if issue.reason == .cancelled {
            return .fail(issue)
        }

        if issue.reason == .expired {
            if !expiredRefreshed {
                expiredRefreshed = true
                return .refreshExpired
            }
            return .fail(issue)
        }

        if issue.isFatalAccess {
            return .fail(issue)
        }

        // For unsupported/decoding/malformed formats, skip immediately to another source
        let skipRetries = issue.reason == .unsupported || issue.reason == .decoding || issue.reason == .noAudio

        if !skipRetries && retriesOnCurrentSource < Self.maxRetriesPerSource && stats.automaticRetries < Self.maxTotalRetries {
            retriesOnCurrentSource += 1
            stats.automaticRetries += 1
            let delay = backoffMs(attempt: retriesOnCurrentSource)
            return .retrySameSource(delayMs: delay, message: "正在重连")
        }

        if let next = nextUntriedSource() {
            sourceIndex = next
            retriesOnCurrentSource = 0
            triedSources.insert(next)
            stats.sourceFallbacks += 1
            let delay: Int64 = skipRetries ? 100 : 350
            return .switchSource(nextIndex: next, delayMs: delay, message: "正在切换线路")
        }

        if hasLowerQuality && stats.qualityFallbacks < 3 {
            stats.qualityFallbacks += 1
            triedSources.removeAll()
            retriesOnCurrentSource = 0
            return .lowerQuality(message: "当前画质不兼容，正在尝试较低画质")
        }

        return .fail(issue)
    }

    private func nextUntriedSource() -> Int? {
        guard sourceCount > 1 else { return nil }
        for step in 1..<sourceCount {
            let candidate = (sourceIndex + step) % sourceCount
            if !triedSources.contains(candidate) {
                return candidate
            }
        }
        return nil
    }

    public func backoffMs(attempt: Int) -> Int64 {
        switch attempt {
        case ...1: return 400
        case 2: return 900
        case 3: return 1800
        default: return 3000
        }
    }
}

public struct MediaDiagnostics: Equatable, Sendable {
    public var container: String? = nil
    public var videoCodec: String? = nil
    public var width: Int? = nil
    public var height: Int? = nil
    public var packetFps: Double? = nil
    public var sampleRateHz: Int? = nil
    public var channels: Int? = nil
    public var firstFrameMs: Int64? = nil
    public var droppedFrames: Int = 0
    public var receivedBytes: Int64 = 0
    public var bufferedMs: Int64? = nil
    public var playbackRate: Float? = nil
    public var audioOnlySource: Bool = false

    public init() {}

    public var aspect: CGFloat {
        guard let w = width, let h = height, w > 0, h > 0 else { return 16.0 / 9.0 }
        let ratio = CGFloat(w) / CGFloat(h)
        return min(max(ratio, 0.2), 5.0)
    }

    public func overlayText(attempt: Int, audioOnly: Bool, recovery: PlaybackRecoveryStats) -> String {
        var lines: [String] = []
        var row1 = "尝试 \(attempt)"
        if let container { row1 += " · \(container)" }
        if audioOnly { row1 += " · 仅音频" }
        lines.append(row1)

        var row2Parts: [String] = []
        if let videoCodec { row2Parts.append(videoCodec) }
        if let w = width, let h = height { row2Parts.append("\(w)×\(h)") }
        if let fps = packetFps, fps > 0 { row2Parts.append(String(format: "%.0f FPS", fps)) }
        if !row2Parts.isEmpty { lines.append(row2Parts.joined(separator: " · ")) }

        var row3Parts: [String] = []
        if let sr = sampleRateHz { row3Parts.append("\(sr) Hz") }
        if let ch = channels { row3Parts.append("\(ch) ch") }
        if let ff = firstFrameMs { row3Parts.append("首帧 \(ff)ms") }
        if let bufferedMs { row3Parts.append("缓冲 \(bufferedMs)ms") }
        if let playbackRate { row3Parts.append(String(format: "%.2f×", playbackRate)) }
        if droppedFrames > 0 { row3Parts.append("丢帧 \(droppedFrames)") }
        if !row3Parts.isEmpty { lines.append(row3Parts.joined(separator: " · ")) }

        lines.append("接收 \(receivedBytes / 1024) KiB · 重试 \(recovery.automaticRetries) · 换线 \(recovery.sourceFallbacks) · 降档 \(recovery.qualityFallbacks)")
        return lines.joined(separator: "\n")
    }
}
