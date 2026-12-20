import Foundation

/// 属于一个房间页面。媒体尝试可以替换，截止时间不随播放器或系统日期改变。
struct RoomControls {
    typealias Instant = ContinuousClock.Instant
    enum Release { case restart, background, stop }
    enum Tick: Equatable {
        case inactive
        case wait(until: Instant)
        case stop
    }

    var levels = RoomLevels()
    var pause = RoomPause.open
    private(set) var deadline: Instant?
    private(set) var minutesLeft: Int?

    mutating func schedule(minutes: Int?, from now: Instant) {
        guard let minutes, minutes > 0 else {
            deadline = nil
            minutesLeft = nil
            return
        }
        minutesLeft = minutes
        deadline = now.advanced(by: .seconds(minutes * 60))
    }

    mutating func release(_ reason: Release) {
        pause = .open
        if reason == .stop { self = RoomControls() }
    }

    /// 旧任务不得关闭重设后的房间。向上取整，仅在下一分钟标签变化时唤醒。
    mutating func tick(_ expected: Instant, at now: Instant) -> Tick {
        guard let deadline, expected == deadline else { return .inactive }
        guard now < deadline else {
            release(.stop)
            return .stop
        }
        let left = now.duration(to: deadline).components
        let minutes = left.seconds / 60 + (left.seconds % 60 > 0 || left.attoseconds > 0 ? 1 : 0)
        minutesLeft = Int(minutes)
        return .wait(until: deadline.advanced(by: .seconds(-(minutes - 1) * 60)))
    }
}

/// 暂停期间已释放音视频，原房间可保留票据。只有 pending 能在前台消费一次恢复请求。
enum RoomPause: Hashable {
    case open, paused, interrupted, held, pending
    enum Event: Hashable { case pause, play, beganPlaying, beganSilent, allow, deny }

    // 未列出的事件保持原状。中断期间的用户暂停和耳机断开都可撤销恢复意图。
    private static let transitions: [RoomPause: [Event: RoomPause]] = [
        .open: [.pause: .paused, .beganPlaying: .interrupted, .beganSilent: .held],
        .paused: [.play: .pending, .beganPlaying: .held, .beganSilent: .held],
        .interrupted: [.pause: .held, .allow: .pending, .deny: .paused],
        .held: [.allow: .paused, .deny: .paused],
        .pending: [.pause: .paused, .beganPlaying: .held, .beganSilent: .held, .deny: .paused],
    ]

    mutating func receive(_ event: Event) {
        self = Self.transitions[self]?[event] ?? self
    }

    mutating func takeResume(active: Bool) -> Bool {
        guard active, self == .pending else { return false }
        self = .open
        return true
    }
}

/// HLS 样例在画中画切换期间保留原播放项。还原窗口时 didStop 可能早于场景回前台。
enum HLSPicture: Hashable {
    case inline, starting, active, restoring
    enum Event: Hashable { case begin, started, failed, restore, stopped, foreground, timeout }

    private static let transitions: [HLSPicture: [Event: HLSPicture]] = [
        .inline: [.begin: .starting, .started: .active],
        .starting: [.started: .active, .failed: .inline, .stopped: .inline, .timeout: .inline],
        .active: [.restore: .restoring, .stopped: .inline],
        .restoring: [.foreground: .inline, .timeout: .inline],
    ]

    func next(_ event: Event) -> Self { Self.transitions[self]?[event] ?? self }

    var needsDeadline: Bool { self == .starting || self == .restoring }

    func retainsPlayback(background: Bool, audio: Bool) -> Bool {
        !background || audio || self != .inline
    }
}

/// 状态跟随媒体尝试。服务重置可以没有先前的丢失通知，两者都撤销恢复意图。
struct MediaLifecycle {
    private(set) var available = true
    private(set) var interruption = RoomPause.open
    var picture = HLSPicture.inline

    mutating func mediaServices(restored: Bool) {
        self = MediaLifecycle()
        available = restored
    }

    mutating func begin(reportedPlaying: Bool, playerPlaying: Bool) {
        guard available, interruption == .open else { return }
        // 控件暂停和 KVO 转发之间可能相差一轮主线程调度。任一读数已暂停时保守处理。
        interruption.receive(reportedPlaying && playerPlaying ? .beganPlaying : .beganSilent)
    }

    mutating func keepPaused() {
        if interruption != .open { interruption.receive(.pause) }
    }

    mutating func end(allowed: Bool, background: Bool, audio: Bool) -> Bool {
        interruption.receive(allowed ? .allow : .deny)
        let active = picture.retainsPlayback(background: background, audio: audio)
        let resume = interruption.takeResume(active: available && active)
        interruption = .open
        return resume
    }
}

/// 亮度控制视频的局部遮光，音量仅衰减当前音频渲染器。都不写设备设置。
struct RoomLevels: Equatable {
    enum Side { case brightness, volume }
    private(set) var brightness = 1.0
    private(set) var volume = 1.0

    func value(_ side: Side) -> Double { side == .brightness ? brightness : volume }

    mutating func set(_ side: Side, value: Double) {
        switch side {
        case .brightness: brightness = min(1, max(0.2, value))
        case .volume: volume = min(1, max(0, value))
        }
    }

    /// 坐标相对于去除系统边缘和操作栏的手势区。按起点选择一侧，横移不跳到另一侧。
    func drag(x: Double, width: Double, height: Double, dx: Double, dy: Double)
        -> (side: Side, levels: RoomLevels)? {
        guard width >= 120, height >= 60, x >= 0, x <= width,
              abs(dy) >= 12, abs(dy) > abs(dx) * 1.5 else { return nil }
        let side: Side
        if x < width * 0.4 { side = .brightness }
        else if x > width * 0.6 { side = .volume }
        else { return nil }
        var result = self
        result.set(side, value: value(side) - dy / max(120, height * 0.65))
        return (side, result)
    }
}
