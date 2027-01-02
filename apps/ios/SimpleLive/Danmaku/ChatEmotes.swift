import SwiftUI
import UIKit

// 原文和 UTF-16 区间来自同一批次。只在读线程创建图片，失效片段仍作为正文绘制。
struct ChatEmote: Equatable, Sendable {
    let range: NSRange
    let image: UIImage
}

final class ChatEmoteCache {
    private let images = NSCache<NSNumber, UIImage>()

    init() {
        images.countLimit = 128
        images.totalCostLimit = 2 * 1024 * 1024
    }

    private func image(_ item: ChatImage) -> UIImage? {
        let key = NSNumber(value: item.id)
        if let cached = images.object(forKey: key) { return cached }
        let width = Int(item.width), height = Int(item.height)
        guard (1...64).contains(width), (1...64).contains(height), item.rgba.count == width * height * 4,
              let provider = CGDataProvider(data: item.rgba as CFData),
              let cg = CGImage(
                width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32,
                bytesPerRow: width * 4, space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
                provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent
              ) else { return nil }
        let result = UIImage(cgImage: cg)
        images.setObject(result, forKey: key, cost: item.rgba.count)
        return result
    }

    func resolve(_ batch: RichChatUpdate) -> [Int: [ChatEmote]] {
        var result: [Int: [ChatEmote]] = [:]
        for row in batch.decorations {
            let index = Int(row.index)
            guard batch.update.batch.items.indices.contains(index) else { continue }
            let text = batch.update.batch.items[index].text
            var cursor = 0
            for span in row.spans {
                let start = Int(span.startUtf16), end = Int(span.endUtf16), id = Int(span.image)
                guard start >= cursor, end > start, end <= text.utf16.count,
                      batch.images.indices.contains(id), let bitmap = image(batch.images[id]) else { continue }
                let range = NSRange(location: start, length: end - start)
                guard Range(range, in: text) != nil else { continue }
                result[index, default: []].append(ChatEmote(range: range, image: bitmap))
                cursor = end
            }
        }
        return result
    }
}

extension ChatLine {
    func bodyText(size: CGFloat) -> Text {
        guard !emotes.isEmpty else { return Text(text) }
        let source = text as NSString
        var cursor = 0
        var result = Text("")
        for icon in emotes {
            guard let cg = icon.image.cgImage else { continue }
            let label = source.substring(with: icon.range)
            let image = Image(cg, scale: CGFloat(cg.height) / size, label: Text(label))
            let gap = source.substring(with: NSRange(location: cursor, length: icon.range.location - cursor))
            result = result + Text(gap) + Text(image).baselineOffset(-size * 0.12)
            cursor = NSMaxRange(icon.range)
        }
        return result + Text(source.substring(from: cursor))
    }
}

// 占位和栅格化共用相同的间距，避免图片出现后改变已分配的滚动轨迹。
struct EmoteLayout {
    struct Word {
        let text: NSString
        let x: CGFloat
    }
    var words: [Word] = []
    var icons: [(UIImage, CGRect)] = []
    var width: CGFloat = 0

    init(text: String, emotes: [ChatEmote], font: UIFont) {
        let source = text as NSString
        var cursor = 0
        let height = font.pointSize * 1.15
        for icon in emotes {
            let gap = source.substring(with: NSRange(location: cursor, length: icon.range.location - cursor))
            append(gap, font: font)
            let size = icon.image.size
            let rect = CGRect(x: width, y: (font.lineHeight - height) / 2,
                              width: height * size.width / size.height, height: height)
            icons.append((icon.image, rect))
            width += rect.width
            cursor = NSMaxRange(icon.range)
        }
        append(source.substring(from: cursor), font: font)
    }

    private mutating func append(_ word: String, font: UIFont) {
        guard !word.isEmpty else { return }
        let part = word as NSString
        words.append(Word(text: part, x: width))
        width += part.size(withAttributes: [.font: font]).width
    }

    func draw(at origin: CGPoint, attributes: [NSAttributedString.Key: Any], drawImages: Bool) {
        for word in words {
            word.text.draw(at: CGPoint(x: origin.x + word.x, y: origin.y), withAttributes: attributes)
        }
        if drawImages {
            for (image, rect) in icons {
                image.draw(in: rect.offsetBy(dx: origin.x, dy: origin.y))
            }
        }
    }
}
