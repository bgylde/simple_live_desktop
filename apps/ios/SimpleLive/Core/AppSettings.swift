import Foundation
import Observation
import SwiftUI

public struct ChatAppearance: Equatable, Sendable {
    public var size: Int
    public var gap: Int
    public var bubbles: Bool

    public init(size: Int = 14, gap: Int = 4, bubbles: Bool = false) {
        self.size = size
        self.gap = gap
        self.bubbles = bubbles
    }
}

public struct DanmakuSettings: Equatable, Sendable {
    public static let fpsAuto = 0

    public var size: Int
    public var speed: Int
    public var area: Int
    public var opacity: Int
    public var fps: Int
    public var blockEmotes: Bool
    public var color: Bool
    public var messages: Bool
    public var superChats: Bool
    public var patterns: [String]
    public var adaptive: Bool
    public var topMargin: Int
    public var bottomMargin: Int
    public var fontWeight: Int

    public init(
        size: Int = 16,
        speed: Int = 100,
        area: Int = 50,
        opacity: Int = 85,
        fps: Int = fpsAuto,
        blockEmotes: Bool = false,
        color: Bool = true,
        messages: Bool = true,
        superChats: Bool = true,
        patterns: [String] = [],
        adaptive: Bool = true,
        topMargin: Int = 0,
        bottomMargin: Int = 0,
        fontWeight: Int = 4
    ) {
        self.size = size
        self.speed = speed
        self.area = area
        self.opacity = opacity
        self.fps = fps
        self.blockEmotes = blockEmotes
        self.color = color
        self.messages = messages
        self.superChats = superChats
        self.patterns = patterns
        self.adaptive = adaptive
        self.topMargin = topMargin
        self.bottomMargin = bottomMargin
        self.fontWeight = fontWeight
    }
}

@Observable
public final class AppSettings {
    private let defaults: UserDefaults

    // Appearance & Navigation
    public var themeMode: ThemeMode {
        didSet { defaults.set(themeMode.rawValue, forKey: Keys.themeMode) }
    }
    public var accentHex: Int64 {
        didSet { defaults.set(accentHex, forKey: Keys.accentHex) }
    }
    public var homeOrder: [String] {
        didSet { defaults.set(homeOrder.joined(separator: ","), forKey: Keys.homeOrder) }
    }
    public var siteOrder: [String] {
        didSet { defaults.set(siteOrder.joined(separator: ","), forKey: Keys.siteOrder) }
    }

    // Follow
    public var autoUpdateFollowEnable: Bool {
        didSet { defaults.set(autoUpdateFollowEnable, forKey: Keys.autoUpdateFollowEnable) }
    }
    public var autoUpdateFollowDuration: Int {
        didSet {
            let clamped = Self.clamp(autoUpdateFollowDuration, 1...1439)
            if autoUpdateFollowDuration != clamped { autoUpdateFollowDuration = clamped }
            defaults.set(clamped, forKey: Keys.autoUpdateFollowDuration)
        }
    }
    public var updateFollowThreadCount: Int {
        didSet {
            let clamped = Self.clamp(updateFollowThreadCount, 0...20)
            if updateFollowThreadCount != clamped { updateFollowThreadCount = clamped }
            defaults.set(clamped, forKey: Keys.updateFollowThreadCount)
        }
    }

    // Playback
    public var bufferProfile: BufferProfile {
        didSet { defaults.set(bufferProfile.rawValue, forKey: Keys.bufferProfile) }
    }
    public var videoScale: VideoScale {
        didSet { defaults.set(videoScale.rawValue, forKey: Keys.videoScale) }
    }
    public var defaultQuality: StartingQuality {
        didSet { defaults.set(defaultQuality.rawValue, forKey: Keys.defaultQuality) }
    }
    public var cellularQuality: StartingQuality {
        didSet { defaults.set(cellularQuality.rawValue, forKey: Keys.cellularQuality) }
    }
    public var autoListen: Bool {
        didSet { defaults.set(autoListen, forKey: Keys.autoListen) }
    }
    public var fullscreenDirection: FullscreenDirection {
        didSet { defaults.set(fullscreenDirection.rawValue, forKey: Keys.fullscreenDirection) }
    }
    public var portraitMessages: PortraitMessages {
        didSet { defaults.set(portraitMessages.rawValue, forKey: Keys.portraitMessages) }
    }
    public var portraitScale: VideoScale {
        didSet { defaults.set(portraitScale.rawValue, forKey: Keys.portraitScale) }
    }
    public var autoFullscreen: Bool {
        didSet { defaults.set(autoFullscreen, forKey: Keys.autoFullscreen) }
    }
    public var defaultWatchMode: DefaultWatchMode {
        didSet { defaults.set(defaultWatchMode.rawValue, forKey: Keys.defaultWatchMode) }
    }
    public var autoSwitchOnOffline: Bool {
        didSet { defaults.set(autoSwitchOnOffline, forKey: Keys.autoSwitchOnOffline) }
    }
    public var autoSwitchInterval: AutoSwitchInterval {
        didSet { defaults.set(autoSwitchInterval.rawValue, forKey: Keys.autoSwitchInterval) }
    }
    public var followPreviewMode: Bool {
        didSet { defaults.set(followPreviewMode, forKey: Keys.followPreviewMode) }
    }
    public var doubleTapPause: Bool {
        didSet { defaults.set(doubleTapPause, forKey: Keys.doubleTapPause) }
    }
    public var hidePipDanmaku: Bool {
        didSet { defaults.set(hidePipDanmaku, forKey: Keys.hidePipDanmaku) }
    }
    public var showPlayerSc: Bool {
        didSet { defaults.set(showPlayerSc, forKey: Keys.showPlayerSc) }
    }
    public var autoTimer: Bool {
        didSet { defaults.set(autoTimer, forKey: Keys.autoTimer) }
    }
    public var timerMinutes: Int {
        didSet {
            let clamped = Self.clamp(timerMinutes, 1...1439)
            if timerMinutes != clamped { timerMinutes = clamped }
            defaults.set(clamped, forKey: Keys.timerMinutes)
        }
    }
    public var roomTimerMinutes: Int {
        didSet {
            let clamped = Self.clamp(roomTimerMinutes, 1...1439)
            if roomTimerMinutes != clamped { roomTimerMinutes = clamped }
            defaults.set(clamped, forKey: Keys.roomTimerMinutes)
        }
    }

    // Chat
    public var chatAppearance: ChatAppearance {
        didSet {
            let clamped = ChatAppearance(
                size: Self.clamp(chatAppearance.size, 8...36),
                gap: Self.clamp(chatAppearance.gap, 0...12),
                bubbles: chatAppearance.bubbles
            )
            if chatAppearance != clamped { chatAppearance = clamped }
            defaults.set(clamped.size, forKey: Keys.chatSize)
            defaults.set(clamped.gap, forKey: Keys.chatGap)
            defaults.set(clamped.bubbles, forKey: Keys.chatBubbles)
        }
    }

    // Danmaku
    public var danmakuEnabled: Bool {
        didSet { defaults.set(danmakuEnabled, forKey: Keys.danmakuEnabled) }
    }
    public var danmaku: DanmakuSettings {
        didSet {
            let clamped = Self.sanitizedDanmaku(danmaku)
            if danmaku != clamped { danmaku = clamped }
            saveDanmaku(clamped)
        }
    }

    // Misc
    public var disclaimerRead: Bool {
        didSet { defaults.set(disclaimerRead, forKey: Keys.disclaimerRead) }
    }
    public var autoCheckUpdate: Bool {
        didSet { defaults.set(autoCheckUpdate, forKey: Keys.autoCheckUpdate) }
    }
    public var diagnosticsEnabled: Bool {
        didSet { defaults.set(diagnosticsEnabled, forKey: Keys.diagnosticsEnabled) }
    }
    public var davLastSent: Double {
        didSet { defaults.set(davLastSent, forKey: Keys.davLastSent) }
    }
    public var davLastRestored: Double {
        didSet { defaults.set(davLastRestored, forKey: Keys.davLastRestored) }
    }

    // Unified sync & WebDAV V2
    public var davUrl: String {
        didSet { defaults.set(davUrl, forKey: Keys.davUrl) }
    }
    public var davUsername: String {
        didSet { defaults.set(davUsername, forKey: Keys.davUsername) }
    }
    public var davHasPassword: Bool {
        didSet { defaults.set(davHasPassword, forKey: Keys.davHasPassword) }
    }
    public var davAutoOnStart: Bool {
        didSet { defaults.set(davAutoOnStart, forKey: Keys.davAutoOnStart) }
    }
    public var davAutoOnChange: Bool {
        didSet { defaults.set(davAutoOnChange, forKey: Keys.davAutoOnChange) }
    }
    public var davLastSyncAt: Double {
        didSet { defaults.set(davLastSyncAt, forKey: Keys.davLastSyncAt) }
    }
    public var davLastSyncSummary: String {
        didSet { defaults.set(davLastSyncSummary, forKey: Keys.davLastSyncSummary) }
    }
    public var lanAskBeforeWrite: Bool {
        didSet { defaults.set(lanAskBeforeWrite, forKey: Keys.lanAskBeforeWrite) }
    }

    public var davConfigured: Bool {
        !davUrl.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    public var davIsPlainHttp: Bool {
        davUrl.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().hasPrefix("http://")
    }

    public var accentColor: Color {
        Color(argb: UInt32(truncatingIfNeeded: accentHex))
    }

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        let rawMode = defaults.object(forKey: Keys.themeMode) as? Int ?? 0
        self.themeMode = ThemeMode(rawValue: rawMode) ?? .system
        let rawAccent = defaults.object(forKey: Keys.accentHex) as? Int64 ?? 0xff3498db
        self.accentHex = ColorSwatch.all.contains(where: { $0.hex == rawAccent }) ? rawAccent : 0xff3498db
        self.homeOrder = Self.loadOrder(defaults.string(forKey: Keys.homeOrder), allowed: HomePageId.defaultOrder)
        self.siteOrder = Self.loadOrder(defaults.string(forKey: Keys.siteOrder), allowed: PlatformInfo.defaultOrder)

        self.autoUpdateFollowEnable = defaults.object(forKey: Keys.autoUpdateFollowEnable) as? Bool ?? true
        self.autoUpdateFollowDuration = Self.clamp(defaults.object(forKey: Keys.autoUpdateFollowDuration) as? Int ?? 10, 1...1439)
        self.updateFollowThreadCount = Self.clamp(defaults.object(forKey: Keys.updateFollowThreadCount) as? Int ?? 0, 0...20)

        self.bufferProfile = BufferProfile(rawValue: defaults.string(forKey: Keys.bufferProfile) ?? "") ?? .balanced
        self.videoScale = VideoScale(rawValue: defaults.string(forKey: Keys.videoScale) ?? "") ?? .fit
        self.defaultQuality = StartingQuality(rawValue: defaults.string(forKey: Keys.defaultQuality) ?? "") ?? .medium
        self.cellularQuality = StartingQuality(rawValue: defaults.string(forKey: Keys.cellularQuality) ?? "") ?? .medium
        self.autoListen = defaults.bool(forKey: Keys.autoListen)
        self.fullscreenDirection = FullscreenDirection(rawValue: defaults.string(forKey: Keys.fullscreenDirection) ?? "") ?? .auto
        self.portraitMessages = PortraitMessages(rawValue: defaults.string(forKey: Keys.portraitMessages) ?? "") ?? .chat
        self.portraitScale = defaults.string(forKey: Keys.portraitScale) == VideoScale.fit.rawValue ? .fit : .fill
        self.autoFullscreen = defaults.bool(forKey: Keys.autoFullscreen)
        self.defaultWatchMode = DefaultWatchMode(rawValue: defaults.string(forKey: Keys.defaultWatchMode) ?? "") ?? .standard
        self.autoSwitchOnOffline = defaults.bool(forKey: Keys.autoSwitchOnOffline)
        self.autoSwitchInterval = AutoSwitchInterval(rawValue: defaults.object(forKey: Keys.autoSwitchInterval) as? Int ?? 0) ?? .off
        self.followPreviewMode = defaults.bool(forKey: Keys.followPreviewMode)
        self.doubleTapPause = defaults.bool(forKey: Keys.doubleTapPause)
        self.hidePipDanmaku = defaults.object(forKey: Keys.hidePipDanmaku) as? Bool ?? true
        self.showPlayerSc = defaults.object(forKey: Keys.showPlayerSc) as? Bool ?? true
        self.autoTimer = defaults.bool(forKey: Keys.autoTimer)
        self.timerMinutes = Self.clamp(defaults.object(forKey: Keys.timerMinutes) as? Int ?? 60, 1...1439)
        self.roomTimerMinutes = Self.clamp(defaults.object(forKey: Keys.roomTimerMinutes) as? Int ?? 60, 1...1439)

        self.chatAppearance = ChatAppearance(
            size: Self.clamp(defaults.object(forKey: Keys.chatSize) as? Int ?? 14, 8...36),
            gap: Self.clamp(defaults.object(forKey: Keys.chatGap) as? Int ?? 4, 0...12),
            bubbles: defaults.bool(forKey: Keys.chatBubbles)
        )

        self.danmakuEnabled = defaults.object(forKey: Keys.danmakuEnabled) as? Bool ?? true
        let patterns = (defaults.string(forKey: Keys.danmakuPatterns) ?? "")
            .split(separator: "\n")
            .map(String.init)
            .filter { !$0.isEmpty }
        self.danmaku = DanmakuSettings(
            size: Self.clamp(defaults.object(forKey: Keys.danmakuSize) as? Int ?? 16, 10...40),
            speed: Self.validSpeed(defaults.object(forKey: Keys.danmakuSpeed) as? Int ?? 100),
            area: Self.clamp(defaults.object(forKey: Keys.danmakuArea) as? Int ?? 50, 10...100),
            opacity: Self.clamp(defaults.object(forKey: Keys.danmakuOpacity) as? Int ?? 85, 10...100),
            fps: max(0, defaults.object(forKey: Keys.danmakuFps) as? Int ?? DanmakuSettings.fpsAuto),
            blockEmotes: defaults.bool(forKey: Keys.blockEmotes),
            color: defaults.object(forKey: Keys.danmakuColor) as? Bool ?? true,
            messages: defaults.object(forKey: Keys.chatMessages) as? Bool ?? true,
            superChats: defaults.object(forKey: Keys.chatSuperChats) as? Bool ?? true,
            patterns: patterns,
            adaptive: defaults.object(forKey: Keys.danmakuAdaptive) as? Bool ?? true,
            topMargin: Self.clamp(defaults.object(forKey: Keys.danmakuTopMargin) as? Int ?? 0, 0...48),
            bottomMargin: Self.clamp(defaults.object(forKey: Keys.danmakuBottomMargin) as? Int ?? 0, 0...48),
            fontWeight: Self.clamp(defaults.object(forKey: Keys.danmakuFontWeight) as? Int ?? 4, 1...9)
        )

        self.disclaimerRead = defaults.bool(forKey: Keys.disclaimerRead)
        self.autoCheckUpdate = defaults.object(forKey: Keys.autoCheckUpdate) as? Bool ?? true
        self.diagnosticsEnabled = defaults.bool(forKey: Keys.diagnosticsEnabled)
        self.davLastSent = defaults.double(forKey: Keys.davLastSent)
        self.davLastRestored = defaults.double(forKey: Keys.davLastRestored)
        self.davUrl = defaults.string(forKey: Keys.davUrl) ?? ""
        self.davUsername = defaults.string(forKey: Keys.davUsername) ?? ""
        self.davHasPassword = defaults.bool(forKey: Keys.davHasPassword)
        self.davAutoOnStart = defaults.bool(forKey: Keys.davAutoOnStart)
        self.davAutoOnChange = defaults.bool(forKey: Keys.davAutoOnChange)
        self.davLastSyncAt = defaults.double(forKey: Keys.davLastSyncAt)
        self.davLastSyncSummary = defaults.string(forKey: Keys.davLastSyncSummary) ?? ""
        self.lanAskBeforeWrite = defaults.bool(forKey: Keys.lanAskBeforeWrite)
    }

    public func resetProfile() {
        themeMode = .system
        accentHex = 0xff3498db
        homeOrder = HomePageId.defaultOrder
        siteOrder = PlatformInfo.defaultOrder
        autoUpdateFollowEnable = true
        autoUpdateFollowDuration = 10
        updateFollowThreadCount = 0
        bufferProfile = .balanced
        videoScale = .fit
        defaultQuality = .medium
        cellularQuality = .medium
        autoListen = false
        fullscreenDirection = .auto
        portraitMessages = .chat
        portraitScale = .fill
        autoFullscreen = false
        defaultWatchMode = .standard
        autoSwitchOnOffline = false
        autoSwitchInterval = .off
        followPreviewMode = false
        doubleTapPause = false
        hidePipDanmaku = true
        showPlayerSc = true
        autoTimer = false
        timerMinutes = 60
        roomTimerMinutes = 60
        chatAppearance = ChatAppearance()
        danmakuEnabled = true
        danmaku = DanmakuSettings(patterns: danmaku.patterns)
        diagnosticsEnabled = false
    }

    public func recordDavTransfer(upload: Bool) {
        let now = Date().timeIntervalSince1970
        if upload {
            davLastSent = now
        } else {
            davLastRestored = now
        }
    }

    public func saveDavConfig(url: String, username: String, hasPassword: Bool) {
        davUrl = url.trimmingCharacters(in: .whitespacesAndNewlines)
        davUsername = username.trimmingCharacters(in: .whitespacesAndNewlines)
        davHasPassword = hasPassword
    }

    public func clearDavConfig() {
        davUrl = ""
        davUsername = ""
        davHasPassword = false
        davAutoOnStart = false
        davAutoOnChange = false
        davLastSyncAt = 0
        davLastSyncSummary = ""
    }

    public func recordDavSync(summary: String, remoteChanged: Bool, localChanged: Bool) {
        let now = Date().timeIntervalSince1970
        davLastSyncAt = now
        davLastSyncSummary = summary
        if remoteChanged { davLastSent = now }
        if localChanged { davLastRestored = now }
    }

    public static var automaticFollowWorkers: Int {
        min(max(ProcessInfo.processInfo.processorCount, 1), 4)
    }

    public func followWorkerLimit() -> Int {
        if (1...20).contains(updateFollowThreadCount) {
            return updateFollowThreadCount
        }
        return Self.automaticFollowWorkers
    }

    private static func sanitizedDanmaku(_ value: DanmakuSettings) -> DanmakuSettings {
        var copy = value
        copy.size = clamp(value.size, 10...40)
        copy.speed = validSpeed(value.speed)
        copy.area = clamp(value.area, 10...100)
        copy.opacity = clamp(value.opacity, 10...100)
        copy.fps = max(0, value.fps)
        copy.topMargin = clamp(value.topMargin, 0...48)
        copy.bottomMargin = clamp(value.bottomMargin, 0...48)
        copy.fontWeight = clamp(value.fontWeight, 1...9)
        return copy
    }

    private func saveDanmaku(_ value: DanmakuSettings) {
        defaults.set(Self.clamp(value.size, 10...40), forKey: Keys.danmakuSize)
        defaults.set(Self.validSpeed(value.speed), forKey: Keys.danmakuSpeed)
        defaults.set(Self.clamp(value.area, 10...100), forKey: Keys.danmakuArea)
        defaults.set(Self.clamp(value.opacity, 10...100), forKey: Keys.danmakuOpacity)
        defaults.set(max(0, value.fps), forKey: Keys.danmakuFps)
        defaults.set(value.blockEmotes, forKey: Keys.blockEmotes)
        defaults.set(value.color, forKey: Keys.danmakuColor)
        defaults.set(value.messages, forKey: Keys.chatMessages)
        defaults.set(value.superChats, forKey: Keys.chatSuperChats)
        defaults.set(value.patterns.joined(separator: "\n"), forKey: Keys.danmakuPatterns)
        defaults.set(value.adaptive, forKey: Keys.danmakuAdaptive)
        defaults.set(Self.clamp(value.topMargin, 0...48), forKey: Keys.danmakuTopMargin)
        defaults.set(Self.clamp(value.bottomMargin, 0...48), forKey: Keys.danmakuBottomMargin)
        defaults.set(Self.clamp(value.fontWeight, 1...9), forKey: Keys.danmakuFontWeight)
    }

    private static func clamp(_ value: Int, _ range: ClosedRange<Int>) -> Int {
        min(max(value, range.lowerBound), range.upperBound)
    }

    private static func validSpeed(_ value: Int) -> Int {
        let allowed = [50, 75, 100, 125, 150, 200]
        return allowed.contains(value) ? value : 100
    }

    private static func loadOrder(_ raw: String?, allowed: [String]) -> [String] {
        let saved = (raw ?? "").split(separator: ",").map(String.init).filter { allowed.contains($0) }
        var result: [String] = []
        for id in saved + allowed where !result.contains(id) {
            result.append(id)
        }
        return result
    }

    enum Keys {
        static let themeMode = "ThemeMode"
        static let accentHex = "kStyleColor"
        static let homeOrder = "HomeSort"
        static let siteOrder = "SiteSort"
        static let autoUpdateFollowEnable = "autoUpdateFollowEnable"
        static let autoUpdateFollowDuration = "autoUpdateFollowDuration"
        static let updateFollowThreadCount = "updateFollowThreadCount"
        static let bufferProfile = "bufferProfile"
        static let videoScale = "scale"
        static let defaultQuality = "quality"
        static let cellularQuality = "mobileQuality"
        static let autoListen = "autoListen"
        static let fullscreenDirection = "fullscreenDirection"
        static let portraitMessages = "portraitMessages"
        static let portraitScale = "portraitScale"
        static let autoFullscreen = "autoFullscreen"
        static let defaultWatchMode = "defaultWatchMode"
        static let autoSwitchOnOffline = "autoSwitchOnOffline"
        static let autoSwitchInterval = "autoSwitchInterval"
        static let followPreviewMode = "followPreviewMode"
        static let doubleTapPause = "doubleTapPause"
        static let hidePipDanmaku = "hidePipDanmaku"
        static let showPlayerSc = "showPlayerSc"
        static let autoTimer = "autoTimer"
        static let timerMinutes = "timerMinutes"
        static let roomTimerMinutes = "roomTimerMinutes"
        static let chatSize = "chatSize"
        static let chatGap = "chatGap"
        static let chatBubbles = "chatBubbles"
        static let danmakuEnabled = "danmaku"
        static let danmakuSize = "size"
        static let danmakuSpeed = "speed"
        static let danmakuArea = "area"
        static let danmakuOpacity = "opacity"
        static let danmakuFps = "fps"
        static let blockEmotes = "DanmuBlockRoomEmoji"
        static let danmakuColor = "color"
        static let chatMessages = "messages"
        static let chatSuperChats = "superChats"
        static let danmakuPatterns = "patterns"
        static let danmakuAdaptive = "adaptiveDanmaku"
        static let danmakuTopMargin = "danmuTop"
        static let danmakuBottomMargin = "danmuBottom"
        static let danmakuFontWeight = "danmuFontWeight"
        static let disclaimerRead = "disclaimerRead"
        static let autoCheckUpdate = "autoCheckUpdate"
        static let diagnosticsEnabled = "diagnosticsEnabled"
        static let davLastSent = "davLastSent"
        static let davLastRestored = "davLastRestored"
        static let davUrl = "davUrlV2"
        static let davUsername = "davUsernameV2"
        static let davHasPassword = "davHasPasswordV2"
        static let davAutoOnStart = "davAutoOnStartV2"
        static let davAutoOnChange = "davAutoOnChangeV2"
        static let davLastSyncAt = "davLastSyncAtV2"
        static let davLastSyncSummary = "davLastSyncSummaryV2"
        static let lanAskBeforeWrite = "lanAskBeforeWriteV2"
    }
}
