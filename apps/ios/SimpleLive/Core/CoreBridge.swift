import Foundation
import ImageIO
import UIKit

public final class RequestSlot: @unchecked Sendable {
    private let lock = NSLock()
    private var current: SiteRequest?
    private var generation: UInt64 = 0
    private static let queue = DispatchQueue(label: "com.simplelive.ffi", qos: .userInitiated, attributes: .concurrent)

    public init() {}

    deinit {
        cancel()
    }

    public func cancel() {
        lock.lock()
        generation &+= 1
        let request = current
        current = nil
        lock.unlock()
        request?.cancel()
    }

    private func replace() -> (SiteRequest, UInt64) {
        let next = SiteRequest()
        lock.lock()
        generation &+= 1
        let token = generation
        let previous = current
        current = next
        lock.unlock()
        previous?.cancel()
        return (next, token)
    }

    private func isCurrent(_ token: UInt64) -> Bool {
        lock.lock()
        let ok = generation == token
        lock.unlock()
        return ok
    }

    private func clearIfCurrent(_ token: UInt64) {
        lock.lock()
        if generation == token {
            current = nil
        }
        lock.unlock()
    }

    public func run<T: Sendable>(_ work: @escaping @Sendable (SiteRequest) throws -> T) async throws -> T {
        let (request, token) = replace()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                Self.queue.async { [weak self] in
                    guard let self, self.isCurrent(token) else {
                        continuation.resume(throwing: LiveError.Cancelled)
                        return
                    }
                    do {
                        let result = try work(request)
                        if self.isCurrent(token) {
                            self.clearIfCurrent(token)
                            continuation.resume(returning: result)
                        } else {
                            continuation.resume(throwing: LiveError.Cancelled)
                        }
                    } catch {
                        self.clearIfCurrent(token)
                        continuation.resume(throwing: error)
                    }
                }
            }
        } onCancel: { [weak self] in
            self?.cancel()
        }
    }
}

public enum FFIWork {
    private static let queue = DispatchQueue(label: "com.simplelive.ffi.bg", qos: .userInitiated, attributes: .concurrent)

    public static func run<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            queue.async {
                do {
                    continuation.resume(returning: try work())
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }
}

public actor LibraryActor {
    private let path: String
    private var handle: LiveLibrary?
    private var onLocalMutation: (@Sendable () -> Void)?

    public static func resolveDatabasePath(in directory: URL) -> String {
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        // 先创建目录再解析符号链接，覆盖 iOS 真机 /var -> /private/var 及 LiveContainer 容器重定向。
        // 仅解析父目录，不解析 library.db 文件本体，保留 SQLite SQLITE_OPEN_NOFOLLOW 保护。
        var canonicalDir = directory.resolvingSymlinksInPath()
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? canonicalDir.setResourceValues(values)
        return canonicalDir.appendingPathComponent("library.db").path
    }

    public init() {
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
        let dir = support.appendingPathComponent("SimpleLive", isDirectory: true)
        self.path = Self.resolveDatabasePath(in: dir)
    }

    public init(databasePath: String) {
        self.path = databasePath
    }

    private func library() throws -> LiveLibrary {
        if let handle { return handle }
        let opened = try LiveLibrary(path: path)
        handle = opened
        return opened
    }

    public func setMutationHandler(_ handler: (@Sendable () -> Void)?) {
        onLocalMutation = handler
    }

    public func dbHandle() throws -> LiveLibrary {
        try library()
    }

    public func withLibrary<T: Sendable>(_ operation: @Sendable (LiveLibrary) throws -> T) throws -> T {
        let db = try library()
        return try operation(db)
    }

    public func favorites() throws -> [RoomInfo] {
        let db = try library()
        var all: [RoomInfo] = []
        var page: Int32 = 1
        while true {
            let result = try db.rooms(history: false, page: page)
            all.append(contentsOf: result.rooms)
            if !result.hasMore { break }
            page += 1
        }
        return all
    }

    public func watchHistory() throws -> [WatchInfo] {
        let db = try library()
        var all: [WatchInfo] = []
        var page: Int32 = 1
        while true {
            let result = try db.watchHistory(page: page)
            all.append(contentsOf: result.records)
            if !result.hasMore { break }
            page += 1
        }
        return all
    }

    public func tagsData() throws -> Data {
        try library().exportList(collection: .tags)
    }

    public func saveTags(expected: Data, next: Data) throws {
        try library().saveFavoriteTags(expected: expected, data: next)
        onLocalMutation?()
    }

    public func isFollowed(site: String, id: String) throws -> Bool {
        try library().followed(site: site, id: id)
    }

    public func setFollow(room: RoomInfo, enabled: Bool) throws {
        try library().follow(room: room, enabled: enabled)
        onLocalMutation?()
    }

    public func recordWatch(room: RoomInfo) throws {
        try library().watched(room: room)
        onLocalMutation?()
    }

    public func removeHistory(site: String, id: String) throws {
        try library().forget(site: site, id: id)
        onLocalMutation?()
    }

    public func clearHistory() throws {
        try library().clearHistory()
        onLocalMutation?()
    }

    public func keywords() throws -> [String] {
        try library().keywords()
    }

    public func saveKeywords(_ words: [String]) throws {
        let data = try JSONSerialization.data(withJSONObject: words)
        try library().saveKeywords(data: data)
        onLocalMutation?()
    }

    public func undo() throws -> Int32 {
        try library().undo()
    }
}

@MainActor
public final class WebDavAutoSync {
    private let settings: AppSettings
    private let library: LibraryActor
    public var onSynced: ((String, Bool) -> Void)?
    private var debounceTask: Task<Void, Never>?
    private var inFlight = false

    public init(settings: AppSettings, library: LibraryActor, onSynced: ((String, Bool) -> Void)? = nil) {
        self.settings = settings
        self.library = library
        self.onSynced = onSynced
    }

    public func syncOnStart() {
        guard settings.davConfigured && settings.davAutoOnStart else { return }
        runNow()
    }

    public func scheduleAfterChange() {
        guard settings.davConfigured && settings.davAutoOnChange else { return }
        debounceTask?.cancel()
        debounceTask = Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: 8_000_000_000)
            guard !Task.isCancelled else { return }
            self?.runNow()
        }
    }

    public func stop() {
        debounceTask?.cancel()
        debounceTask = nil
    }

    private func runNow() {
        guard settings.davConfigured && !inFlight else { return }
        let url = settings.davUrl
        let user = settings.davUsername
        let hasPassword = settings.davHasPassword
        inFlight = true
        Task { @MainActor [weak self] in
            defer { self?.inFlight = false }
            guard let self else { return }
            do {
                let db = try await self.library.dbHandle()
                let result = try await FFIWork.run { () -> DavSyncResultFfi? in
                    var secret: Data
                    if hasPassword {
                        guard let loaded = WebDavCredentialStore.loadPassword() else { return nil }
                        secret = loaded
                    } else {
                        secret = Data()
                    }
                    defer {
                        if !secret.isEmpty {
                            secret.resetBytes(in: 0..<secret.count)
                        }
                    }
                    let req = SiteRequest()
                    return try req.davSync(
                        library: db,
                        address: url,
                        user: user,
                        password: secret,
                        mode: .bidirectional,
                        allowReplaceLegacyExtras: false,
                        singleCollection: nil
                    )
                }
                if case .synced(let report) = result {
                    self.settings.recordDavSync(
                        summary: report.summary,
                        remoteChanged: report.remoteChanged,
                        localChanged: report.localChanged
                    )
                    self.onSynced?(report.summary, report.localChanged)
                }
            } catch {
                // 后台自动同步静默失败，下次变更或手动同步再重试。
            }
        }
    }
}

extension LiveError {
    public var publicMessage: String {
        switch self {
        case .Cancelled: return "操作已取消"
        case .InvalidInput: return "输入内容无效，请检查后重试"
        case .NotFound: return "未找到相关内容"
        case .Offline: return "主播暂未开播"
        case .Forbidden: return "站点限制访问，请稍后再试或登录账号"
        case .VerificationRequired: return "请在原站完成验证"
        case .Expired: return "内容已过期，请刷新后重试"
        case .Unsupported: return "暂不支持此内容或格式"
        case .RateLimited: return "请求过于频繁，请稍后再试"
        case .Timeout: return "网络请求超时，请检查网络连接"
        case .Network: return "网络连接失败，请稍后重试"
        case .Malformed: return "数据格式无法识别"
        case .Storage: return "本机存储暂不可用"
        }
    }
}

extension Error {
    public var userFacingMessage: String {
        if let live = self as? LiveError {
            return live.publicMessage
        }
        return "操作未完成，请稍后重试"
    }
}

public extension RoomInfo {
    var roomKey: String { "\(site):\(id)" }
    var memberId: String { "\(site)_\(id)" }
    var displayName: String {
        if !anchor.isEmpty { return anchor }
        if !title.isEmpty { return title }
        return id
    }
    var displayTitle: String {
        title.isEmpty ? displayName : title
    }
}

public final class CardCoverCache: @unchecked Sendable {
    public static let shared = CardCoverCache()
    private let cache = NSCache<NSString, UIImage>()

    private init() {
        cache.countLimit = 120
        cache.totalCostLimit = 48 * 1024 * 1024
    }

    public func image(forKey key: String) -> UIImage? {
        cache.object(forKey: key as NSString)
    }

    public func set(_ image: UIImage, forKey key: String) {
        let cost = Int(image.size.width * image.size.height * image.scale * image.scale * 4)
        cache.setObject(image, forKey: key as NSString, cost: max(1, cost))
    }

    public func removeAll() {
        cache.removeAllObjects()
    }
}

public enum ImageLoader {
    private static let session: URLSession = {
        let config = URLSessionConfiguration.default
        config.urlCache = URLCache(memoryCapacity: 32 * 1024 * 1024, diskCapacity: 64 * 1024 * 1024)
        config.timeoutIntervalForRequest = 10
        config.timeoutIntervalForResource = 20
        config.httpMaximumConnectionsPerHost = 6
        return URLSession(configuration: config)
    }()

    public static func load(url: URL, maxPixelSize: CGFloat = 720) async -> UIImage? {
        let key = url.absoluteString
        if let cached = CardCoverCache.shared.image(forKey: key) {
            return cached
        }
        var request = URLRequest(url: url)
        request.setValue("Mozilla/5.0", forHTTPHeaderField: "User-Agent")
        guard let (data, response) = try? await session.data(for: request),
              let http = response as? HTTPURLResponse,
              (200...299).contains(http.statusCode),
              data.count <= 8 * 1024 * 1024,
              let image = decodeImage(data: data, maxPixelSize: maxPixelSize) else {
            return nil
        }
        CardCoverCache.shared.set(image, forKey: key)
        return image
    }

    public static func loadTemporaryCover(_ cover: CardCover, slot: RequestSlot, maxPixelSize: CGFloat = 720) async -> UIImage? {
        let key = "temp:\(cover.cacheKey())"
        if let cached = CardCoverCache.shared.image(forKey: key) {
            return cached
        }
        guard let bytes = try? await slot.run({ req in
            try req.readCardCover(cover: cover)
        }), bytes.count <= 8 * 1024 * 1024, let image = decodeImage(data: bytes, maxPixelSize: maxPixelSize) else {
            return nil
        }
        CardCoverCache.shared.set(image, forKey: key)
        return image
    }

    private static func decodeImage(data: Data, maxPixelSize: CGFloat) -> UIImage? {
        let sourceOptions: [CFString: Any] = [kCGImageSourceShouldCache: false]
        guard let source = CGImageSourceCreateWithData(data as CFData, sourceOptions as CFDictionary) else {
            return UIImage(data: data)
        }
        let thumbOptions: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: max(64, maxPixelSize),
        ]
        if let cgImage = CGImageSourceCreateThumbnailAtIndex(source, 0, thumbOptions as CFDictionary) {
            return UIImage(cgImage: cgImage)
        }
        return UIImage(data: data)
    }
}
