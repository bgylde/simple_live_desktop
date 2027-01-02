import CoreText
import Foundation
import Observation
import QuartzCore
import UIKit

public struct SuperChatInfo: Equatable, Sendable {
    public let messageId: String?
    public let price: Int32?
    public let priceLabel: String?
    public let displayFrom: Int64
    public let endTime: Int64?
    public let bottomColor: Int32
    public let placeholder: Bool
}

public struct ChatLine: Identifiable, Equatable, Sendable {
    public let sequence: Int64
    public let user: String
    public let text: String
    public let color: Int32
    public let receivedAtUptimeMs: Int64
    public let superChat: SuperChatInfo?
    var emotes: [ChatEmote] = []

    public var id: Int64 { sequence }
}

public struct DanmakuInkKey: Equatable, Sendable {
    public let rgb: UInt32
    public let opacity: Int
    public let drawOutline: Bool
    public let fontSize: Int
    public let fontWeight: Int
    public let scaleTenths: Int

    public init(
        rgb: UInt32,
        opacity: Int,
        drawOutline: Bool,
        fontSize: Int,
        fontWeight: Int,
        scaleTenths: Int = 20
    ) {
        self.rgb = rgb
        self.opacity = opacity
        self.drawOutline = drawOutline
        self.fontSize = fontSize
        self.fontWeight = fontWeight
        self.scaleTenths = scaleTenths
    }
}

public struct DanmakuSprite {
    private static let idLock = NSLock()
    private static var lastId: UInt64 = 0

    public static func nextId() -> UInt64 {
        idLock.lock()
        lastId &+= 1
        let value = lastId
        idLock.unlock()
        return value
    }

    public let id: UInt64
    public let text: String
    public let colorArgb: Int32
    public let fromX: CGFloat
    public let toX: CGFloat
    public let centerY: CGFloat
    public let width: CGFloat
    public let startMs: Double
    public let durationMs: Double
    var emotes: [ChatEmote] = []
    public var cachedImage: CGImage?
    public var cachedInkKey: DanmakuInkKey?

    public init(
        id: UInt64 = DanmakuSprite.nextId(),
        text: String,
        colorArgb: Int32,
        fromX: CGFloat,
        toX: CGFloat,
        centerY: CGFloat,
        width: CGFloat,
        startMs: Double,
        durationMs: Double,
        cachedImage: CGImage? = nil,
        cachedInkKey: DanmakuInkKey? = nil
    ) {
        self.id = id
        self.text = text
        self.colorArgb = colorArgb
        self.fromX = fromX
        self.toX = toX
        self.centerY = centerY
        self.width = width
        self.startMs = startMs
        self.durationMs = durationMs
        self.cachedImage = cachedImage
        self.cachedInkKey = cachedInkKey
    }
}

public enum OverlayLoadLevel: String, Sendable {
    case normal
    case balanced
    case saver

    // 节能档通过降帧率与同屏密度省电，保留描边避免出现黑色实心底框。
    public var drawOutline: Bool { true }

    public func effectiveFps(target: Int) -> Int {
        switch self {
        case .normal: return target
        case .balanced: return min(target, 60)
        case .saver: return min(target, 30)
        }
    }

    public func visibleLimit(target: Int) -> Int {
        switch self {
        case .normal: return target >= 90 ? 120 : 96
        case .balanced: return 64
        case .saver: return 36
        }
    }
}

@MainActor
@Observable
public final class DanmakuOverlayController {
    public static let maxChatHistory = 300
    private static let maxUntimedPinnedHistory = 20

    public private(set) var lines: [ChatLine] = []
    public private(set) var normalMessages: [ChatLine] = []
    public private(set) var activeSuperChats: [ChatLine] = []
    public private(set) var chatStatus: String? = nil
    public private(set) var loadLevel: OverlayLoadLevel = .normal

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

    private let chatQueue = DispatchQueue(label: "com.simplelive.chat.read", qos: .utility)
    private var reader: ChatReader?
    private var douyuTransport: DouyuWebSocketTransport?
    private var chatCancelFlag: CancelFlag?
    private var pendingChatRows: [ChatLine] = []
    private var chatFlushTask: Task<Void, Never>?
    private var chatExpiryTask: Task<Void, Never>?
    private var lastChatFlushTime: Double = 0
    private var layout: OverlayLayout?
    private var batchId: Int64 = 0
    private var motionAnchorWallMs: Double = CACurrentMediaTime() * 1000
    private var motionAnchorMs: Double = 0
    private var motionSpeedFactor: Double = 1.0
    private var sequence: Int64 = 0
    private var listRevision: Int64 = 0

    private var enabled = true
    private var settings = DanmakuSettings()
    private var blockedWords: [String] = []
    private var viewportSize: CGSize = .zero
    private var showChat = false
    private var scrollingSuppressed = false
    private var superChatOnly = false
    private final class ObserverBox: @unchecked Sendable {
        var value: [NSObjectProtocol] = []
    }

    private var demoTask: Task<Void, Never>?
    private let observerBox = ObserverBox()

    public var sprites: [DanmakuSprite] = []
    public var onSpritesChanged: (() -> Void)?

    public init() {
        updateThermalLoad()
        let center = NotificationCenter.default
        observerBox.value.append(center.addObserver(
            forName: ProcessInfo.thermalStateDidChangeNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor in self?.updateThermalLoad() }
        })
        observerBox.value.append(center.addObserver(
            forName: .NSProcessInfoPowerStateDidChange,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor in self?.updateThermalLoad() }
        })
    }

    deinit {
        let center = NotificationCenter.default
        for obs in observerBox.value { center.removeObserver(obs) }
    }

    public var currentSettings: DanmakuSettings { settings }
    public var isEnabled: Bool { enabled }

    public var effectiveTargetFps: Int {
        let displayMax = max(60, UIScreen.maximumFramesPerSecondProxy)
        let requested = settings.fps == DanmakuSettings.fpsAuto ? displayMax : max(15, settings.fps)
        return loadLevel.effectiveFps(target: requested)
    }

    public func currentMotionMs(wallMs: Double = CACurrentMediaTime() * 1000) -> Double {
        motionAnchorMs + max(0, wallMs - motionAnchorWallMs) * motionSpeedFactor
    }

    private func rebaseMotionClock(toSpeedFactor nextSpeed: Double, wallMs: Double = CACurrentMediaTime() * 1000) {
        motionAnchorMs = currentMotionMs(wallMs: wallMs)
        motionAnchorWallMs = wallMs
        motionSpeedFactor = max(0.5, nextSpeed)
    }

    private func resetMotionClock(wallMs: Double = CACurrentMediaTime() * 1000) {
        motionAnchorMs = 0
        motionAnchorWallMs = wallMs
        motionSpeedFactor = max(0.5, Double(settings.speed) / 100.0)
    }

    public func updateViewport(_ size: CGSize) {
        guard size.width >= 2, size.height >= 1 else { return }
        if abs(size.width - viewportSize.width) < 1 && abs(size.height - viewportSize.height) < 1 {
            return
        }
        viewportSize = size
        rebuildLayout()
    }

    public func configure(
        enabled: Bool,
        settings: DanmakuSettings,
        blockedWords: [String]
    ) {
        let layoutChanged = self.settings.size != settings.size ||
            self.settings.area != settings.area ||
            self.settings.fontWeight != settings.fontWeight ||
            self.settings.patterns != settings.patterns ||
            self.blockedWords != blockedWords
        let listChanged = self.settings.messages != settings.messages ||
            self.settings.superChats != settings.superChats ||
            self.settings.patterns != settings.patterns ||
            self.blockedWords != blockedWords

        let oldSpeed = self.settings.speed
        self.enabled = enabled
        self.settings = settings
        self.blockedWords = blockedWords
        updateThermalLoad()

        if oldSpeed != settings.speed {
            rebaseMotionClock(toSpeedFactor: Double(settings.speed) / 100.0)
        }

        if !enabled {
            sprites.removeAll()
            onSpritesChanged?()
        }
        if layoutChanged {
            rebuildLayout()
        }
        if listChanged {
            pushListConfig()
        }
    }

    public func setChatListening(showChat: Bool, superChatOnly: Bool) {
        let changed = self.showChat != showChat || self.superChatOnly != superChatOnly
        self.showChat = showChat
        self.superChatOnly = superChatOnly
        if changed {
            pushListConfig()
        }
    }

    public func start(ticket: PlaybackTicket) {
        stop()
        refreshChatCollections()
        do {
            let chat = try ticket.chat()
            self.reader = chat
            if let douyu = chat.androidDouyu() {
                let transport = DouyuWebSocketTransport(host: douyu)
                self.douyuTransport = transport
                transport.start()
            }
            pushListConfig()
            rebuildLayout()
            startReadLoop(reader: chat)
        } catch let error as LiveError {
            chatStatus = error == .Unsupported ? "当前平台暂不支持弹幕" : "弹幕连接失败"
        } catch {
            chatStatus = "弹幕连接失败"
        }
    }

    public func startDemo(rate: Int = 5) {
        #if SIMPLE_LIVE_DEBUG_DEMO
        stop()
        rebuildLayout()
        demoTask = Task { [weak self] in
            var first: Int64 = 0
            while !Task.isCancelled {
                guard let self else { return }
                let items = overlaySamples(seed: 42, first: first, count: Int32(max(1, min(rate, 20))))
                first += Int64(items.count)
                let showMessages = self.showChat && !self.superChatOnly && self.settings.messages
                let rows: [ChatDetail] = showMessages ? items.indices.map { index in
                    .message(index: Int32(index), user: "观众\(index + 1)")
                } : []
                self.handleUpdate(ChatUpdate(
                    batch: ChatBatch(items: items, dropped: 0),
                    reconnecting: false,
                    revision: self.listRevision,
                    rows: rows
                ))
                try? await Task.sleep(nanoseconds: 1_000_000_000)
            }
        }
        #endif
    }

    // 竖屏聊天列表和清屏期间继续处理列表更新，但不为不可见的滚动弹幕测量文字。
    func setScrollingSuppressed(_ suppressed: Bool) {
        guard suppressed != scrollingSuppressed else { return }
        scrollingSuppressed = suppressed
        if suppressed { clearSprites() }
    }

    public func clearSprites() {
        sprites.removeAll()
        onSpritesChanged?()
    }

    public func stop() {
        demoTask?.cancel()
        demoTask = nil
        chatFlushTask?.cancel()
        chatFlushTask = nil
        pendingChatRows.removeAll()
        chatExpiryTask?.cancel()
        chatExpiryTask = nil
        chatCancelFlag?.cancel()
        chatCancelFlag = nil
        douyuTransport?.cancel()
        douyuTransport = nil
        reader?.cancel()
        reader = nil
        layout = nil
        batchId = 0
        chatStatus = nil
        sprites.removeAll()
        onSpritesChanged?()
    }

    public func resetHistory() {
        chatFlushTask?.cancel()
        chatFlushTask = nil
        chatExpiryTask?.cancel()
        chatExpiryTask = nil
        pendingChatRows.removeAll()
        lines.removeAll()
        normalMessages.removeAll()
        activeSuperChats.removeAll()
    }

    private func rebuildLayout() {
        guard viewportSize.width >= 2, viewportSize.height >= 1 else {
            layout = nil
            return
        }
        let marginVertical = CGFloat(settings.topMargin + settings.bottomMargin)
        let usableHeight = max(24, viewportSize.height - marginVertical)
        let font = makeFont()
        let strokePt = max(2.4, font.pointSize * 0.15)
        let effectiveFontDp = Int32(ceil(max(Double(settings.size), Double(font.lineHeight + strokePt + 2.0) / 1.4)))
        let config = OverlayConfig(
            widthDp: Float(viewportSize.width),
            heightDp: Float(usableHeight),
            fontDp: effectiveFontDp,
            areaPercent: Int32(settings.area),
            blocked: blockedWords,
            patterns: settings.patterns
        )
        layout = createOverlayLayout(config: config)
        batchId = 0
        resetMotionClock()
        sprites.removeAll()
        onSpritesChanged?()
    }

    private func pushListConfig() {
        guard let reader else { return }
        listRevision += 1
        let allowMessages = showChat && !superChatOnly && settings.messages
        let allowSuperChats = (showChat || superChatOnly) && settings.superChats
        reader.configureList(config: ChatListConfig(
            revision: listRevision,
            messages: allowMessages,
            superChats: allowSuperChats,
            blocked: blockedWords,
            patterns: settings.patterns
        ))
    }

    private func startReadLoop(reader: ChatReader) {
        let flag = CancelFlag()
        chatCancelFlag = flag
        chatQueue.async { [weak self] in
            let cache = ChatEmoteCache()
            while !flag.isCancelled {
                do {
                    let batch = try reader.nextRichUpdate()
                    let update = batch.update
                    let emotes = cache.resolve(batch)
                    let blocked = Set(batch.decorations.compactMap { $0.blockable ? Int($0.index) : nil })
                    if flag.isCancelled { return }
                    Task { @MainActor [weak self] in
                        guard let self, !flag.isCancelled else { return }
                        self.handleUpdate(update, emotes: emotes, blockable: blocked)
                    }
                } catch let error as LiveError {
                    if error == .Cancelled || flag.isCancelled { return }
                    Task { @MainActor [weak self] in
                        self?.chatStatus = "弹幕连接已断开"
                    }
                    return
                } catch {
                    return
                }
            }
        }
    }

    func handleUpdate(_ update: ChatUpdate, emotes: [Int: [ChatEmote]] = [:], blockable: Set<Int> = []) {
        let hidden = settings.blockEmotes ? blockable : []
        chatStatus = update.reconnecting ? "弹幕重连中…" : nil

        // Append chat list rows with 5Hz (200ms) coalescing during chat storms.
        // Flushes immediately if >= 200ms has elapsed since the previous flush.
        if update.revision == listRevision && !update.rows.isEmpty {
            let uptimeMs = Int64(CACurrentMediaTime() * 1000)
            var appended: [ChatLine] = []
            appended.reserveCapacity(update.rows.count)
            for row in update.rows {
                switch row {
                case .message(let index, let user):
                    let idx = Int(index)
                    guard update.batch.items.indices.contains(idx), !hidden.contains(idx) else { continue }
                    let item = update.batch.items[idx]
                    sequence += 1
                    appended.append(ChatLine(
                        sequence: sequence,
                        user: user,
                        text: item.text,
                        color: item.color,
                        receivedAtUptimeMs: uptimeMs,
                        superChat: nil,
                        emotes: emotes[idx] ?? []
                    ))
                case .superChat(let messageId, let user, let text, let price, let startTime, let endTime, let color, let bottomColor):
                    sequence += 1
                    appended.append(ChatLine(
                        sequence: sequence,
                        user: user,
                        text: text,
                        color: color,
                        receivedAtUptimeMs: uptimeMs,
                        superChat: SuperChatInfo(
                            messageId: messageId,
                            price: price,
                            priceLabel: "¥\(price)",
                            displayFrom: startTime,
                            endTime: endTime,
                            bottomColor: bottomColor,
                            placeholder: false
                        )
                    ))
                case .pinned(let messageId, let user, let text, let priceLabel, let displayFrom, let endTime, let color, let bottomColor, let placeholder):
                    let existing = messageId.flatMap { id in
                        appended.last { $0.superChat?.messageId == id }
                            ?? pendingChatRows.last { $0.superChat?.messageId == id }
                            ?? lines.first { $0.superChat?.messageId == id }
                    }
                    let info = SuperChatInfo(
                        messageId: messageId,
                        price: nil,
                        priceLabel: priceLabel,
                        displayFrom: displayFrom,
                        endTime: endTime,
                        bottomColor: bottomColor,
                        placeholder: placeholder
                    )
                    if let existing {
                        guard existing.superChat?.placeholder == true, !placeholder else { continue }
                        appended.append(ChatLine(
                            sequence: existing.sequence,
                            user: user,
                            text: text,
                            color: color,
                            receivedAtUptimeMs: existing.receivedAtUptimeMs,
                            superChat: info
                        ))
                    } else {
                        sequence += 1
                        appended.append(ChatLine(
                            sequence: sequence,
                            user: user,
                            text: text,
                            color: color,
                            receivedAtUptimeMs: uptimeMs,
                            superChat: info
                        ))
                    }
                }
            }
            if !appended.isEmpty {
                pendingChatRows.append(contentsOf: appended)
                let now = CACurrentMediaTime()
                if now - lastChatFlushTime >= 0.2 {
                    flushPendingChat()
                } else if chatFlushTask == nil {
                    let waitSecs = max(0.02, 0.2 - (now - lastChatFlushTime))
                    chatFlushTask = Task { @MainActor [weak self] in
                        try? await Task.sleep(nanoseconds: UInt64(waitSecs * 1_000_000_000))
                        guard let self, !Task.isCancelled else { return }
                        self.flushPendingChat()
                    }
                }
            }
        }

        // Feed overlay sprites
        if enabled && !update.batch.items.isEmpty {
            ingestOverlayItems(update.batch.items, emotes: emotes, hidden: hidden)
        }
    }

    private func flushPendingChat() {
        chatFlushTask?.cancel()
        chatFlushTask = nil
        lastChatFlushTime = CACurrentMediaTime()
        guard !pendingChatRows.isEmpty else { return }

        var combined = lines
        for incoming in pendingChatRows {
            guard let id = incoming.superChat?.messageId else {
                combined.append(incoming)
                continue
            }
            guard let index = combined.firstIndex(where: { $0.superChat?.messageId == id }) else {
                combined.append(incoming)
                continue
            }
            guard combined[index].superChat?.placeholder == true,
                  incoming.superChat?.placeholder == false else {
                continue
            }
            combined[index] = incoming
        }
        lines = combined
        pendingChatRows.removeAll(keepingCapacity: true)
        refreshChatCollections()
    }

    private func refreshChatCollections() {
        let now = Int64(Date().timeIntervalSince1970)
        var currentActiveSC = lines.filter { ($0.superChat?.endTime ?? 0) > now }
        let untimedPinned = lines.filter { line in
            guard let info = line.superChat else { return false }
            return info.price == nil && info.endTime == nil
        }
        var normals = lines.filter { $0.superChat == nil }

        if lines.count > Self.maxChatHistory {
            let historyCapacity = max(0, Self.maxChatHistory - currentActiveSC.count)
            let keepUntimedCount = min(Self.maxUntimedPinnedHistory, min(historyCapacity, untimedPinned.count))
            let keptUntimed = Array(untimedPinned.suffix(keepUntimedCount))
            let keepNormalCount = max(0, historyCapacity - keptUntimed.count)
            if normals.count > keepNormalCount {
                normals = Array(normals.suffix(keepNormalCount))
            }
            lines = (currentActiveSC + keptUntimed + normals).sorted { $0.sequence < $1.sequence }
            currentActiveSC = lines.filter { ($0.superChat?.endTime ?? 0) > now }
        }
        normalMessages = lines.filter { $0.superChat == nil }
        activeSuperChats = currentActiveSC.reversed()
        scheduleChatExpiry(now: now)
    }

    private func scheduleChatExpiry(now: Int64) {
        chatExpiryTask?.cancel()
        chatExpiryTask = nil
        guard let deadline = lines.compactMap({ $0.superChat?.endTime })
            .filter({ $0 > now })
            .min() else { return }

        let delay = UInt64(min(deadline - now, 86_400)) * 1_000_000_000
        chatExpiryTask = Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: delay)
            guard let self, !Task.isCancelled else { return }
            self.refreshChatCollections()
        }
    }

    func ingestOverlayItems(_ items: [ChatItem], emotes: [Int: [ChatEmote]] = [:], hidden: Set<Int> = []) {
        guard !scrollingSuppressed, let layout else { return }
        let motionNowMs = currentMotionMs()
        let relativeMs = max(0, Int64(motionNowMs.rounded()))
        batchId += 1
        let currentBatch = batchId

        var input = items
        for index in hidden where input.indices.contains(index) { input[index].text = "" }
        // 即使整批被屏蔽，prepare 成功后也要用原批次长度的宽度数组完成 place。
        guard let indices = layout.prepare(batchId: currentBatch, nowMs: relativeMs, items: input) else {
            return
        }

        let font = makeFont()
        let strokePad = ceil(max(2.4, font.pointSize * 0.15)) * 2 + 4
        var widths = [Float](repeating: 0, count: items.count)
        let attrs: [NSAttributedString.Key: Any] = [.font: font]
        for rawIdx in indices {
            let idx = Int(rawIdx)
            guard items.indices.contains(idx) else { continue }
            let width = emotes[idx].map { EmoteLayout(text: items[idx].text, emotes: $0, font: font).width }
                ?? (items[idx].text as NSString).size(withAttributes: attrs).width
            widths[idx] = Float(ceil(width) + strokePad)
        }

        guard let frame = layout.place(batchId: currentBatch, nowMs: relativeMs, widthsDp: widths) else {
            return
        }

        let limit = loadLevel.visibleLimit(target: effectiveTargetFps)
        let topPad = CGFloat(settings.topMargin)

        for motion in frame.added {
            if sprites.count >= limit { break }
            let idx = Int(motion.index)
            guard items.indices.contains(idx) else { continue }
            let item = items[idx]
            let duration = max(500.0, Double(motion.durationMs))
            var sprite = DanmakuSprite(
                text: item.text,
                colorArgb: item.color,
                fromX: CGFloat(motion.fromX),
                toX: CGFloat(motion.toX),
                centerY: CGFloat(motion.centerY) + topPad,
                width: CGFloat(widths[idx]),
                startMs: motionNowMs,
                durationMs: duration,
                cachedImage: nil,
                cachedInkKey: nil
            )
            sprite.emotes = emotes[idx] ?? []
            sprites.append(sprite)
        }
        if !frame.added.isEmpty {
            onSpritesChanged?()
        }
    }

    public func makeFont() -> UIFont {
        let weight: UIFont.Weight
        switch settings.fontWeight {
        case 1: weight = .ultraLight
        case 2: weight = .thin
        case 3: weight = .light
        case 4: weight = .regular
        case 5: weight = .medium
        case 6: weight = .semibold
        case 7: weight = .bold
        case 8: weight = .heavy
        default: weight = .black
        }
        return UIFont.systemFont(ofSize: CGFloat(settings.size), weight: weight)
    }

    private func updateThermalLoad() {
        guard settings.adaptive else {
            loadLevel = .normal
            return
        }
        let info = ProcessInfo.processInfo
        if info.isLowPowerModeEnabled || info.thermalState == .serious || info.thermalState == .critical {
            loadLevel = .saver
        } else if info.thermalState == .fair {
            loadLevel = .balanced
        } else {
            loadLevel = .normal
        }
    }
}

private extension UIScreen {
    static var maximumFramesPerSecondProxy: Int {
        guard let windowScene = UIApplication.shared.connectedScenes
            .compactMap({ $0 as? UIWindowScene })
            .first(where: { $0.activationState == .foregroundActive })
            ?? UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first else {
            return 60
        }
        return windowScene.screen.maximumFramesPerSecond
    }
}
