import UIKit

/// Centralizes interface orientation policy across iPhone, iPad, and iPhone Duo.
@MainActor
public final class OrientationController {
    public static let shared = OrientationController()

    public private(set) var supportedMask: UIInterfaceOrientationMask = .portrait
    private var inRoom = false
    private var fullscreenForced = false
    private var settledInPortrait = true
    private var isWideOrDuo = false
    private var relaxTask: Task<Void, Never>?

    private init() {
        refreshMask()
    }

    /// Pure, deterministic orientation policy tested directly across phone, tablet, and Duo states.
    public static func resolvedMask(
        isPhone: Bool,
        isWideOrDuo: Bool,
        inRoom: Bool,
        fullscreenForced: Bool,
        settledInPortrait: Bool
    ) -> UIInterfaceOrientationMask {
        if !isPhone || isWideOrDuo {
            return .all
        }
        if !inRoom {
            return .portrait
        }
        if fullscreenForced {
            return .landscape
        }
        if !settledInPortrait {
            return .portrait
        }
        return .allButUpsideDown
    }

    private var isPhone: Bool {
        UIDevice.current.userInterfaceIdiom == .phone
    }

    public func enterRoom(isWideOrDuo: Bool, autoFullscreen: Bool) {
        relaxTask?.cancel()
        relaxTask = nil
        self.isWideOrDuo = isWideOrDuo
        self.inRoom = true
        self.fullscreenForced = autoFullscreen && isPhone && !isWideOrDuo
        self.settledInPortrait = !self.fullscreenForced
        refreshMask()
        notifySupportedOrientationsChanged()
        if fullscreenForced {
            requestGeometry(.landscapeRight)
        }
    }

    public func updateWideState(isWideOrDuo: Bool) {
        guard self.isWideOrDuo != isWideOrDuo else { return }
        self.isWideOrDuo = isWideOrDuo
        refreshMask()
        notifySupportedOrientationsChanged()
    }

    public func enterFullscreen(isWideOrDuo: Bool) {
        relaxTask?.cancel()
        relaxTask = nil
        self.isWideOrDuo = isWideOrDuo
        self.inRoom = true
        guard isPhone && !isWideOrDuo else {
            self.fullscreenForced = false
            self.settledInPortrait = true
            refreshMask()
            return
        }
        self.fullscreenForced = true
        self.settledInPortrait = false
        refreshMask()
        notifySupportedOrientationsChanged()
        requestGeometry(.landscapeRight)
    }

    public func exitFullscreen(isWideOrDuo: Bool) {
        relaxTask?.cancel()
        relaxTask = nil
        self.isWideOrDuo = isWideOrDuo
        self.fullscreenForced = false
        guard isPhone && !isWideOrDuo else {
            self.settledInPortrait = true
            refreshMask()
            return
        }
        self.settledInPortrait = false
        refreshMask()
        notifySupportedOrientationsChanged()
        requestGeometry(.portrait)

        // Allow physical rotation again once portrait transition settles.
        relaxTask = Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: 600_000_000)
            guard let self, !Task.isCancelled, self.inRoom, !self.fullscreenForced else { return }
            self.settledInPortrait = true
            self.refreshMask()
            self.notifySupportedOrientationsChanged()
        }
    }

    public func leaveRoom() {
        relaxTask?.cancel()
        relaxTask = nil
        let shouldRotateBack = isPhone && !isWideOrDuo
        inRoom = false
        fullscreenForced = false
        settledInPortrait = true
        isWideOrDuo = false
        refreshMask()
        notifySupportedOrientationsChanged()
        if shouldRotateBack {
            if let scene = activeWindowScene(), scene.interfaceOrientation.isLandscape {
                requestGeometry(.portrait)
            }
        }
    }

    private func refreshMask() {
        supportedMask = Self.resolvedMask(
            isPhone: isPhone,
            isWideOrDuo: isWideOrDuo,
            inRoom: inRoom,
            fullscreenForced: fullscreenForced,
            settledInPortrait: settledInPortrait
        )
    }

    private func activeWindowScene() -> UIWindowScene? {
        UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .first { $0.activationState == .foregroundActive }
            ?? UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
    }

    private func notifySupportedOrientationsChanged() {
        guard let scene = activeWindowScene() else { return }
        for window in scene.windows {
            window.rootViewController?.setNeedsUpdateOfSupportedInterfaceOrientations()
        }
    }

    private func requestGeometry(_ mask: UIInterfaceOrientationMask) {
        guard let scene = activeWindowScene() else { return }
        let preferences = UIWindowScene.GeometryPreferences.iOS(interfaceOrientations: mask)
        scene.requestGeometryUpdate(preferences) { _ in }
    }
}
