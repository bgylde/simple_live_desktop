import Combine
import QuartzCore
import UIKit

@MainActor
final class ReplayMonitor: ObservableObject {
    @Published var stats = ReplayStats()
}

/// 主线程只处理增量图层和单调时钟。定时输入、固定项到期与滚动刷新互相独立。
@MainActor
final class DanmakuCanvas: UIView {
    private struct Sprite {
        let layer: CALayer
        let motion: OverlayMotion
        let start: Int64

        var scrolling: Bool { motion.fromX != motion.toX }
        var end: Int64 { start + motion.durationMs }
    }

    @MainActor
    private final class Target: NSObject {
        weak var canvas: DanmakuCanvas?
        @objc func tick(_ sender: CADisplayLink) {
            guard let canvas else { sender.invalidate(); return }
            canvas.advance(sender)
        }
    }

    private let queue = DispatchQueue(label: "org.simplelive.danmaku", qos: .userInitiated)
    private let target = Target()
    private var display: CADisplayLink?
    private var wake: DispatchWorkItem?
    private var sprites: [Sprite] = []
    private var requested: ReplayOptions?
    private var active: ReplayOptions?
    private var renderer: DanmakuRenderer?
    private var size: CGSize = .zero
    private var scale: CGFloat = 1
    private var epoch = 0
    private var inFlight = false
    private var clock = ReplayClock(now: 0, speed: 0)
    private var cursor = ReplayCursor()
    private var stats = ReplayStats()
    private var late: Int64 = 0
    private var lastFrame: CFTimeInterval?
    private var lastReport: CFTimeInterval = 0
    private weak var monitor: ReplayMonitor?

    override init(frame: CGRect) {
        super.init(frame: frame)
        target.canvas = self
        isOpaque = false
        clipsToBounds = true
        isUserInteractionEnabled = false
        accessibilityElementsHidden = true
        NotificationCenter.default.addObserver(self, selector: #selector(memoryPressure(_:)),
            name: UIApplication.didReceiveMemoryWarningNotification, object: nil)
    }

    required init?(coder: NSCoder) { return nil }

    func configure(_ value: ReplayOptions?, monitor: ReplayMonitor) {
        requested = value
        self.monitor = monitor
        reconcile()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        reconcile()
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        reconcile()
    }

    @objc private func memoryPressure(_ notification: Notification) {
        if let renderer { queue.async { renderer.trim() } }
    }

    func stop() {
        requested = nil
        clear()
    }

    private func clear() {
        epoch &+= 1
        cancelCallbacks()
        sprites.forEach { $0.layer.removeFromSuperlayer() }
        sprites.removeAll()
        renderer = nil
        active = nil
    }

    private func cancelCallbacks() {
        wake?.cancel()
        wake = nil
        display?.invalidate()
        display = nil
        lastFrame = nil
    }

    private func reconcile() {
        guard let window, let options = requested, bounds.width >= 2, bounds.height >= 1 else {
            if active != nil { clear() }
            return
        }
        let now = CACurrentMediaTime()
        let speed = options.paused ? 0 : options.speed
        if active?.style != options.style || size != bounds.size || scale != window.screen.scale {
            clear()
            size = bounds.size
            scale = window.screen.scale
            clock = ReplayClock(now: now, speed: speed)
            cursor = ReplayCursor()
            stats = ReplayStats()
            late = 0
            lastReport = 0
            if options.style.live || options.style.schedule.rate != 0 {
                renderer = DanmakuRenderer(style: options.style, size: size, scale: scale)
            }
        } else if active == options {
            return
        } else {
            cancelCallbacks()
            clock.setSpeed(speed, at: now)
        }
        active = options
        alpha = CGFloat(options.opacity)
        pump(forceReport: true)
    }

    /// 直播使用真实聊天批次，不让滞后的轨迹在主线程累积。列表投递与测量相互独立。
    func enqueue(_ items: [ChatItem]) {
        guard let options = active, options.style.live, !options.paused, let renderer,
              !items.isEmpty, items.count <= 64 else { return }
        guard !inFlight else {
            stats.overflow += Int64(items.count)
            return
        }
        let generation = epoch
        let time = clock.read(CACurrentMediaTime())
        inFlight = true
        queue.async { [weak self] in
            let result = autoreleasepool { renderer.render(items: items, motionMs: time.motion) }
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.inFlight = false
                guard self.epoch == generation, let result else { return }
                self.receive(result, start: time.motion, arrival: time.elapsed)
            }
        }
    }

    private func pump(forceReport: Bool = false) {
        wake?.cancel()
        wake = nil
        guard let options = active else { return }
        let now = CACurrentMediaTime()
        let time = clock.read(now)
        let schedule = options.style.schedule
        let fixedExpiry = position(at: Double(time.motion))
        if options.paused {
            report("已暂停", at: now, force: true)
            return
        }
        guard !inFlight else { return }
        let expired = cursor.expired
        let indices = cursor.take(schedule, at: time.elapsed)
        stats.expired += cursor.expired - expired
        stats.pending = cursor.pending + Int64(indices.count)
        stats.input = cursor.next + cursor.pending
        stats.overflow = cursor.overflow
        if !indices.isEmpty, let renderer {
            let generation = epoch
            inFlight = true
            let arrival = schedule.at(indices.lowerBound) ?? time.elapsed
            queue.async { [weak self] in
                let result = autoreleasepool { renderer.render(indices: indices, motionMs: time.motion) }
                DispatchQueue.main.async { [weak self] in
                    guard let self else { return }
                    self.inFlight = false
                    if self.epoch != generation {
                        self.pump(forceReport: true)
                    } else if let result {
                        self.receive(result, start: time.motion, arrival: arrival)
                    } else {
                        self.clear()
                        self.monitor?.stats = ReplayStats(status: "布局或批次错误")
                    }
                }
            }
            return
        }

        let next = schedule.at(cursor.next)
        var delay = next.map { max(40, $0 - time.elapsed) }
        if next == nil, let end = schedule.end, end > time.elapsed { delay = end - time.elapsed }
        if let fixedExpiry {
            let remaining = Double(fixedExpiry - time.motion) / clock.speed
            delay = min(delay ?? Int64.max, max(1, Int64(ceil(remaining))))
        }
        if let delay {
            let job = DispatchWorkItem { [weak self] in self?.pump() }
            wake = job
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(Int(delay)), execute: job)
        }
        let idle = display == nil && wake == nil
        let status = idle ? (schedule.end == nil ? "空闲" : "回放结束") : "回放中"
        report(status, at: now, force: forceReport || idle)
    }

    private func receive(_ batch: ReplayBatch, start: Int64, arrival: Int64) {
        guard let options = active else { return }
        let time = clock.read(CACurrentMediaTime())
        stats.pending = cursor.pending
        stats.queueMs = max(0, time.elapsed - arrival)
        stats.cacheBytes = batch.cacheBytes
        stats.cacheHits = batch.cacheHits
        stats.blocked = batch.frame.blocked
        stats.invalid = batch.frame.invalid
        stats.skipped += Int64(batch.skipped)
        let failed = batch.frame.added.count - batch.images.count
        stats.renderErrors += Int64(failed)
        stats.limited = batch.frame.limited - stats.skipped
        for item in batch.images {
            if stats.queueMs > 2000 || start + item.motion.durationMs <= time.motion {
                late += 1
                continue
            }
            guard sprites.count < options.style.maxVisible else {
                stats.capped += 1
                continue
            }
            let sprite = CALayer()
            sprite.contents = item.image
            sprite.contentsScale = scale
            sprite.bounds = CGRect(x: 0, y: 0, width: CGFloat(item.image.width) / scale,
                                  height: CGFloat(item.image.height) / scale)
            sprite.anchorPoint = CGPoint(x: 0, y: 0.5)
            sprites.append(Sprite(layer: sprite, motion: item.motion, start: start))
            stats.presented += 1
        }
        stats.expired = batch.frame.expired + cursor.expired + late
        pump()
    }

    /// Core Animation 复用文字位图，按共享轨迹更新位置。不在每帧测量或调用 Rust。
    private func position(at motion: Double, advance: Bool = false) -> Int64? {
        guard let active else { return nil }
        var moving = false
        var fixedExpiry: Int64?
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        let parent = layer
        sprites.removeAll { sprite in
            if motion >= Double(sprite.end) {
                sprite.layer.removeFromSuperlayer()
                return true
            }
            let fresh = sprite.layer.superlayer == nil
            if fresh { parent.addSublayer(sprite.layer) }
            if fresh || (advance && sprite.scrolling) {
                let path = sprite.motion
                let fraction = Float(max(0, motion - Double(sprite.start)) / Double(path.durationMs))
                let x = path.fromX + (path.toX - path.fromX) * fraction
                sprite.layer.position = CGPoint(x: CGFloat(x), y: CGFloat(path.centerY))
            }
            if sprite.scrolling { moving = true }
            else { fixedExpiry = min(fixedExpiry ?? sprite.end, sprite.end) }
            return false
        }
        CATransaction.commit()
        if moving && !active.paused {
            if display == nil {
                let link = CADisplayLink(target: target, selector: #selector(Target.tick(_:)))
                link.preferredFramesPerSecond = active.fps
                link.add(to: .main, forMode: .common)
                display = link
            }
            return nil
        }
        display?.invalidate()
        display = nil
        lastFrame = nil
        return fixedExpiry
    }

    private func advance(_ sender: CADisplayLink) {
        guard active != nil else { return }
        let now = CACurrentMediaTime()
        if sprites.isEmpty {
            stats.idleFrames += 1
            report(stats.status, at: now, force: true)
        }
        guard display === sender else { return }
        stats.frames += 1
        if let lastFrame { stats.intervalMs = Int(((now - lastFrame) * 1000).rounded()) }
        lastFrame = now
        // 按预计上屏时刻计算位置，主线程回调的早晚只记入诊断。
        _ = position(at: clock.motionMs(at: sender.targetTimestamp), advance: true)
        if display == nil { pump(forceReport: true) }
        else { report("回放中", at: now) }
    }

    private func report(_ status: String, at now: Double, force: Bool = false) {
        guard active?.diagnostics == true, force || now - lastReport >= 0.5 else { return }
        lastReport = now
        stats.elapsed = clock.read(now).elapsed
        stats.status = status
        stats.visible = sprites.count
        stats.refreshing = display != nil
        let snapshot = stats
        let generation = epoch
        DispatchQueue.main.async { [weak self] in
            guard let self, self.epoch == generation else { return }
            self.monitor?.stats = snapshot
        }
    }
}
