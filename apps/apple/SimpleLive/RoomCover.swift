import ImageIO
import SwiftUI

private actor CoverLoader {
    static let shared = CoverLoader()
    private let session: URLSession
    private let cache = NSCache<NSString, UIImage>()

    init() {
        let config = URLSessionConfiguration.ephemeral
        config.httpCookieStorage = nil
        config.urlCredentialStorage = nil
        config.urlCache = nil
        config.timeoutIntervalForResource = 10
        config.httpMaximumConnectionsPerHost = 4
        session = URLSession(configuration: config)
        cache.totalCostLimit = 16 * 1024 * 1024
        cache.countLimit = 64
    }

    func fetch(source: String, pixels: Int) async -> UIImage? {
        guard !source.isEmpty, pixels > 0,
              let url = URL(string: source.hasPrefix("//") ? "https:" + source : source),
              url.scheme == "https", url.host != nil, url.user == nil, url.password == nil else { return nil }
        let key = "\(pixels)|\(source)" as NSString
        if let image = cache.object(forKey: key) { return image }
        guard let (data, response) = try? await session.data(from: url), !Task.isCancelled,
              (response as? HTTPURLResponse)?.statusCode == 200, data.count <= 4 * 1024 * 1024,
              let src = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: pixels,
            kCGImageSourceShouldCacheImmediately: true
        ]
        guard let thumb = CGImageSourceCreateThumbnailAtIndex(src, 0, options as CFDictionary) else { return nil }
        let image = UIImage(cgImage: thumb)
        cache.setObject(image, forKey: key, cost: thumb.bytesPerRow * thumb.height)
        return image
    }
}

struct RoomCover: View {
    let source: String
    let name: String
    @Environment(\.displayScale) private var scale
    @State private var image: UIImage?

    var body: some View {
        LinearGradient(colors: [Color.indigo, Color.cyan.opacity(0.85)],
            startPoint: .topLeading, endPoint: .bottomTrailing)
            .aspectRatio(16.0 / 9, contentMode: .fit)
            .overlay {
                GeometryReader { proxy in
                    let pixels = min(1024, Int(ceil(proxy.size.width * scale / 128)) * 128)
                    ZStack {
                        if let image {
                            Image(uiImage: image).resizable().scaledToFill()
                        } else {
                            Text(String(name.prefix(1))).font(.largeTitle.bold()).foregroundStyle(.white)
                        }
                    }
                    .frame(width: proxy.size.width, height: proxy.size.height)
                    .clipped()
                    .task(id: "\(pixels)|\(source)") {
                        if source.isEmpty { image = nil; return }
                        let result = await CoverLoader.shared.fetch(source: source, pixels: pixels)
                        if !Task.isCancelled { image = result }
                    }
                }
            }
            .accessibilityHidden(true)
    }
}
