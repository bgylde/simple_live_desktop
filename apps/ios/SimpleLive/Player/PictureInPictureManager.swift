import AVKit
import Foundation

@MainActor
public final class PictureInPictureManager: NSObject, AVPictureInPictureControllerDelegate, AVPictureInPictureSampleBufferPlaybackDelegate {
    private var controller: AVPictureInPictureController?
    private var playingState = false

    public var isSupported: Bool {
        AVPictureInPictureController.isPictureInPictureSupported()
    }

    public var isActive: Bool = false {
        didSet { onActiveChanged?(isActive) }
    }

    public var onActiveChanged: ((Bool) -> Void)?
    public var onSetPlaying: ((Bool) -> Void)?
    public var onRestoreUI: (() -> Void)?

    public func attach(to layer: AVSampleBufferDisplayLayer) {
        guard isSupported else { return }
        if controller != nil { return }
        let source = AVPictureInPictureController.ContentSource(
            sampleBufferDisplayLayer: layer,
            playbackDelegate: self
        )
        let pip = AVPictureInPictureController(contentSource: source)
        pip.delegate = self
        pip.canStartPictureInPictureAutomaticallyFromInline = false
        controller = pip
    }

    public func detach() {
        if let controller, controller.isPictureInPictureActive {
            controller.stopPictureInPicture()
        }
        controller = nil
        isActive = false
    }

    public func updatePlaying(_ playing: Bool) {
        playingState = playing
        controller?.invalidatePlaybackState()
    }

    public func start() {
        guard let controller, controller.isPictureInPicturePossible else { return }
        controller.startPictureInPicture()
    }

    public func stop() {
        guard let controller, controller.isPictureInPictureActive else { return }
        controller.stopPictureInPicture()
    }

    // MARK: - AVPictureInPictureControllerDelegate

    public nonisolated func pictureInPictureControllerWillStartPictureInPicture(_ pictureInPictureController: AVPictureInPictureController) {
        Task { @MainActor in self.isActive = true }
    }

    public nonisolated func pictureInPictureControllerDidStopPictureInPicture(_ pictureInPictureController: AVPictureInPictureController) {
        Task { @MainActor in self.isActive = false }
    }

    public nonisolated func pictureInPictureController(
        _ pictureInPictureController: AVPictureInPictureController,
        restoreUserInterfaceForPictureInPictureStopWithCompletionHandler completionHandler: @escaping (Bool) -> Void
    ) {
        Task { @MainActor in
            self.onRestoreUI?()
            completionHandler(true)
        }
    }

    // MARK: - AVPictureInPictureSampleBufferPlaybackDelegate

    public nonisolated func pictureInPictureController(
        _ pictureInPictureController: AVPictureInPictureController,
        setPlaying playing: Bool
    ) {
        Task { @MainActor in self.onSetPlaying?(playing) }
    }

    public nonisolated func pictureInPictureControllerTimeRangeForPlayback(
        _ pictureInPictureController: AVPictureInPictureController
    ) -> CMTimeRange {
        CMTimeRange(start: .negativeInfinity, duration: .positiveInfinity)
    }

    public nonisolated func pictureInPictureControllerIsPlaybackPaused(
        _ pictureInPictureController: AVPictureInPictureController
    ) -> Bool {
        MainActor.assumeIsolated { !playingState }
    }

    public nonisolated func pictureInPictureController(
        _ pictureInPictureController: AVPictureInPictureController,
        didTransitionToRenderSize newRenderSize: CMVideoDimensions
    ) {}

    public nonisolated func pictureInPictureController(
        _ pictureInPictureController: AVPictureInPictureController,
        skipByInterval skipInterval: CMTime,
        completion completionHandler: @escaping () -> Void
    ) {
        completionHandler()
    }
}
