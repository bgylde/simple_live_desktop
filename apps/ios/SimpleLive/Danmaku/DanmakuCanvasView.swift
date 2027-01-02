import QuartzCore
import SwiftUI
import UIKit

public struct DanmakuCanvasView: UIViewRepresentable {
    public let controller: DanmakuOverlayController
    public let active: Bool

    public init(controller: DanmakuOverlayController, active: Bool) {
        self.controller = controller
        self.active = active
    }

    public func makeUIView(context: Context) -> DanmakuRenderUIView {
        let view = DanmakuRenderUIView(controller: controller)
        view.isUserInteractionEnabled = false
        view.backgroundColor = .clear
        view.isOpaque = false
        return view
    }

    public func updateUIView(_ uiView: DanmakuRenderUIView, context: Context) {
        uiView.setActive(active)
    }
}

/// GPU-composited danmaku overlay using a pooled set of `CALayer` sprites.
/// Each sprite rasterizes its glyph bitmap at full Retina resolution (`window.screen.scale`, e.g. 3×)
/// with opaque fill + crisp rounded black outline, then applies user opacity in GPU compositing
/// via `CALayer.opacity`. Per-frame animation updates only `layer.position` inside a disabled
/// `CATransaction`, keeping 120Hz ProMotion rendering smooth with zero muddy stroke bleed-through.
@MainActor
public final class DanmakuRenderUIView: UIView {
    @MainActor
    private final class DisplayLinkProxy: NSObject {
        weak var target: DanmakuRenderUIView?
        init(target: DanmakuRenderUIView) { self.target = target }
        @objc func handleTick() { target?.tick() }
    }

    private struct ActiveSpriteLayer {
        let layer: CALayer
        var inkKey: DanmakuInkKey
    }

    private struct PendingRasterItem: Sendable {
        let id: UInt64
        let text: String
        let emotes: [ChatEmote]
        let rgb: UInt32
        let inkKey: DanmakuInkKey
    }

    private struct CompletedRasterItem: @unchecked Sendable {
        let id: UInt64
        let inkKey: DanmakuInkKey
        let image: CGImage?
    }

    private static let maxPoolSize = 128

    private let controller: DanmakuOverlayController
    private let rasterQueue = DispatchQueue(label: "com.simplelive.danmaku.raster", qos: .userInitiated)
    private var displayLink: CADisplayLink?
    private var active = true
    private var lastReportedSize: CGSize = .zero
    private var activeLayers: [UInt64: ActiveSpriteLayer] = [:]
    private var recycledLayers: [CALayer] = []
    private var pendingRasterIds: Set<UInt64> = []

    public var activeLayerCount: Int { activeLayers.count }

    private var effectiveDisplayScale: CGFloat {
        if let screenScale = window?.screen.scale, screenScale > 0 {
            return min(max(screenScale, 1), 3)
        }
        if contentScaleFactor > 1.0 {
            return min(contentScaleFactor, 3)
        }
        if traitCollection.displayScale > 0 {
            return min(max(traitCollection.displayScale, 1), 3)
        }
        return 2.0
    }

    public init(controller: DanmakuOverlayController) {
        self.controller = controller
        super.init(frame: .zero)
        clipsToBounds = true
        isOpaque = false
        backgroundColor = .clear
        controller.onSpritesChanged = { [weak self] in
            guard let self else { return }
            if self.displayLink != nil {
                // Active CADisplayLink picks up new sprites on the next vsync without main-thread churn.
                return
            }
            self.renderFrame()
            self.ensureDisplayLink()
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    deinit {
        displayLink?.invalidate()
    }

    public func setActive(_ active: Bool) {
        if self.active == active {
            if active {
                ensureDisplayLink()
            }
            return
        }
        self.active = active
        if active {
            renderFrame()
            ensureDisplayLink()
        } else {
            stopDisplayLink()
            recycleAllLayers()
        }
    }

    public override func layoutSubviews() {
        super.layoutSubviews()
        if abs(bounds.width - lastReportedSize.width) >= 1 || abs(bounds.height - lastReportedSize.height) >= 1 {
            lastReportedSize = bounds.size
            controller.updateViewport(bounds.size)
        }
        renderFrame()
    }

    public override func didMoveToWindow() {
        super.didMoveToWindow()
        if window == nil {
            stopDisplayLink()
        } else if active {
            renderFrame()
            ensureDisplayLink()
        }
    }

    private func ensureDisplayLink() {
        guard active, window != nil, controller.isEnabled, !controller.sprites.isEmpty else {
            stopDisplayLink()
            return
        }
        let targetFps = Float(controller.effectiveTargetFps)
        if let link = displayLink {
            link.preferredFrameRateRange = CAFrameRateRange(minimum: min(20, targetFps), maximum: targetFps, preferred: targetFps)
            return
        }
        let link = CADisplayLink(target: DisplayLinkProxy(target: self), selector: #selector(DisplayLinkProxy.handleTick))
        link.preferredFrameRateRange = CAFrameRateRange(minimum: min(20, targetFps), maximum: targetFps, preferred: targetFps)
        link.add(to: .main, forMode: .common)
        displayLink = link
    }

    private func stopDisplayLink() {
        displayLink?.invalidate()
        displayLink = nil
    }

    @objc private func tick() {
        guard active, controller.isEnabled, !controller.sprites.isEmpty else {
            stopDisplayLink()
            recycleAllLayers()
            return
        }
        renderFrame()
    }

    /// Synchronizes pooled `CALayer` sprites to the current motion-clock timestamp using GPU-composited positioning.
    public func renderFrame(atMs customNowMs: Double? = nil) {
        guard active, controller.isEnabled, !controller.sprites.isEmpty else {
            if !activeLayers.isEmpty {
                recycleAllLayers()
            }
            stopDisplayLink()
            return
        }

        let nowMs = customNowMs ?? controller.currentMotionMs()
        let settings = controller.currentSettings
        let opacity = Float(min(max(settings.opacity, 10), 100)) / 100.0
        let colored = settings.color
        let drawOutline = controller.loadLevel.drawOutline
        let font = controller.makeFont()
        let scale = effectiveDisplayScale
        let scaleTenths = Int((scale * 10).rounded())
        let padding = Self.rasterPadding(for: font)

        var aliveIds = Set<UInt64>()
        aliveIds.reserveCapacity(controller.sprites.count)
        var pendingBatch: [PendingRasterItem] = []

        CATransaction.begin()
        CATransaction.setDisableActions(true)

        var index = 0
        while index < controller.sprites.count {
            let sprite = controller.sprites[index]
            let elapsed = max(0, nowMs - sprite.startMs)
            if elapsed >= sprite.durationMs {
                controller.sprites.remove(at: index)
                continue
            }

            let progress = CGFloat(elapsed / sprite.durationMs)
            let x = sprite.fromX + (sprite.toX - sprite.fromX) * progress
            let rgb = colored ? (UInt32(bitPattern: sprite.colorArgb) & 0x00ff_ffff) : 0x00ff_ffff
            let inkKey = DanmakuInkKey(
                rgb: rgb,
                opacity: 100,
                drawOutline: drawOutline,
                fontSize: settings.size,
                fontWeight: settings.fontWeight,
                scaleTenths: scaleTenths
            )

            var cached = sprite.cachedImage
            var needsTextureUpdate = false
            if cached == nil || sprite.cachedInkKey != inkKey {
                if window != nil {
                    // Live playback: batch rasterization off the main thread so dense danmaku never causes UI hitches.
                    if !pendingRasterIds.contains(sprite.id) {
                        pendingRasterIds.insert(sprite.id)
                        pendingBatch.append(PendingRasterItem(
                            id: sprite.id,
                            text: sprite.text,
                            emotes: sprite.emotes,
                            rgb: rgb,
                            inkKey: inkKey
                        ))
                    }
                    // If we already have a previous bitmap, keep displaying it until the refreshed bitmap lands (no flicker).
                    if cached == nil {
                        index += 1
                        continue
                    }
                } else {
                    // Offscreen unit tests / benchmarks: rasterize synchronously at full opacity.
                    cached = Self.rasterize(
                        text: sprite.text,
                        emotes: sprite.emotes,
                        rgb: rgb,
                        alpha: 1.0,
                        font: font,
                        scale: scale,
                        drawOutline: drawOutline
                    )
                    controller.sprites[index].cachedImage = cached
                    controller.sprites[index].cachedInkKey = inkKey
                    needsTextureUpdate = true
                }
            }

            if let cgImage = cached {
                aliveIds.insert(sprite.id)
                let ptW = CGFloat(cgImage.width) / scale
                let ptH = CGFloat(cgImage.height) / scale
                let effectiveKey = sprite.cachedInkKey ?? inkKey

                let spriteLayer: CALayer
                if var existing = activeLayers[sprite.id] {
                    spriteLayer = existing.layer
                    if needsTextureUpdate || existing.inkKey != effectiveKey {
                        spriteLayer.contents = cgImage
                        spriteLayer.contentsScale = scale
                        spriteLayer.bounds = CGRect(x: 0, y: 0, width: ptW, height: ptH)
                        existing.inkKey = effectiveKey
                        activeLayers[sprite.id] = existing
                    }
                } else {
                    spriteLayer = dequeueLayer()
                    spriteLayer.contents = cgImage
                    spriteLayer.contentsScale = scale
                    spriteLayer.bounds = CGRect(x: 0, y: 0, width: ptW, height: ptH)
                    spriteLayer.anchorPoint = CGPoint(x: 0, y: 0.5)
                    spriteLayer.isHidden = false
                    if spriteLayer.superlayer !== self.layer {
                        self.layer.addSublayer(spriteLayer)
                    }
                    activeLayers[sprite.id] = ActiveSpriteLayer(layer: spriteLayer, inkKey: effectiveKey)
                }

                spriteLayer.opacity = opacity
                spriteLayer.position = CGPoint(x: x - padding, y: sprite.centerY)
            }
            index += 1
        }

        // Recycle layers whose sprites have expired or been cleared
        if activeLayers.count != aliveIds.count {
            let staleIds = activeLayers.keys.filter { !aliveIds.contains($0) }
            for id in staleIds {
                if let entry = activeLayers.removeValue(forKey: id) {
                    recycle(entry.layer)
                }
            }
        }

        CATransaction.commit()

        if !pendingBatch.isEmpty {
            let batch = pendingBatch
            rasterQueue.async { [weak self] in
                let results = batch.map { item in
                    CompletedRasterItem(
                        id: item.id,
                        inkKey: item.inkKey,
                        image: Self.rasterize(
                            text: item.text,
                            emotes: item.emotes,
                            rgb: item.rgb,
                            alpha: 1.0,
                            font: font,
                            scale: scale,
                            drawOutline: drawOutline
                        )
                    )
                }
                Task { @MainActor [weak self] in
                    guard let self else { return }
                    var updated = false
                    for res in results {
                        self.pendingRasterIds.remove(res.id)
                        guard let image = res.image,
                              let idx = self.controller.sprites.firstIndex(where: { $0.id == res.id }) else {
                            continue
                        }
                        self.controller.sprites[idx].cachedImage = image
                        self.controller.sprites[idx].cachedInkKey = res.inkKey
                        updated = true
                    }
                    if updated {
                        self.ensureDisplayLink()
                    }
                }
            }
        }

        if controller.sprites.isEmpty {
            stopDisplayLink()
        }
    }

    private func dequeueLayer() -> CALayer {
        if let reused = recycledLayers.popLast() {
            return reused
        }
        let layer = CALayer()
        layer.isOpaque = false
        layer.contentsGravity = .resize
        layer.actions = [
            "position": NSNull(),
            "bounds": NSNull(),
            "contents": NSNull(),
            "hidden": NSNull(),
            "opacity": NSNull(),
        ]
        return layer
    }

    private func recycle(_ layer: CALayer) {
        layer.removeFromSuperlayer()
        layer.contents = nil
        layer.isHidden = true
        if recycledLayers.count < Self.maxPoolSize {
            recycledLayers.append(layer)
        }
    }

    private func recycleAllLayers() {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        for (_, entry) in activeLayers {
            recycle(entry.layer)
        }
        activeLayers.removeAll()
        CATransaction.commit()
    }

    nonisolated static func rasterPadding(for font: UIFont) -> CGFloat {
        ceil(max(2.4, font.pointSize * 0.16)) + 2
    }

    nonisolated static func rasterize(
        text: String,
        emotes: [ChatEmote] = [],
        rgb: UInt32,
        alpha: CGFloat,
        font: UIFont,
        scale: CGFloat,
        drawOutline: Bool
    ) -> CGImage? {
        let r = CGFloat((rgb >> 16) & 0xff) / 255.0
        let g = CGFloat((rgb >> 8) & 0xff) / 255.0
        let b = CGFloat(rgb & 0xff) / 255.0
        let fill = UIColor(red: r, green: g, blue: b, alpha: alpha)
        let padding = rasterPadding(for: font)
        let rich = emotes.isEmpty ? nil : EmoteLayout(text: text, emotes: emotes, font: font)
        let size = rich.map { CGSize(width: $0.width, height: font.lineHeight) }
            ?? (text as NSString).size(withAttributes: [.font: font])
        let canvasSize = CGSize(width: ceil(size.width) + padding * 2, height: ceil(size.height) + padding * 2)
        guard canvasSize.width > 0, canvasSize.height > 0, canvasSize.width <= 4096 else { return nil }

        let format = UIGraphicsImageRendererFormat()
        format.scale = max(1, min(scale, 3))
        format.opaque = false

        let renderer = UIGraphicsImageRenderer(size: canvasSize, format: format)
        let image = renderer.image { rendererCtx in
            let point = CGPoint(x: padding, y: padding)
            if drawOutline {
                let ctx = rendererCtx.cgContext
                ctx.setLineJoin(.round)
                ctx.setLineCap(.round)
                let strokePercent = min(18.0, max(10.0, (2.4 / max(font.pointSize, 10.0)) * 100.0))
                let strokeAttrs: [NSAttributedString.Key: Any] = [
                    .font: font,
                    .strokeColor: UIColor.black.withAlphaComponent(alpha),
                    .strokeWidth: strokePercent,
                ]
                if let rich { rich.draw(at: point, attributes: strokeAttrs, drawImages: false) }
                else { (text as NSString).draw(at: point, withAttributes: strokeAttrs) }
            } else {
                let luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b
                let bg = (luminance < 0.25 ? UIColor.white : UIColor.black).withAlphaComponent(0.68 * alpha)
                let pillRect = CGRect(x: 1, y: 1, width: max(0, canvasSize.width - 2), height: max(0, canvasSize.height - 2))
                bg.setFill()
                UIBezierPath(roundedRect: pillRect, cornerRadius: 4).fill()
            }
            let fillAttrs: [NSAttributedString.Key: Any] = [
                .font: font,
                .foregroundColor: fill,
            ]
            if let rich { rich.draw(at: point, attributes: fillAttrs, drawImages: true) }
            else { (text as NSString).draw(at: point, withAttributes: fillAttrs) }
        }
        return image.cgImage
    }
}
