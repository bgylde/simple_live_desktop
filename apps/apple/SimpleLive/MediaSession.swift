import AVFoundation
import AVKit
import Combine
import Foundation
import MediaPlayer

/// 仅在直播时钟启动后接管系统按键。样例的播放控制继续由 AVKit 管理。
@MainActor
final class RoomMediaCommands: ObservableObject {
    enum Command { case play, pause, toggle }
    let events = PassthroughSubject<Command, Never>()
    private var targets: [(MPRemoteCommand, Any, Bool)] = []
    private var binding: UUID?

    func update(playing: Bool) {
        if binding == nil {
            guard playing else { return }
            let id = UUID()
            binding = id
            let center = MPRemoteCommandCenter.shared()
            func bind(_ target: MPRemoteCommand, _ command: Command) {
                let enabled = target.isEnabled
                let token = target.addTarget { [weak self] _ in
                    Task { @MainActor in
                        guard let self, self.binding == id else { return }
                        self.events.send(command)
                    }
                    return .success
                }
                target.isEnabled = true
                targets.append((target, token, enabled))
            }
            bind(center.playCommand, .play)
            bind(center.pauseCommand, .pause)
            bind(center.togglePlayPauseCommand, .toggle)
        }
        // 锁屏只显示应用名，避免公开用户正在观看的房间。
        MPNowPlayingInfoCenter.default().nowPlayingInfo = [
            MPMediaItemPropertyTitle: "Simple Live",
            MPNowPlayingInfoPropertyIsLiveStream: true,
            MPNowPlayingInfoPropertyPlaybackRate: playing ? 1.0 : 0.0,
        ]
    }

    func clear() {
        guard binding != nil else { return }
        binding = nil
        for (target, token, enabled) in targets {
            target.removeTarget(token)
            target.isEnabled = enabled
        }
        targets.removeAll()
        MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
    }
}

/// 每次 HLS 播放独占控制器和观察者，窗口变化只调整尺寸。媒体服务重置后由用户重新发起。
@MainActor
final class MediaSession: NSObject, ObservableObject, AVPlayerViewControllerDelegate {
    @Published private(set) var controller: AVPlayerViewController?
    @Published private var lifecycle = MediaLifecycle()
    var servicesAvailable: Bool { lifecycle.available }
    private var player: AVPlayer? { controller?.player }
    private var audio: AVAudioSession { AVAudioSession.sharedInstance() }
    private var observations: [NSKeyValueObservation] = []
    private var startedAt: TimeInterval?
    private var inBackground = false
    private var pictureDeadline: Task<Void, Never>?

    var loaded: Bool { controller != nil }
    @Published private(set) var movie: SampleMovie?
    private var localFrame: NSKeyValueObservation?
    #if DEBUG
    let fixture = Bundle.main.url(forResource: "demo", withExtension: "flv", subdirectory: "DemoMedia")
    #else
    let fixture: URL? = nil
    #endif
    @Published private(set) var playing = false
    var canPreventResume: Bool { lifecycle.interruption == .interrupted }
    var inPiP: Bool { lifecycle.picture != .inline }
    @Published private(set) var firstFrameMs: Int?
    @Published private(set) var message = "点按播放以连接样例"
    @Published var backgroundAudio = false {
        didSet {
            player?.audiovisualBackgroundPlaybackPolicy = backgroundAudio ? .continuesIfPossible : .automatic
            checkBackground()
        }
    }

    // 仅使用固定测试源。不得把需 Cookie、签名或特定请求头的站点地址交给系统或页面。
    static let local: Bool = {
        #if DEBUG && targetEnvironment(simulator)
        return ProcessInfo.processInfo.environment["SIMPLE_LIVE_LOCAL_HLS"] == "1"
        #else
        return false
        #endif
    }()
    let title = MediaSession.local ? "合成 AVC / AAC" : "Apple Bip Bop"

    func start() {
        guard servicesAvailable, !loaded, movie == nil, !inBackground else { return }
        let source = Self.local ? "http://localhost:8765/demo.m3u8"
            : "https://devstreaming-cdn.apple.com/videos/streaming/examples/bipbop_4x3/bipbop_4x3_variant.m3u8"
        guard let url = URL(string: source) else { return }
        let item = AVPlayerItem(url: url)
        item.nowPlayingInfo = [MPMediaItemPropertyTitle: title]
        let player = AVPlayer()
        let controller = AVPlayerViewController()
        self.controller = controller
        player.audiovisualBackgroundPlaybackPolicy = backgroundAudio ? .continuesIfPossible : .automatic
        controller.player = player
        controller.delegate = self
        controller.allowsPictureInPicturePlayback = AVPictureInPictureController.isPictureInPictureSupported()
        controller.canStartPictureInPictureAutomaticallyFromInline = false
        controller.updatesNowPlayingInfoCenter = true
        observations = [
            controller.observe(\.isReadyForDisplay, options: [.new]) { [weak self] source, _ in
                Task { @MainActor in
                    guard let self, self.controller === source else { return }
                    self.markFirstFrame()
                }
            },
            player.observe(\.timeControlStatus, options: [.new]) { [weak self] source, _ in
                Task { @MainActor in
                    guard let self, self.player === source else { return }
                    self.refreshStatus()
                }
            },
            item.observe(\.status, options: [.new]) { [weak self] source, _ in
                Task { @MainActor in
                    guard let self, self.player?.currentItem === source else { return }
                    self.refreshStatus()
                }
            },
        ]
        message = "等待视频"
        firstFrameMs = nil
        startedAt = ProcessInfo.processInfo.systemUptime
        player.replaceCurrentItem(with: item)
        play()
    }

    func startFixture() {
        guard servicesAvailable, let fixture, !loaded, movie == nil, !inBackground else { return }
        startMovie(url: fixture, stream: nil)
    }

    func startLive(ticket: PlaybackTicket, index: Int, volume: Double) {
        guard servicesAvailable, !loaded, !inBackground else { return }
        stop()
        do {
            let stream = try ticket.reader(index: Int32(index))
            startMovie(url: nil, stream: stream, volume: volume)
        } catch {
            message = liveMessage(error)
        }
    }

    private func startMovie(url: URL?, stream: StreamReader?, volume: Double = 1) {
        do {
            try audio.setCategory(.playback, mode: .moviePlayback)
            try audio.setActive(true)
        } catch {
            message = "无法启动音频，请稍后重试"
            return
        }
        let live = stream != nil
        let next = SampleMovie(stream: stream, onStart: { [weak self] active in
            guard let self, self.movie === active else { return }
            self.playing = true
            self.message = live ? "直播播放中" : "本地样例 · 前台播放"
        }) { [weak self] finished, status in
            guard let self, self.movie === finished else { return }
            self.localFrame = nil
            self.playing = false
            self.movie = nil
            self.message = status
            try? self.audio.setActive(false, options: .notifyOthersOnDeactivation)
        }
        next.setVolume(volume)
        movie = next
        firstFrameMs = nil
        message = live ? "正在连接直播线路…" : "正在加载本地样例…"
        if live {
            DispatchQueue.main.asyncAfter(deadline: .now() + 18) { [weak self, weak next] in
                guard let self, self.movie === next, next != nil, !self.playing else { return }
                self.stop("直播起播超时，请更换线路")
            }
        }
        if #available(iOS 17.4, *) {
            let start = ProcessInfo.processInfo.systemUptime
            localFrame = next.layer.observe(\.isReadyForDisplay, options: [.new]) { [weak self, weak next] _, _ in
                Task { @MainActor in
                    guard let self, let next, self.movie === next, next.layer.isReadyForDisplay,
                          self.firstFrameMs == nil else { return }
                    self.firstFrameMs = Int((ProcessInfo.processInfo.systemUptime - start) * 1000)
                }
            }
        }
        next.start(url: url)
    }

    deinit {
        pictureDeadline?.cancel()
        movie?.stop("已停止")
    }

    private func play() {
        guard servicesAvailable, let player, lifecycle.interruption == .open else { return }
        do {
            try audio.setCategory(.playback, mode: .moviePlayback)
            try audio.setActive(true)
            player.play()
        } catch {
            stop("无法启动音频，请稍后重试")
        }
    }

    private func markFirstFrame() {
        guard let controller, controller.isReadyForDisplay, let startedAt else { return }
        firstFrameMs = Int((ProcessInfo.processInfo.systemUptime - startedAt) * 1000)
        self.startedAt = nil
    }

    private func refreshStatus() {
        guard let player else { return }
        if player.currentItem?.status == .failed {
            stop("样例暂不可用，请核对连接后重试")
            return
        }
        guard lifecycle.interruption == .open else {
            if player.timeControlStatus != .paused { player.pause() }
            return
        }
        playing = player.timeControlStatus == .playing
        message = playing ? "播放中" : player.timeControlStatus == .paused ? "已暂停" : "等待视频"
    }

    func stop(_ reason: String = "已停止") {
        release(reason, deactivate: true)
    }

    private func release(_ reason: String, deactivate: Bool) {
        guard movie != nil || loaded else { return }
        message = reason
        playing = false
        if let movie {
            self.movie = nil
            localFrame = nil
            movie.stop(reason)
        } else if let old = controller {
            old.delegate = nil
            controller = nil
            observations.removeAll()
            pictureDeadline?.cancel()
            pictureDeadline = nil
            lifecycle = MediaLifecycle()
            startedAt = nil
            old.player?.pause()
            old.player?.replaceCurrentItem(with: nil)
            old.player = nil
        }
        if deactivate && servicesAvailable {
            try? audio.setActive(false, options: .notifyOthersOnDeactivation)
        }
    }

    /// 重置通知可以单独到达。废弃现有渲染器和控制器，下次用户点击时再申请新的音频会话。
    func mediaServices(restored: Bool) {
        let reason = restored ? "媒体服务已重置，请重新播放" : "媒体服务暂不可用"
        release(reason, deactivate: false)
        firstFrameMs = nil
        lifecycle.mediaServices(restored: restored)
        message = reason
    }

    func background(_ value: Bool) {
        inBackground = value
        if !value { transition(.foreground) }
        checkBackground()
    }

    private func checkBackground() {
        let retain = lifecycle.picture.retainsPlayback(background: inBackground, audio: backgroundAudio)
        if (inBackground && movie != nil) || !retain {
            stop("已在后台停止")
        }
    }

    func keepPaused() {
        guard let player else { return }
        lifecycle.keepPaused()
        player.pause()
        playing = false
        message = "已暂停"
    }

    func interruption(_ notification: Notification) {
        guard let info = notification.userInfo,
              let type = info[AVAudioSessionInterruptionTypeKey] as? UInt else { return }
        if movie != nil && type == AVAudioSession.InterruptionType.began.rawValue {
            stop("音频中断，已停止播放")
        }
        guard let player else { return }
        if type == AVAudioSession.InterruptionType.began.rawValue {
            guard lifecycle.interruption == .open else { return }
            lifecycle.begin(reportedPlaying: playing, playerPlaying: player.timeControlStatus == .playing)
            playing = false
            player.pause()
            message = "音频中断"
        } else if type == AVAudioSession.InterruptionType.ended.rawValue && lifecycle.interruption != .open {
            let raw = info[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0
            let allowed = AVAudioSession.InterruptionOptions(rawValue: raw).contains(.shouldResume)
            if lifecycle.end(allowed: allowed, background: inBackground, audio: backgroundAudio) {
                play()
            } else {
                player.pause()
            }
            refreshStatus()
        }
    }

    func routeChange(_ notification: Notification) {
        guard let raw = notification.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt,
              raw == AVAudioSession.RouteChangeReason.oldDeviceUnavailable.rawValue else { return }
        if movie != nil { stop("音频设备已断开") }
        guard loaded else { return }
        keepPaused()
        message = "音频设备已断开"
    }

    func itemEnded(_ notification: Notification) {
        guard let item = notification.object as? AVPlayerItem, item === player?.currentItem else { return }
        stop(notification.name == .AVPlayerItemDidPlayToEndTime ? "播放结束" : "播放中断，请重试")
    }

    private func transition(_ event: HLSPicture.Event) {
        guard let controller else { return }
        let next = lifecycle.picture.next(event)
        guard next != lifecycle.picture else { return }
        lifecycle.picture = next
        pictureDeadline?.cancel()
        pictureDeadline = nil
        if next.needsDeadline {
            // 启动或还原未收到系统回调时，普通后台不能一直保留播放项。
            pictureDeadline = Task { @MainActor [weak self, weak controller] in
                do { try await Task.sleep(for: .seconds(5)) } catch { return }
                guard !Task.isCancelled, let self, let controller, self.controller === controller,
                      self.lifecycle.picture == next else { return }
                self.transition(.timeout)
            }
        }
        checkBackground()
    }

    func playerViewControllerWillStartPictureInPicture(_ playerViewController: AVPlayerViewController) {
        guard controller === playerViewController else { return }
        transition(.begin)
    }

    func playerViewControllerDidStartPictureInPicture(_ playerViewController: AVPlayerViewController) {
        guard controller === playerViewController else { return }
        transition(.started)
    }

    func playerViewControllerDidStopPictureInPicture(_ playerViewController: AVPlayerViewController) {
        guard controller === playerViewController else { return }
        transition(.stopped)
    }

    func playerViewController(_ playerViewController: AVPlayerViewController,
                              failedToStartPictureInPictureWithError error: Error) {
        guard controller === playerViewController else { return }
        transition(.failed)
    }

    func playerViewController(_ playerViewController: AVPlayerViewController,
                              restoreUserInterfaceForPictureInPictureStopWithCompletionHandler completionHandler: @escaping (Bool) -> Void) {
        guard controller === playerViewController, playerViewController.parent != nil,
              lifecycle.picture == .active || lifecycle.picture == .restoring else {
            completionHandler(false)
            return
        }
        if inBackground { transition(.restore) }
        completionHandler(true)
    }
}
