import AVFoundation
import SwiftUI
import UIKit

/// Hosts the single, long-lived `AVSampleBufferDisplayLayer` without ever recreating it across
/// rotations, fullscreen toggles, iPhone Duo folds/unfolds, or Picture in Picture transitions.
public struct VideoLayerView: UIViewRepresentable {
    public let layer: AVSampleBufferDisplayLayer
    public let scale: VideoScale
    public let aspect: CGFloat

    public init(layer: AVSampleBufferDisplayLayer, scale: VideoScale, aspect: CGFloat) {
        self.layer = layer
        self.scale = scale
        self.aspect = aspect
    }

    public func makeUIView(context: Context) -> VideoContainerUIView {
        let view = VideoContainerUIView()
        view.backgroundColor = .black
        view.clipsToBounds = true
        view.attach(layer)
        view.updateLayout(scale: scale, aspect: aspect)
        return view
    }

    public func updateUIView(_ uiView: VideoContainerUIView, context: Context) {
        uiView.attach(layer)
        uiView.updateLayout(scale: scale, aspect: aspect)
    }
}

public final class VideoContainerUIView: UIView {
    private weak var videoLayer: AVSampleBufferDisplayLayer?
    private var currentScale: VideoScale = .fit
    private var currentAspect: CGFloat = 16.0 / 9.0

    public func attach(_ layer: AVSampleBufferDisplayLayer) {
        if videoLayer === layer, layer.superlayer === self.layer {
            return
        }
        videoLayer = layer
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        self.layer.addSublayer(layer)
        applyLayout(to: layer)
        CATransaction.commit()
        setNeedsLayout()
    }

    public func updateLayout(scale: VideoScale, aspect: CGFloat) {
        let clamped = min(max(aspect.isFinite && aspect > 0 ? aspect : (16.0 / 9.0), 0.2), 5.0)
        if currentScale == scale && abs(currentAspect - clamped) < 0.001 {
            return
        }
        currentScale = scale
        currentAspect = clamped
        setNeedsLayout()
    }

    public override func layoutSubviews() {
        super.layoutSubviews()
        guard let videoLayer else { return }

        CATransaction.begin()
        CATransaction.setDisableActions(true)
        applyLayout(to: videoLayer)
        CATransaction.commit()
    }

    private func applyLayout(to videoLayer: AVSampleBufferDisplayLayer) {
        let boundsSize = bounds.size
        guard boundsSize.width > 0, boundsSize.height > 0 else {
            videoLayer.frame = bounds
            return
        }

        switch currentScale {
        case .stretch:
            videoLayer.videoGravity = .resize
            videoLayer.frame = bounds
        case .fill:
            videoLayer.videoGravity = .resizeAspectFill
            videoLayer.frame = bounds
        case .fit:
            videoLayer.videoGravity = .resizeAspect
            videoLayer.frame = bounds
        case .wide:
            videoLayer.videoGravity = .resize
            videoLayer.frame = fittedRect(in: bounds, ratio: 16.0 / 9.0)
        case .classic:
            videoLayer.videoGravity = .resize
            videoLayer.frame = fittedRect(in: bounds, ratio: 4.0 / 3.0)
        }
    }

    private func fittedRect(in bounds: CGRect, ratio: CGFloat) -> CGRect {
        let containerRatio = bounds.width / max(bounds.height, 1)
        let width: CGFloat
        let height: CGFloat
        if containerRatio > ratio {
            height = bounds.height
            width = height * ratio
        } else {
            width = bounds.width
            height = width / ratio
        }
        return CGRect(
            x: (bounds.width - width) * 0.5,
            y: (bounds.height - height) * 0.5,
            width: width,
            height: height
        )
    }
}
