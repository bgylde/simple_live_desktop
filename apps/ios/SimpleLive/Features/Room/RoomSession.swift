import Foundation
import MediaPlayer
import Network
import Observation
import UIKit

@MainActor
@Observable
public final class RoomSession {
    public let app: AppContainer
    public let player = LivePlayerController()
    public let danmaku = DanmakuOverlayController()

    public private(set) var room: RoomInfo?
    public private(set) var entry: RoomEntry?
    public private(set) var qualityIndex: Int = 0
    public private(set) var sourceIndex: Int = 0
    public private(set) var followed: Bool = false
    public private(set) var listening: Bool = false
    public private(set) var timerDeadline: Date? = nil
    public private(set) var liveStartedAt: Int64? = nil
    public private(set) var openProblem: String? = nil
    public private(set) var statusOverride: String? = nil
    public private(set) var blockedWords: [String] = []
    public private(set) var introduction: String = ""

    public var fullscreen: Bool = false
    public var landscapePanel: Bool = false
    public var showDiagnosticsOverlay: Bool = false
    public var showTimerExtensionAlert: Bool = false
    public var timerRemainingSeconds: Int = 0

    private let demoFilename: String?
    private let requestSlot = RequestSlot()
    private var closed = false
    private var loggedWatch = false
    private var savingFollow = false
    private var timerTask: Task<Void, Never>?
    private var autoSwitchTask: Task<Void, Never>?
    private var autoSwitchCheckedKey: String?
    private var autoExpiredRefreshed = false
    private var isCellular = false
    private let pathMonitor = NWPathMonitor()
    private var isBackgrounded = false
    private var showChatPanel = true
    private var superChatOnly = false

    var supportsPinned: Bool {
        guard let room else { return true }
        return ["bilibili", "douyu", "huya"].contains(room.site)
    }

    public var title: String {
        if let room {
            return room.displayTitle
        }
        return "本地测试 · \((demoFilename ?? "").uppercased())"
    }

    public var statusMessage: String {
        statusOverride ?? player.statusMessage
    }

    public var isPlaying: Bool {
        player.phase == .playing
    }

    public init(app: AppContainer, room: RoomInfo?, demoFilename: String?) {
        self.app = app
        self.room = room
        self.demoFilename = demoFilename
        self.fullscreen = room != nil && (app.settings.autoFullscreen || app.settings.defaultWatchMode == .portrait)
        self.showDiagnosticsOverlay = demoFilename != nil

        pathMonitor.pathUpdateHandler = { [weak self] path in
            let cellular = path.usesInterfaceType(.cellular)
            Task { @MainActor in
                self?.isCellular = cellular
            }
        }
        pathMonitor.start(queue: DispatchQueue(label: "com.simplelive.room.net"))

        player.onPlayingFirstTime = { [weak self] in
            self?.handleFirstPlaying()
        }
        player.onRequestLowerQuality = { [weak self] in
            self?.tryLowerQuality() ?? false
        }
        player.onRequestRefreshExpired = { [weak self] in
            self?.refreshExpiredOnce()
        }
        player.onStateChanged = { [weak self] phase, diag, recovery in
            guard let self else { return }
            self.sourceIndex = self.player.sourceIndex
            self.syncIdleTimer()
            if phase != .idle {
                if phase == .playing {
                    self.autoSwitchCheckedKey = nil
                    self.scheduleAutoSwitch()
                } else if phase == .paused || phase == .failed {
                    self.cancelAutoSwitch()
                    if phase == .failed {
                        self.maybeAutoSwitchOnOffline()
                    }
                }
                self.app.diagnostics.recordState(
                    phase: phase.rawValue.uppercased(),
                    attempt: self.player.attempt,
                    retries: recovery.automaticRetries,
                    switches: recovery.sourceFallbacks,
                    downgrades: recovery.qualityFallbacks,
                    audioOnly: self.player.isAudioOnly,
                    container: diag.container,
                    codec: diag.videoCodec,
                    failure: recovery.lastFailure.map { "\($0.stage.rawValue)/\($0.reason.rawValue)" }
                )
            }
        }
    }

    public func start() {
        app.diagnostics.recordStart(bufferProfile: app.settings.bufferProfile)
        syncIdleTimer()
        if demoFilename == nil && app.settings.autoTimer {
            setTimer(minutes: app.settings.timerMinutes)
        }
        danmaku.configure(
            enabled: app.settings.danmakuEnabled,
            settings: app.settings.danmaku,
            blockedWords: blockedWords
        )
        Task {
            await loadKeywords()
            if let room {
                await readFollowStatus(room)
            }
        }
        resolveRoom(preferredQualityId: nil, isQualitySwitch: false)
    }

    public func refresh() {
        guard !closed else { return }
        let currentQualityId = entry?.qualities.indices.contains(qualityIndex) == true
            ? entry?.qualities[qualityIndex].id
            : nil
        autoExpiredRefreshed = false
        resolveRoom(preferredQualityId: currentQualityId, isQualitySwitch: false)
    }

    public func switchRoom(_ next: RoomInfo) {
        guard !closed, room?.roomKey != next.roomKey else { return }
        let remainingDeadline = timerDeadline
        let keepFullscreen = fullscreen
        app.openRoom(next)
        if let active = app.session {
            active.fullscreen = keepFullscreen
            if let remainingDeadline {
                let secs = max(1, remainingDeadline.timeIntervalSinceNow)
                active.scheduleTimer(seconds: secs)
            }
        }
    }

    public func updateInteractiveChat(showChat: Bool, superChatOnly: Bool, inPip: Bool) {
        self.showChatPanel = showChat
        self.superChatOnly = superChatOnly
        danmaku.setChatListening(
            showChat: !inPip && showChat,
            superChatOnly: !inPip && superChatOnly
        )
        if inPip && app.settings.hidePipDanmaku {
            danmaku.clearSprites()
        }
    }

    public func loadKeywords() async {
        if let words = try? await app.library.keywords(), !closed {
            blockedWords = words
            danmaku.configure(
                enabled: app.settings.danmakuEnabled,
                settings: app.settings.danmaku,
                blockedWords: words
            )
        }
    }

    public func toggleDanmaku() {
        app.settings.danmakuEnabled.toggle()
        danmaku.configure(
            enabled: app.settings.danmakuEnabled,
            settings: app.settings.danmaku,
            blockedWords: blockedWords
        )
    }

    public func applyDanmakuSettings(_ next: DanmakuSettings) {
        app.settings.danmaku = next
        danmaku.configure(
            enabled: app.settings.danmakuEnabled,
            settings: next,
            blockedWords: blockedWords
        )
    }

    public func togglePlayback() {
        switch player.phase {
        case .paused:
            player.resume()
        case .failed:
            refresh()
        default:
            player.pause()
        }
    }

    public func selectQuality(index: Int) {
        guard let currentEntry = entry, let ticket = currentEntry.ticket,
              currentEntry.qualities.indices.contains(index) else { return }
        let qid = currentEntry.qualities[index].id
        statusOverride = "正在切换画质"
        Task {
            do {
                let updated = try await requestSlot.run { req in
                    try req.selectQuality(ticket: ticket, qualityId: qid)
                }
                guard !closed else { return }
                statusOverride = nil
                applyEntry(updated, selectedQualityId: qid, sameRoom: true)
            } catch let error as LiveError {
                guard !closed else { return }
                statusOverride = nil
                if error != .Cancelled {
                    app.notice(error.publicMessage)
                }
            } catch {
                guard !closed else { return }
                statusOverride = nil
                app.notice(error.userFacingMessage)
            }
        }
    }

    public func selectSource(index: Int) {
        guard let currentEntry = entry, let ticket = currentEntry.ticket,
              currentEntry.sources.indices.contains(index) else { return }
        requestSlot.cancel()
        sourceIndex = index
        player.play(
            ticket: ticket,
            sourceIndex: index,
            sourceCount: currentEntry.sources.count,
            sameRoom: true,
            bufferProfile: app.settings.bufferProfile
        )
    }

    public func toggleFollow() {
        guard let current = room, !closed, !savingFollow else { return }
        let targetState = !followed
        savingFollow = true
        Task {
            do {
                try await app.library.setFollow(room: current, enabled: targetState)
                if !closed {
                    followed = targetState
                    app.markFollowChanged()
                    app.notice(targetState ? "已关注" : "已取消关注")
                }
            } catch {
                if !closed { app.notice(error.userFacingMessage) }
            }
            savingFollow = false
        }
    }

    public func setListening(_ enabled: Bool) {
        guard !closed else { return }
        listening = enabled
        if enabled {
            player.audioSession.activate()
            app.notice("已开启后台听直播")
        } else {
            player.setAudioOnly(false)
            app.notice("已关闭后台听直播")
        }
    }

    public func setTimer(minutes: Int) {
        guard !closed else { return }
        if minutes <= 0 {
            timerTask?.cancel()
            timerTask = nil
            timerDeadline = nil
            showTimerExtensionAlert = false
            return
        }
        let clamped = min(max(minutes, 1), 1439)
        app.settings.roomTimerMinutes = clamped
        scheduleTimer(seconds: TimeInterval(clamped * 60))
    }

    public func extendTimer(minutes: Int = 10) {
        guard let deadline = timerDeadline else { return }
        let remaining = max(0, deadline.timeIntervalSinceNow)
        scheduleTimer(seconds: remaining + TimeInterval(minutes * 60))
        showTimerExtensionAlert = false
    }

    public func captureScreenshot() async -> (savedToPhotos: Bool, image: UIImage?) {
        guard let image = await player.engine.snapshotter.captureLatestImage() else {
            app.notice("暂无可用画面")
            return (false, nil)
        }
        let saved = await FrameSnapshotter.saveToPhotos(image)
        if saved {
            app.notice("已保存截图至相册")
            return (true, nil)
        } else {
            return (false, image)
        }
    }

    public func copyStreamLink() {
        guard let ticket = entry?.ticket else {
            app.notice("暂无可复制的线路")
            return
        }
        let idx = Int32(sourceIndex)
        let ok = (try? ticket.copyLink(index: idx, clipboard: IOSLinkClipboard())) ?? false
        app.notice(ok ? "播放直链已复制，请勿公开转发" : "线路过期或复制失败，请重新获取")
    }

    public func playbackSummary() -> String {
        let diag = player.diagnostics
        let rec = player.recoveryStats
        var lines: [String] = [
            "Simple Live \(app.updates.versionName)",
            "播放状态　\(player.phase.rawValue.uppercased())",
        ]
        if room != nil && entry?.ticket == nil {
            lines.append(openProblem ?? "尚未取得播放线路")
            return lines.joined(separator: "\n")
        }
        if let container = diag.container { lines.append("容器格式　\(container)") }
        lines.append("线路　\(sourceIndex + 1)　尝试 \(player.attempt) 次")
        if let codec = diag.videoCodec { lines.append("视频格式　\(codec)") }
        if let w = diag.width, let h = diag.height { lines.append("分辨率　\(w) × \(h)") }
        if let fps = diag.packetFps, fps > 0 { lines.append("视频包速　\(Int(fps)) FPS") }
        if let sr = diag.sampleRateHz { lines.append("音频采样率　\(sr) Hz") }
        if let ch = diag.channels { lines.append("声道数　\(ch)") }
        if let ff = diag.firstFrameMs { lines.append("首帧渲染　\(ff) ms") }
        if let bufferedMs = diag.bufferedMs { lines.append("当前缓冲　\(bufferedMs) ms") }
        if let rate = diag.playbackRate { lines.append(String(format: "播放速率　%.2f×", rate)) }
        if diag.droppedFrames > 0 { lines.append("丢帧　\(diag.droppedFrames)") }
        lines.append("接收数据　\(diag.receivedBytes / 1024) KiB")
        lines.append("重试 \(rec.automaticRetries) 次　换线 \(rec.sourceFallbacks) 次　降档 \(rec.qualityFallbacks) 次")
        if let last = rec.lastFailure {
            lines.append("最近故障　\(last.stage.rawValue) / \(last.reason.rawValue)")
        }
        return lines.joined(separator: "\n")
    }

    public func handleBackground() {
        guard !closed else { return }
        isBackgrounded = true
        syncIdleTimer()
        let keep = listening || app.settings.autoListen
        if keep && !listening {
            listening = true
        }
        player.handleBackground(keepListening: keep)
        danmaku.clearSprites()
    }

    public func handleForeground() {
        guard !closed else { return }
        isBackgrounded = false
        if let deadline = timerDeadline, deadline <= Date() {
            app.closeRoom(self)
            return
        }
        player.handleForeground()
        syncIdleTimer()
    }

    public func close() {
        guard !closed else { return }
        closed = true
        UIApplication.shared.isIdleTimerDisabled = false
        timerTask?.cancel()
        timerTask = nil
        cancelAutoSwitch()
        pathMonitor.cancel()
        requestSlot.cancel()
        danmaku.stop()
        player.close()
        app.diagnostics.recordStop()
        entry = nil
    }

    private func syncIdleTimer() {
        guard !closed, !isBackgrounded else {
            UIApplication.shared.isIdleTimerDisabled = false
            return
        }
        switch player.phase {
        case .preparing, .playing, .buffering, .recovering:
            UIApplication.shared.isIdleTimerDisabled = true
        case .idle, .paused, .suspended, .failed:
            UIApplication.shared.isIdleTimerDisabled = false
        }
    }

    // MARK: - Private

    private func resolveRoom(preferredQualityId: String?, isQualitySwitch: Bool) {
        if let demo = demoFilename {
            #if SIMPLE_LIVE_DEBUG_DEMO
            player.playDemo(filename: demo, bufferProfile: app.settings.bufferProfile)
            danmaku.startDemo(rate: 5)
            #endif
            return
        }
        guard let target = room else { return }
        statusOverride = isQualitySwitch ? "正在切换画质" : "正在进入直播间"
        openProblem = nil

        let preferredLevel = isCellular ? app.settings.cellularQuality : app.settings.defaultQuality

        Task {
            do {
                let opened = try await requestSlot.run { req -> (RoomEntry, String?) in
                    let base = try req.openRoom(site: target.site, id: target.id)
                    guard let ticket = base.ticket else {
                        return (base, nil)
                    }
                    let wanted = preferredQualityId ?? preferredLevel.choose(
                        site: base.room.site,
                        qualityIds: base.qualities.map(\.id),
                        lowerLookup: { site, cur, all in
                            lowerPlaybackQuality(site: site, current: cur, qualities: all)
                        }
                    )
                    if let wanted, let idx = base.qualities.firstIndex(where: { $0.id == wanted }), idx > 0 {
                        let switched = try req.selectQuality(ticket: ticket, qualityId: wanted)
                        return (switched, wanted)
                    }
                    return (base, base.qualities.first?.id)
                }
                guard !closed else { return }
                statusOverride = nil
                applyEntry(opened.0, selectedQualityId: opened.1, sameRoom: isQualitySwitch)
            } catch let error as LiveError {
                guard !closed, error != .Cancelled else { return }
                app.diagnostics.recordLoadFailed()
                statusOverride = error.publicMessage
                openProblem = error.publicMessage
                if error == .Offline {
                    maybeAutoSwitchOnOffline()
                }
            } catch {
                guard !closed else { return }
                app.diagnostics.recordLoadFailed()
                statusOverride = error.userFacingMessage
                openProblem = statusOverride
            }
        }
    }

    private func applyEntry(_ result: RoomEntry, selectedQualityId: String?, sameRoom: Bool) {
        room = result.room
        entry = result
        qualityIndex = result.qualities.firstIndex(where: { $0.id == selectedQualityId }) ?? 0
        sourceIndex = 0
        player.configureMetadata(title: result.room.displayTitle, artist: result.room.displayName)
        Task {
            await readFollowStatus(result.room)
        }
        guard let ticket = result.ticket else {
            openProblem = "请在原站完成验证"
            statusOverride = openProblem
            return
        }
        let nowSec = Int64(Date().timeIntervalSince1970)
        if let started = ticket.liveStartedAt(), (946_684_800...nowSec).contains(started) {
            liveStartedAt = started
        } else {
            liveStartedAt = nil
        }
        introduction = ticket.introduction()
        player.play(
            ticket: ticket,
            sourceIndex: 0,
            sourceCount: result.sources.count,
            sameRoom: sameRoom,
            bufferProfile: app.settings.bufferProfile
        )
        danmaku.setChatListening(
            showChat: showChatPanel,
            superChatOnly: superChatOnly
        )
        danmaku.start(ticket: ticket)
    }

    private func readFollowStatus(_ current: RoomInfo) async {
        let value = (try? await app.library.isFollowed(site: current.site, id: current.id)) ?? false
        if !closed && room?.roomKey == current.roomKey {
            followed = value
        }
    }

    private func handleFirstPlaying() {
        if let room, !loggedWatch {
            loggedWatch = true
            Task {
                try? await app.library.recordWatch(room: room)
            }
        }
        if app.settings.autoListen && !listening {
            listening = true
            player.audioSession.activate()
        }
    }

    private func tryLowerQuality() -> Bool {
        guard let currentEntry = entry, let ticket = currentEntry.ticket,
              currentEntry.qualities.indices.contains(qualityIndex) else { return false }
        let activeId = currentEntry.qualities[qualityIndex].id
        guard let nextId = lowerPlaybackQuality(
            site: currentEntry.room.site,
            current: activeId,
            qualities: currentEntry.qualities.map(\.id)
        ) else { return false }
        Task {
            do {
                let updated = try await requestSlot.run { req in
                    try req.selectQuality(ticket: ticket, qualityId: nextId)
                }
                guard !closed else { return }
                applyEntry(updated, selectedQualityId: nextId, sameRoom: true)
            } catch {
                guard !closed else { return }
                statusOverride = error.userFacingMessage
            }
        }
        return true
    }

    private func cancelAutoSwitch() {
        autoSwitchTask?.cancel()
        autoSwitchTask = nil
    }

    private func scheduleAutoSwitch() {
        cancelAutoSwitch()
        let minutes = app.settings.autoSwitchInterval.rawValue
        guard minutes > 0, demoFilename == nil, !closed, isPlaying else { return }
        autoSwitchTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(minutes) * 60_000_000_000)
            guard !Task.isCancelled, let self, !self.closed, self.isPlaying else { return }
            await self.autoSwitchToNext(prefix: "已自动切换至下一个直播间")
        }
    }

    private func maybeAutoSwitchOnOffline() {
        guard app.settings.autoSwitchOnOffline, demoFilename == nil, !closed, let current = room else { return }
        guard autoSwitchCheckedKey != current.roomKey else { return }
        autoSwitchCheckedKey = current.roomKey
        Task { [weak self] in
            let stillLive = try? await FFIWork.run {
                let req = SiteRequest()
                return try req.liveStatus(site: current.site, id: current.id)
            }
            guard let self, !self.closed, self.room?.roomKey == current.roomKey, stillLive == false else { return }
            await self.autoSwitchToNext(prefix: "当前主播已下播，已自动切换")
        }
    }

    private func autoSwitchToNext(prefix: String) async {
        guard let current = room, !closed else { return }
        let favorites = (try? await app.library.favorites()) ?? []
        let next: RoomInfo?
        do {
            next = try await FFIWork.run { () -> RoomInfo? in
                let req = SiteRequest()
                for candidate in favorites where candidate.roomKey != current.roomKey {
                    if (try? req.liveStatus(site: candidate.site, id: candidate.id)) == true {
                        return candidate
                    }
                }
                return nil
            }
        } catch {
            next = nil
        }
        guard !closed, room?.roomKey == current.roomKey else { return }
        if let next {
            app.notice("\(prefix)：\(next.displayName)")
            switchRoom(next)
        } else {
            app.notice("暂无其他开播的关注直播间")
        }
    }

    private func refreshExpiredOnce() {
        guard !autoExpiredRefreshed else { return }
        autoExpiredRefreshed = true
        let qid = entry?.qualities.indices.contains(qualityIndex) == true
            ? entry?.qualities[qualityIndex].id
            : nil
        resolveRoom(preferredQualityId: qid, isQualitySwitch: false)
    }

    private func scheduleTimer(seconds: TimeInterval) {
        timerTask?.cancel()
        let deadline = Date().addingTimeInterval(seconds)
        timerDeadline = deadline
        showTimerExtensionAlert = false

        timerTask = Task { [weak self] in
            while !Task.isCancelled {
                guard let self, !self.closed else { return }
                let left = deadline.timeIntervalSinceNow
                if left <= 0 {
                    self.app.closeRoom(self)
                    return
                }
                if left <= 10 {
                    self.timerRemainingSeconds = max(1, Int(ceil(left)))
                    self.showTimerExtensionAlert = true
                    try? await Task.sleep(nanoseconds: 1_000_000_000)
                } else {
                    self.showTimerExtensionAlert = false
                    let waitSecs = min(left - 10, 30)
                    try? await Task.sleep(nanoseconds: UInt64(max(0.2, waitSecs) * 1_000_000_000))
                }
            }
        }
    }
}

private final class IOSLinkClipboard: LinkClipboard, @unchecked Sendable {
    func writeLink(value: String) -> Bool {
        DispatchQueue.main.sync {
            FormattingHelpers.copySensitiveString(value, expireAfter: 120)
        }
        return true
    }
}
