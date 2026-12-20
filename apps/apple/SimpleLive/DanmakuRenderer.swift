import CoreGraphics
import CoreText
import Foundation

struct ReplayImage {
    let motion: OverlayMotion
    let image: CGImage
}

struct ReplayBatch {
    let frame: OverlayFrame
    let images: [ReplayImage]
    let skipped: Int
    let cacheBytes: Int
    let cacheHits: Int
}

/// 串行队列独占一个布局代。点、字号、字重、语言、缩放和样式固定，缓存只需再区分文字与颜色。
final class DanmakuRenderer {
    private struct Key: Hashable {
        let text: String
        let color: UInt32
    }

    private final class Label {
        let line: CTLine
        let width: Int
        let height: Int
        let origin: CGPoint
        var image: CGImage?

        init(key: Key, font: CTFont, scale: CGFloat) {
            func component(_ bits: UInt32) -> CGFloat { CGFloat((key.color >> bits) & 255) / 255 }
            let color = CGColor(red: component(16), green: component(8), blue: component(0), alpha: 1)
            let string = NSAttributedString(string: key.text, attributes: [
                NSAttributedString.Key(kCTFontAttributeName as String): font,
                NSAttributedString.Key(kCTForegroundColorAttributeName as String): color
            ])
            let measured = CTLineCreateWithAttributedString(string as CFAttributedString)
            line = measured
            var ascent: CGFloat = 0, descent: CGFloat = 0
            let advance = CGFloat(CTLineGetTypographicBounds(measured, &ascent, &descent, nil))
            let ink = CTLineGetBoundsWithOptions(measured, .useGlyphPathBounds)
            let left = min(0, ink.minX), right = max(advance, ink.maxX)
            let bottom = min(-descent, ink.minY), top = max(ascent, ink.maxY)
            let padding: CGFloat = 2
            origin = CGPoint(x: padding - left, y: padding - bottom)
            width = Int(ceil((right - left + padding * 2) * scale))
            height = Int(ceil((top - bottom + padding * 2) * scale))
        }

        func rasterize(scale: CGFloat) -> CGImage? {
            if let image { return image }
            guard (1...4096).contains(width), (1...512).contains(height),
                  let context = CGContext(data: nil, width: width, height: height,
                    bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
            context.scaleBy(x: scale, y: scale)
            context.setShadow(offset: .zero, blur: 1.5 * scale, color: CGColor(gray: 0, alpha: 1))
            context.textPosition = origin
            CTLineDraw(line, context)
            image = context.makeImage()
            return image
        }
    }

    private let style: ReplayStyle
    private let size: CGSize
    private let scale: CGFloat
    private lazy var font = CTFontCreateWithName("PingFangSC-Semibold" as CFString, CGFloat(style.font), nil)
    private lazy var layout = createOverlayLayout(config: OverlayConfig(
        widthDp: Float(size.width), heightDp: Float(size.height), fontDp: Int32(style.font),
        areaPercent: Int32(style.area), blocked: style.blocked, patterns: style.patterns))
    private var batchID: Int64 = 0
    private var cache: [Key: Label] = [:]
    private var order: [Key] = []
    private var bytes = 0
    private var hits = 0

    init(style: ReplayStyle, size: CGSize, scale: CGFloat) {
        self.style = style
        self.size = size
        self.scale = scale
    }

    func trim() {
        cache.removeAll()
        order.removeAll()
        bytes = 0
    }

    private func label(_ item: ChatItem) -> Label {
        let key = Key(text: item.text, color: style.colored ? UInt32(bitPattern: item.color) : 0xffffffff)
        if let label = cache[key] {
            hits += 1
            return label
        }
        let label = Label(key: key, font: font, scale: scale)
        // 在生成位图前预留行对齐后的 RGBA 容量及文本估算量，未入场的标签不分配位图。
        func cost(_ key: Key, _ value: Label) -> Int {
            ((value.width * 4 + 63) / 64 * 64) * value.height + key.text.utf8.count + 256
        }
        let required = cost(key, label)
        let limit = style.cacheKiB * 1024
        guard required <= limit else { return label }
        while bytes + required > limit || order.count >= 128 {
            let oldest = order.removeFirst()
            if let removed = cache.removeValue(forKey: oldest) { bytes -= cost(oldest, removed) }
        }
        cache[key] = label
        order.append(key)
        bytes += required
        return label
    }

    func render(indices: Range<Int64>, motionMs: Int64) -> ReplayBatch? {
        let items = overlaySamples(seed: style.seed, first: indices.lowerBound, count: Int32(indices.count))
        guard items.count == indices.count else { return nil }
        return render(items: items, motionMs: motionMs)
    }

    func render(items: [ChatItem], motionMs: Int64) -> ReplayBatch? {
        guard let layout else { return nil }
        batchID += 1
        guard let passed = layout.prepare(batchId: batchID, nowMs: motionMs, items: items) else { return nil }
        var widths = [Float](repeating: 0, count: items.count)
        var labels: [Int32: Label] = [:]
        if style.draw {
            for index in passed {
                let value = label(items[Int(index)])
                widths[Int(index)] = Float(CGFloat(value.width) / scale)
                labels[index] = value
            }
        }
        // 无绘制对照也必须结束本批。零宽度不占轨道，在面板中单列为主动跳过。
        guard let frame = layout.place(batchId: batchID, nowMs: motionMs, widthsDp: widths) else { return nil }
        let images: [ReplayImage] = frame.added.compactMap { motion in
            guard let image = labels[motion.index]?.rasterize(scale: scale) else { return nil }
            return ReplayImage(motion: motion, image: image)
        }
        return ReplayBatch(frame: frame, images: images, skipped: style.draw ? 0 : passed.count,
                           cacheBytes: bytes, cacheHits: hits)
    }
}
