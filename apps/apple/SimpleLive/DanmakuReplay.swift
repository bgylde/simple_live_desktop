import Foundation

/// 与 Android 回放使用同一序号与毫秒时间表。-1 为压力序列，0 为真正空闲。
struct ReplaySchedule: Equatable {
    var rate = 20
    var seconds = 12

    var end: Int64? {
        if rate < 0 { return 12_000 }
        return seconds > 0 ? Int64(seconds) * 1000 : nil
    }

    /// 计入该毫秒开始的消息，无需在主线程逐条排队。
    func due(_ elapsed: Int64) -> Int64 {
        guard elapsed >= 0 else { return 0 }
        if rate < 0 {
            if elapsed < 2000 { return 0 }
            if elapsed < 7000 { return (elapsed - 2000) / 50 + 1 }
            if elapsed < 8000 { return 100 + elapsed - 7000 + 1 }
            return min(1120, 1100 + (elapsed - 8000) / 200 + 1)
        }
        guard rate > 0 else { return 0 }
        let limit = end.map { $0 - 1 } ?? elapsed
        return min(limit, elapsed) * Int64(rate) / 1000 + 1
    }

    func at(_ index: Int64) -> Int64? {
        if rate < 0 {
            if index < 100 { return 2000 + 50 * index }
            if index < 1100 { return 7000 + index - 100 }
            if index < 1120 { return 8000 + 200 * (index - 1100) }
            return nil
        }
        guard rate > 0 else { return nil }
        let ms = (1000 * index + Int64(rate) - 1) / Int64(rate)
        if let end, ms >= end { return nil }
        return ms
    }
}

/// 只保存尚未生成的序号区间。等待期间不分配字符串，交给 Rust 的唯一在途批次至多 64 条。
struct ReplayCursor {
    var next: Int64 = 0
    private(set) var expired: Int64 = 0
    private(set) var overflow: Int64 = 0
    private(set) var pending: Int64 = 0

    mutating func take(_ schedule: ReplaySchedule, at elapsed: Int64) -> Range<Int64> {
        let due = schedule.due(elapsed)
        let missed = max(0, schedule.due(elapsed - 2001) - next)
        next += missed
        expired += missed
        let excess = max(0, due - next - 500)
        next += excess
        overflow += excess
        let first = next
        next = min(next + 64, due)
        pending = due - next
        return first..<next
    }
}

/// 输入按经过的真实秒数产生。只有运动时钟随倍速变化，两者在暂停时均冻结。
struct ReplayClock {
    private var anchor: Double
    private var elapsed = 0.0
    private var distance = 0.0
    private(set) var speed: Double

    init(now: Double, speed: Double) {
        anchor = now
        self.speed = speed
    }

    private func runningTime(at timestamp: Double) -> Double {
        speed > 0 ? max(0, timestamp - anchor) : 0
    }

    mutating func setSpeed(_ value: Double, at now: Double) {
        let delta = runningTime(at: now)
        elapsed += delta
        distance += delta * speed
        anchor = now
        speed = value
    }

    /// 逐帧插值保留不足一毫秒的位移。只有消息调度和跨语言布局需要整数毫秒。
    func motionMs(at timestamp: Double) -> Double {
        (distance + runningTime(at: timestamp) * speed) * 1000
    }

    func read(_ now: Double) -> (elapsed: Int64, motion: Int64) {
        (Int64((elapsed + runningTime(at: now)) * 1000), Int64(motionMs(at: now)))
    }
}

struct ReplayStyle: Equatable {
    var schedule = ReplaySchedule()
    var live = false
    var seed: Int64 = 42
    var font = 18
    var area = 50
    var cacheKiB = 2048
    var maxVisible = 100
    var colored = true
    var draw = true
    var filter = 0
    var liveBlocked: [String] = []
    var revision = 0

    var blocked: [String] { live ? liveBlocked : (filter == 1 ? ["晚"] : []) }
    var patterns: [String] { !live && filter == 2 ? [".*"] : [] }
}

struct ReplayOptions: Equatable {
    static let defaultFPS = 60

    var style = ReplayStyle()
    var speed = 1.0
    var fps = ReplayOptions.defaultFPS
    var opacity = 0.9
    var paused = false
    var diagnostics = true
}

struct ReplayStats {
    var elapsed: Int64 = 0
    var input: Int64 = 0
    var pending: Int64 = 0
    var expired: Int64 = 0
    var overflow: Int64 = 0
    var capped: Int64 = 0
    var blocked: Int64 = 0
    var invalid: Int64 = 0
    var renderErrors: Int64 = 0
    var limited: Int64 = 0
    var skipped: Int64 = 0
    var presented: Int64 = 0
    var visible = 0
    var cacheBytes = 0
    var cacheHits = 0
    var queueMs: Int64 = 0
    var intervalMs = 0
    var frames = 0
    var idleFrames = 0
    var refreshing = false
    var status = "等待回放"
}
