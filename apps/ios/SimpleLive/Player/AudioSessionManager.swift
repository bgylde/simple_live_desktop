import AVFoundation
import MediaPlayer
import UIKit

@MainActor
public final class AudioSessionManager {
    public var onInterruptionPause: (() -> Void)?
    public var onInterruptionResume: (() -> Void)?
    public var onRemotePlay: (() -> Void)?
    public var onRemotePause: (() -> Void)?

    private nonisolated static let sessionQueue = DispatchQueue(label: "com.simplelive.audiosession", qos: .userInitiated)
    private nonisolated(unsafe) static var sessionActive = false
    private var active = false
    private var generation: UInt64 = 0
    private var commandsInstalled = false
    private var observers: [NSObjectProtocol] = []

    public init() {}

    deinit {
        let center = NotificationCenter.default
        for observer in observers {
            center.removeObserver(observer)
        }
    }

    public func activate() {
        active = true
        generation &+= 1
        installObserversIfNeeded()
        installRemoteCommandsIfNeeded()
        let token = generation
        Self.sessionQueue.async { [weak self] in
            let ok = Self.ensureSessionActiveOnQueue()
            if !ok {
                Task { @MainActor [weak self] in
                    guard let self, self.generation == token else { return }
                    self.active = false
                }
            }
        }
    }

    public func activateAsync() async {
        active = true
        generation &+= 1
        installObserversIfNeeded()
        installRemoteCommandsIfNeeded()
        let token = generation
        let ok = await withCheckedContinuation { (continuation: CheckedContinuation<Bool, Never>) in
            Self.sessionQueue.async {
                continuation.resume(returning: Self.ensureSessionActiveOnQueue())
            }
        }
        if !ok && generation == token {
            active = false
        }
    }

    /// Blocking activation helper strictly for dedicated background stream reader queues.
    public nonisolated func activateOnSessionQueueSync() -> Bool {
        let sem = DispatchSemaphore(value: 0)
        var ok = false
        Self.sessionQueue.async {
            ok = Self.ensureSessionActiveOnQueue()
            sem.signal()
        }
        _ = sem.wait(timeout: .now() + 2.0)
        return ok
    }

    private nonisolated static func ensureSessionActiveOnQueue() -> Bool {
        if sessionActive {
            return true
        }
        let session = AVAudioSession.sharedInstance()
        do {
            try session.setCategory(.playback, mode: .moviePlayback, options: [])
            try? session.setPreferredIOBufferDuration(0.02)
            try session.setActive(true)
            sessionActive = true
            return true
        } catch {
            sessionActive = false
            return false
        }
    }

    public func deactivate() {
        guard active else { return }
        active = false
        generation &+= 1
        MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
        Self.sessionQueue.async {
            Self.sessionActive = false
            try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        }
    }

    public func updateNowPlaying(title: String, artist: String, isPlaying: Bool) {
        guard active else { return }
        var info: [String: Any] = [
            MPMediaItemPropertyTitle: title,
            MPMediaItemPropertyArtist: artist,
            MPNowPlayingInfoPropertyIsLiveStream: true,
            MPNowPlayingInfoPropertyPlaybackRate: isPlaying ? 1.0 : 0.0,
        ]
        if let logo = UIImage(named: "Logo") {
            let artwork = MPMediaItemArtwork(boundsSize: logo.size) { _ in logo }
            info[MPMediaItemPropertyArtwork] = artwork
        }
        MPNowPlayingInfoCenter.default().nowPlayingInfo = info
    }

    private func installObserversIfNeeded() {
        guard observers.isEmpty else { return }
        let center = NotificationCenter.default

        observers.append(center.addObserver(
            forName: AVAudioSession.interruptionNotification,
            object: nil,
            queue: .main
        ) { [weak self] notification in
            guard let self,
                  let typeRaw = notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
                  let type = AVAudioSession.InterruptionType(rawValue: typeRaw) else { return }
            Task { @MainActor in
                switch type {
                case .began:
                    self.onInterruptionPause?()
                case .ended:
                    let optsRaw = notification.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0
                    let opts = AVAudioSession.InterruptionOptions(rawValue: optsRaw)
                    if opts.contains(.shouldResume) {
                        self.onInterruptionResume?()
                    }
                @unknown default:
                    break
                }
            }
        })

        observers.append(center.addObserver(
            forName: AVAudioSession.routeChangeNotification,
            object: nil,
            queue: .main
        ) { [weak self] notification in
            guard let self,
                  let reasonRaw = notification.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt,
                  let reason = AVAudioSession.RouteChangeReason(rawValue: reasonRaw),
                  reason == .oldDeviceUnavailable else { return }
            Task { @MainActor in
                self.onInterruptionPause?()
            }
        })
    }

    private func installRemoteCommandsIfNeeded() {
        guard !commandsInstalled else { return }
        commandsInstalled = true
        let center = MPRemoteCommandCenter.shared()
        center.playCommand.isEnabled = true
        center.pauseCommand.isEnabled = true
        center.togglePlayPauseCommand.isEnabled = true
        center.nextTrackCommand.isEnabled = false
        center.previousTrackCommand.isEnabled = false
        center.changePlaybackPositionCommand.isEnabled = false

        center.playCommand.addTarget { [weak self] _ in
            Task { @MainActor in self?.onRemotePlay?() }
            return .success
        }
        center.pauseCommand.addTarget { [weak self] _ in
            Task { @MainActor in self?.onRemotePause?() }
            return .success
        }
        center.togglePlayPauseCommand.addTarget { [weak self] _ in
            Task { @MainActor in self?.onRemotePause?() }
            return .success
        }
    }
}
