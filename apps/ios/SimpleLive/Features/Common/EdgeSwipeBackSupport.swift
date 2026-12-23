import SwiftUI
import UIKit

/// Pure, testable decision policy for interactive left-edge swipe-back gestures.
public enum EdgeSwipeBackPolicy {
    public static let edgeWidth: CGFloat = 44

    public static func shouldBegin(startX: CGFloat, velocityX: CGFloat, velocityY: CGFloat) -> Bool {
        startX <= edgeWidth && velocityX > 0 && abs(velocityX) > abs(velocityY) * 1.15
    }

    public static func shouldComplete(translationX: CGFloat, velocityX: CGFloat, containerWidth: CGFloat) -> Bool {
        let threshold = max(84, containerWidth * 0.28)
        return translationX > threshold || (translationX > 28 && velocityX > 550)
    }
}

/// Installs an interactive left-edge `UIPanGestureRecognizer` on the enclosing `UIViewController` view
/// so overlays like `RoomPlayerView` support native-feeling iOS swipe-back without conflicting with
/// inner scroll views or brightness/volume drags.
public struct EdgeSwipeBackInstaller: UIViewRepresentable {
    public let enabled: Bool
    public let onChanged: (CGFloat) -> Void
    public let onEnded: (Bool) -> Void

    public init(
        enabled: Bool,
        onChanged: @escaping (CGFloat) -> Void,
        onEnded: @escaping (Bool) -> Void
    ) {
        self.enabled = enabled
        self.onChanged = onChanged
        self.onEnded = onEnded
    }

    public func makeCoordinator() -> Coordinator {
        Coordinator(enabled: enabled, onChanged: onChanged, onEnded: onEnded)
    }

    public func makeUIView(context: Context) -> AnchorView {
        let view = AnchorView()
        view.backgroundColor = .clear
        view.isUserInteractionEnabled = false
        view.coordinator = context.coordinator
        return view
    }

    public func updateUIView(_ uiView: AnchorView, context: Context) {
        context.coordinator.enabled = enabled
        context.coordinator.onChanged = onChanged
        context.coordinator.onEnded = onEnded
        uiView.coordinator = context.coordinator
        uiView.attachIfNeeded()
    }

    public static func dismantleUIView(_ uiView: AnchorView, coordinator: Coordinator) {
        coordinator.detach()
    }

    public final class AnchorView: UIView {
        weak var coordinator: Coordinator?

        public override func didMoveToWindow() {
            super.didMoveToWindow()
            if window == nil {
                coordinator?.detach()
            } else {
                attachIfNeeded()
            }
        }

        func attachIfNeeded() {
            guard let coordinator else { return }
            guard let host = findHostView() else { return }
            coordinator.attach(to: host, ownerViewController: findViewController())
        }

        private func findViewController() -> UIViewController? {
            var responder: UIResponder? = self
            while let current = responder {
                if let vc = current as? UIViewController {
                    return vc
                }
                responder = current.next
            }
            return nil
        }

        private func findHostView() -> UIView? {
            if let vc = findViewController(), let rootView = vc.view {
                return rootView
            }
            return superview
        }
    }

    public final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        var enabled: Bool
        var onChanged: (CGFloat) -> Void
        var onEnded: (Bool) -> Void

        private weak var hostView: UIView?
        private weak var ownerVC: UIViewController?
        private var touchStartX: CGFloat?
        private lazy var panGesture: UIPanGestureRecognizer = {
            let pan = UIPanGestureRecognizer(target: self, action: #selector(handlePan(_:)))
            pan.maximumNumberOfTouches = 1
            pan.cancelsTouchesInView = true
            pan.delegate = self
            return pan
        }()

        init(
            enabled: Bool,
            onChanged: @escaping (CGFloat) -> Void,
            onEnded: @escaping (Bool) -> Void
        ) {
            self.enabled = enabled
            self.onChanged = onChanged
            self.onEnded = onEnded
        }

        func attach(to view: UIView, ownerViewController: UIViewController?) {
            self.ownerVC = ownerViewController
            if hostView === view {
                panGesture.isEnabled = enabled
                return
            }
            detach()
            hostView = view
            panGesture.isEnabled = enabled
            view.addGestureRecognizer(panGesture)
        }

        func detach() {
            if let host = hostView {
                host.removeGestureRecognizer(panGesture)
            }
            hostView = nil
            touchStartX = nil
        }

        private func effectiveEdgeWidth(for view: UIView) -> CGFloat {
            max(56, view.safeAreaInsets.left + 20)
        }

        public func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
            guard enabled, let view = gestureRecognizer.view else {
                touchStartX = nil
                return false
            }
            if let vc = ownerVC, vc.presentedViewController != nil {
                touchStartX = nil
                return false
            }
            // Capture the true touchdown X immediately before pan hysteresis shifts location.x
            // (crucial for fast flicks, chat scroll area, and landscape fullscreen swipes).
            let x = touch.location(in: view).x
            if x <= effectiveEdgeWidth(for: view) {
                touchStartX = x
                return true
            }
            touchStartX = nil
            return false
        }

        public func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
            guard enabled,
                  let pan = gestureRecognizer as? UIPanGestureRecognizer,
                  let view = pan.view else {
                touchStartX = nil
                return false
            }
            if let vc = ownerVC, vc.presentedViewController != nil {
                touchStartX = nil
                return false
            }
            let effectiveStartX = touchStartX ?? pan.location(in: view).x
            let edge = effectiveEdgeWidth(for: view)
            let normalizedStartX = effectiveStartX <= edge ? 0 : effectiveStartX
            let velocity = pan.velocity(in: view)
            let shouldBegin = EdgeSwipeBackPolicy.shouldBegin(
                startX: normalizedStartX,
                velocityX: velocity.x,
                velocityY: velocity.y
            )
            if !shouldBegin {
                touchStartX = nil
            }
            return shouldBegin
        }

        public func gestureRecognizer(
            _ gestureRecognizer: UIGestureRecognizer,
            shouldRecognizeSimultaneouslyWith otherGestureRecognizer: UIGestureRecognizer
        ) -> Bool {
            false
        }

        public func gestureRecognizer(
            _ gestureRecognizer: UIGestureRecognizer,
            shouldBeRequiredToFailBy otherGestureRecognizer: UIGestureRecognizer
        ) -> Bool {
            guard enabled,
                  otherGestureRecognizer !== gestureRecognizer,
                  let view = gestureRecognizer.view else {
                return false
            }
            if otherGestureRecognizer is UITapGestureRecognizer ||
                otherGestureRecognizer is UIScreenEdgePanGestureRecognizer {
                return false
            }
            // Do not restrict to UIPanGestureRecognizer: SwiftUI DragGesture creates internal
            // non-UIPanGestureRecognizer recognizers that would otherwise cancel edge swipe-back.
            if touchStartX != nil {
                return true
            }
            guard otherGestureRecognizer is UIPanGestureRecognizer else {
                return false
            }
            return otherGestureRecognizer.location(in: view).x <= effectiveEdgeWidth(for: view)
        }

        @objc private func handlePan(_ pan: UIPanGestureRecognizer) {
            guard let view = pan.view else { return }
            let translationX = max(0, pan.translation(in: view).x)
            let velocityX = pan.velocity(in: view).x
            switch pan.state {
            case .began, .changed:
                onChanged(translationX)
            case .ended:
                touchStartX = nil
                let shouldPop = EdgeSwipeBackPolicy.shouldComplete(
                    translationX: translationX,
                    velocityX: velocityX,
                    containerWidth: max(view.bounds.width, 320)
                )
                onEnded(shouldPop)
            case .cancelled, .failed:
                touchStartX = nil
                onEnded(false)
            default:
                break
            }
        }
    }
}

/// Ensures `UINavigationController.interactivePopGestureRecognizer` wins over inner `TabView(.page)`
/// horizontal scroll views (e.g., `SearchView`) when the user swipes from the left screen edge.
public struct EnableInteractivePopForPagedView: UIViewControllerRepresentable {
    public init() {}

    public func makeUIViewController(context: Context) -> HelperViewController {
        HelperViewController()
    }

    public func updateUIViewController(_ uiViewController: HelperViewController, context: Context) {
        uiViewController.configureIfPossible()
    }

    public final class HelperViewController: UIViewController {
        public override func viewDidAppear(_ animated: Bool) {
            super.viewDidAppear(animated)
            configureIfPossible()
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { [weak self] in
                self?.configureIfPossible()
            }
        }

        public override func viewDidLayoutSubviews() {
            super.viewDidLayoutSubviews()
            configureIfPossible()
        }

        func configureIfPossible() {
            guard let nav = navigationController,
                  let popGesture = nav.interactivePopGestureRecognizer else { return }
            popGesture.isEnabled = true
            requireFailureForPagedScrollViews(in: nav.view, popGesture: popGesture)
        }

        private func requireFailureForPagedScrollViews(in root: UIView, popGesture: UIGestureRecognizer) {
            if let scroll = root as? UIScrollView, scroll.isPagingEnabled || scroll.alwaysBounceHorizontal {
                scroll.panGestureRecognizer.require(toFail: popGesture)
            }
            for child in root.subviews {
                requireFailureForPagedScrollViews(in: child, popGesture: popGesture)
            }
        }
    }
}
