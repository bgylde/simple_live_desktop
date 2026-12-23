import SwiftUI
import UIKit

public enum AppMetrics {
    public static let pagePadding: CGFloat = 16
    public static let gridSpacing: CGFloat = 12
    public static let compactSpacing: CGFloat = 10
    public static let cardRadius: CGFloat = 12
    public static let smallRadius: CGFloat = 8
    public static let avatarSize: CGFloat = 44
    public static let platformBadgeSize: CGFloat = 16
    public static let pillHeight: CGFloat = 34
    public static let cardBackground = Color(.secondarySystemGroupedBackground)
    public static let pageBackground = Color(.systemGroupedBackground)
    public static let cardBorder = Color(.separator).opacity(0.28)
}

public extension View {
    func simpleLiveCard(radius: CGFloat = AppMetrics.cardRadius, highlighted: Bool = false) -> some View {
        background(
            RoundedRectangle(cornerRadius: radius, style: .continuous)
                .fill(highlighted ? Color.accentColor.opacity(0.12) : AppMetrics.cardBackground)
        )
        .clipShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: radius, style: .continuous)
                .strokeBorder(
                    highlighted ? Color.accentColor.opacity(0.42) : AppMetrics.cardBorder,
                    lineWidth: highlighted ? 1 : 0.5
                )
        )
    }
}

public struct AsyncCoverImage: View {
    let urlString: String
    let temporaryCover: CardCover?
    let placeholderAsset: String

    @State private var loadedImage: UIImage?
    @State private var coverSlot = RequestSlot()

    public init(urlString: String, temporaryCover: CardCover? = nil, placeholderAsset: String = "Logo") {
        self.urlString = urlString
        self.temporaryCover = temporaryCover
        self.placeholderAsset = placeholderAsset
    }

    public var body: some View {
        Color(.secondarySystemFill)
            .overlay {
                if let loadedImage {
                    Image(uiImage: loadedImage)
                        .resizable()
                        .scaledToFill()
                } else {
                    Image(placeholderAsset)
                        .resizable()
                        .scaledToFit()
                        .frame(maxWidth: 36, maxHeight: 36)
                        .opacity(0.45)
                }
            }
            .clipped()
            .task(id: taskKey) {
                if let cached = CardCoverCache.shared.image(forKey: taskKey) {
                    loadedImage = cached
                    return
                }
                loadedImage = nil
                if let temporaryCover {
                    let img = await ImageLoader.loadTemporaryCover(temporaryCover, slot: coverSlot)
                    if !Task.isCancelled { loadedImage = img }
                    return
                }
                if let url = FormattingHelpers.sanitizeCoverUrl(urlString) {
                    let img = await ImageLoader.load(url: url)
                    if !Task.isCancelled { loadedImage = img }
                }
            }
            .onDisappear {
                coverSlot.cancel()
            }
    }

    private var taskKey: String {
        if let temporaryCover {
            return "temp:\(temporaryCover.cacheKey())"
        }
        return urlString
    }
}

public struct AvatarImageView: View {
    let urlString: String
    let fallbackAsset: String
    let size: CGFloat

    @State private var image: UIImage?

    public init(urlString: String, fallbackAsset: String, size: CGFloat = 44) {
        self.urlString = urlString
        self.fallbackAsset = fallbackAsset
        self.size = size
    }

    public var body: some View {
        Color(.secondarySystemFill)
            .frame(width: size, height: size)
            .overlay {
                if let image {
                    Image(uiImage: image)
                        .resizable()
                        .scaledToFill()
                } else {
                    Image(fallbackAsset)
                        .resizable()
                        .scaledToFill()
                        .opacity(0.85)
                }
            }
            .clipShape(Circle())
            .overlay(
                Circle()
                    .strokeBorder(AppMetrics.cardBorder, lineWidth: 0.5)
            )
            .task(id: urlString) {
                if let cached = CardCoverCache.shared.image(forKey: urlString) {
                    image = cached
                    return
                }
                image = nil
                guard let url = FormattingHelpers.sanitizeCoverUrl(urlString) else { return }
                let loaded = await ImageLoader.load(url: url)
                if !Task.isCancelled { image = loaded }
            }
    }
}

public struct QrMatrixView: View {
    let side: Int
    let modules: [UInt8]

    public init(side: Int, modules: [UInt8]) {
        self.side = side
        self.modules = modules
    }

    public var body: some View {
        Canvas { context, size in
            guard side > 0, modules.count == side * side else { return }
            let cell = min(size.width, size.height) / CGFloat(side)
            let originX = (size.width - cell * CGFloat(side)) * 0.5
            let originY = (size.height - cell * CGFloat(side)) * 0.5
            context.fill(Path(CGRect(origin: .zero, size: size)), with: .color(.white))
            for y in 0..<side {
                for x in 0..<side {
                    if modules[y * side + x] != 0 {
                        let rect = CGRect(
                            x: originX + CGFloat(x) * cell,
                            y: originY + CGFloat(y) * cell,
                            width: ceil(cell),
                            height: ceil(cell)
                        )
                        context.fill(Path(rect), with: .color(.black))
                    }
                }
            }
        }
        .background(Color.white)
        .clipShape(RoundedRectangle(cornerRadius: 12))
    }
}

public struct EmptyStateView: View {
    let systemImage: String
    let message: String
    var actionTitle: String? = nil
    var action: (() -> Void)? = nil

    public var body: some View {
        VStack(spacing: 14) {
            Image(systemName: systemImage)
                .font(.system(size: 40))
                .foregroundStyle(.secondary)
            Text(message)
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .lineSpacing(3)
            if let actionTitle, let action {
                Button(actionTitle, action: action)
                    .buttonStyle(.bordered)
                    .controlSize(.regular)
            }
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

public struct DisclaimerSheet: View {
    let onAccept: () -> Void

    public var body: some View {
        NavigationStack {
            ScrollView {
                Text("""
                Simple Live 是开源直播客户端，内容和服务由各直播平台提供。请遵守所在地区的法律及平台使用规则。

                直播画质、线路、弹幕和账号功能会受平台与网络情况影响。关注、观看记录和设置保存在本机，请在卸载前备份。

                仅与可信设备同步，妥善保管导出文件。作者倡议将本项目用于非商业用途，软件许可为 GPL-3.0-only。
                """)
                .font(.body)
                .lineSpacing(4)
                .padding(20)
            }
            .navigationTitle("免责声明")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("我知道了", action: onAccept)
                }
            }
        }
    }
}

public struct ShareSheet: UIViewControllerRepresentable {
    let items: [Any]

    public init(items: [Any]) {
        self.items = items
    }

    public func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: items, applicationActivities: nil)
    }

    public func updateUIViewController(_ uiViewController: UIActivityViewController, context: Context) {}
}

public enum RoomExternalLauncher {
    public static func openInSourceApp(room: RoomInfo) -> Bool {
        if room.site == "bilibili", FormattingHelpers.validRoomId(room.id),
           let url = URL(string: "bilibili://live/\(room.id)"),
           UIApplication.shared.canOpenURL(url) {
            UIApplication.shared.open(url)
            return true
        }
        if room.site == "douyu", FormattingHelpers.validRoomId(room.id),
           let encoded = "douyuapp://room?liveType=0&rid=\(room.id)".addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed),
           let url = URL(string: "douyulink://?type=90001&schemeUrl=\(encoded)"),
           UIApplication.shared.canOpenURL(url) {
            UIApplication.shared.open(url)
            return true
        }
        if let webUrl = FormattingHelpers.roomUrl(site: room.site, id: room.id) {
            UIApplication.shared.open(webUrl)
            return true
        }
        return false
    }
}
