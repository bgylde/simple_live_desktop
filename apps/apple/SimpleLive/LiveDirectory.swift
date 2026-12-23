import Foundation

enum LiveSite: String, CaseIterable, Identifiable {
    case huya, douyu, bilibili, douyin

    var id: String { rawValue }
    var title: String {
        switch self {
        case .huya: return "虎牙"
        case .douyu: return "斗鱼"
        case .bilibili: return "哔哩哔哩"
        case .douyin: return "抖音"
        }
    }
}

struct RoomKey: Hashable {
    let site: String
    let id: String
    var siteTitle: String { LiveSite(rawValue: site)?.title ?? site }
}

extension RoomInfo {
    var key: RoomKey { RoomKey(site: site, id: id) }
    var displayName: String { anchor.isEmpty ? "房间 \(id)" : anchor }
}

enum DirectoryTab: String, CaseIterable {
    case follows = "关注", history = "历史", recommend = "推荐", category = "分区", search = "搜索"

    var local: Bool { self == .follows || self == .history }
}

struct DirectoryQuery: Equatable {
    var tab = DirectoryTab.follows
    var site = LiveSite.huya
    var category: CategoryInfo?
    var keyword = ""
    var page: Int32 = 1

    mutating func reset(tab: DirectoryTab? = nil, site: LiveSite? = nil) {
        self = DirectoryQuery(tab: tab ?? self.tab, site: site ?? self.site)
    }

    func fetch() async throws -> DirectoryPage {
        if tab.local {
            return try await RoomStore.shared.page(history: tab == .history, page: page)
        }
        return try await withSiteRequest { request in
            switch tab {
            case .category:
                guard let category else {
                    return DirectoryPage(categories: try request.categories(site: site.id))
                }
                return DirectoryPage(try request.categoryRooms(site: site.id, category: category, page: page))
            case .search:
                guard !keyword.isEmpty else { return DirectoryPage() }
                return DirectoryPage(try request.search(site: site.id, keyword: keyword, page: page))
            case .recommend:
                return DirectoryPage(try request.recommend(site: site.id, page: page))
            default:
                throw LiveError.InvalidInput
            }
        }
    }
}

struct DirectoryPage {
    let rooms: [RoomInfo]
    let categories: [CategoryInfo]
    let more: Bool

    init(_ page: RoomPage? = nil, categories: [CategoryInfo] = []) {
        var keys = Set<RoomKey>()
        rooms = (page?.rooms ?? []).filter { keys.insert($0.key).inserted }
        var groups = Set<CategoryInfo>()
        self.categories = categories.filter { groups.insert($0).inserted }
        more = page?.hasMore ?? false
    }
}

/// 只切出当前页的待核对序号。保留来源中的位置，不能按跳过的记录重新编号。
struct ImportReviewPage {
    static let size = 32
    let number: Int
    let total: Int
    let rows: ArraySlice<Int32>

    init(_ source: [Int32], page: Int) {
        let count = max(1, (source.count + Self.size - 1) / Self.size)
        let current = min(max(1, page), count)
        let start = (current - 1) * Self.size
        total = count
        number = current
        rows = source[start..<min(start + Self.size, source.count)]
    }
}

struct KeywordSnapshot: Sendable {
    let words: [String]
    let revision: UInt64
    var text: String { words.joined(separator: "\n") }

    /// Swift 的字符串相等会合并规范等价的 Unicode 序列，共享库按 UTF-8 原值匹配。
    static func equal(_ left: [String], _ right: [String]) -> Bool {
        left.elementsEqual(right) { $0.utf8.elementsEqual($1.utf8) }
    }
}

/// 只从用户手工编辑的多行文本构造。文件导入继续使用 Rust 的预览和确认句柄。
struct KeywordEdit: Sendable {
    enum Problem: Error { case control(Int), tooLong(Int), tooMany, tooLarge }

    let original: KeywordSnapshot
    let words: [String]
    let bytes: Data
    let added: Int
    let removed: Int
    let duplicates: Int
    var changed: Bool { added + removed > 0 }

    init(_ text: String, original: KeywordSnapshot) throws {
        guard text.utf8.count <= 65536 else { throw Problem.tooLarge }
        let lines = text.split(omittingEmptySubsequences: false) { $0 == "\n" || $0 == "\r\n" || $0 == "\r" }
        var seen = Set<Data>()
        var unique = [String]()
        var repeated = 0
        for (index, line) in lines.enumerated() {
            let scalars = line.unicodeScalars
            guard !scalars.contains(where: { $0.properties.generalCategory == .control })
            else { throw Problem.control(index + 1) }
            guard let first = scalars.firstIndex(where: { !$0.properties.isWhitespace }),
                  let last = scalars.lastIndex(where: { !$0.properties.isWhitespace }) else { continue }
            let word = String(scalars[first...last])
            guard word.utf16.count <= 64 else { throw Problem.tooLong(index + 1) }
            guard seen.insert(Data(word.utf8)).inserted else { repeated += 1; continue }
            guard unique.count < 256 else { throw Problem.tooMany }
            unique.append(word)
        }
        let old = Set(original.words.map { Data($0.utf8) })
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.withoutEscapingSlashes]
        let data = try encoder.encode(unique)
        guard data.count <= 65536 else { throw Problem.tooLarge }
        self.original = original
        words = unique
        bytes = data
        added = seen.subtracting(old).count
        removed = old.subtracting(seen).count
        duplicates = repeated
    }
}

/// 分开保存列表开关和本机普通词。第一版即使隐藏列表也要发送，以便屏幕批次能核对版本。
struct RoomChatFilter {
    private(set) var config = ChatListConfig(revision: 0, messages: false, superChats: false,
                                            blocked: [], patterns: [])

    mutating func update(list: Bool, blocked: [String]) -> Bool {
        guard config.revision == 0 || list != config.messages ||
            !KeywordSnapshot.equal(blocked, config.blocked) else { return false }
        config = ChatListConfig(revision: config.revision + 1, messages: list, superChats: list,
                                blocked: blocked, patterns: [])
        return true
    }
}

/// 所有窗口共享同一个 Rust SQLite 句柄。UserDefaults 只保存设备偏好。
actor RoomStore {
    static let shared = RoomStore()
    static let listsChanged = Notification.Name("org.simplelive.listsChanged")
    private var opened: LiveLibrary?
    private(set) var exchangeRevision: UInt64 = 0

    init(opened: LiveLibrary? = nil) { self.opened = opened }

    private func library() throws -> LiveLibrary {
        if let opened { return opened }
        let directory = try FileManager.default.url(for: .applicationSupportDirectory,
            in: .userDomainMask, appropriateFor: nil, create: true)
        let path = directory.resolvingSymlinksInPath().appendingPathComponent("simple-live.sqlite3")
        let db = try LiveLibrary(path: path.path)
        opened = db
        return db
    }

    func page(history: Bool, page: Int32) throws -> DirectoryPage {
        let db = try library()
        // Rust 将越界页折回末页。先查前一页，避免删除最后一项后仍显示错误页码。
        if page > 1 {
            let previous = try db.rooms(history: history, page: page - 1)
            if !previous.hasMore { return DirectoryPage() }
        }
        return DirectoryPage(try db.rooms(history: history, page: page))
    }

    func followed(_ room: RoomInfo) throws -> Bool {
        try library().followed(site: room.site, id: room.id)
    }

    func follow(_ room: RoomInfo, enabled: Bool) throws {
        try library().follow(room: room, enabled: enabled)
    }

    func watched(_ room: RoomInfo) throws { try library().watched(room: room) }
    func forget(_ room: RoomInfo) throws { try library().forget(site: room.site, id: room.id) }
    func keywords() throws -> [String] { try library().keywords() }

    func keywordSnapshot() throws -> KeywordSnapshot {
        try Task.checkCancellation()
        return KeywordSnapshot(words: try keywords(), revision: exchangeRevision)
    }

    /// 同一个 actor 上连续校验并提交，中间不挂起。未改动的词表不能消耗上次撤销记录。
    func saveKeywords(_ edit: KeywordEdit) throws -> KeywordSnapshot {
        try Task.checkCancellation()
        let db = try library()
        guard exchangeRevision == edit.original.revision,
              KeywordSnapshot.equal(try db.keywords(), edit.original.words) else { throw LiveError.Expired }
        guard edit.changed else { return edit.original }
        try db.saveKeywords(data: edit.bytes)
        listsUpdated()
        return KeywordSnapshot(words: edit.words, revision: exchangeRevision)
    }

    func preview(_ collection: Collection, data: Data) throws -> ImportSummary {
        try Task.checkCancellation()
        return try library().preview(collection: collection, data: data)
    }

    func preview(_ collection: Collection, archive: ZipImport) throws -> ImportSummary {
        try Task.checkCancellation()
        return try archive.preview(library: library(), collection: collection)
    }

    func export(_ collection: Collection) throws -> Data {
        try Task.checkCancellation()
        return try library().exportList(collection: collection)
    }

    func backup() throws -> ListBackup {
        try Task.checkCancellation()
        return try library().listBackup()
    }

    func database() throws -> LiveLibrary {
        try Task.checkCancellation()
        return try library()
    }

    enum Change: Sendable {
        case merge(ImportPlan)
        case replace(ImportPlan)
        case undo(UInt64)
    }

    private func listsUpdated() {
        exchangeRevision &+= 1
        NotificationCenter.default.post(name: Self.listsChanged, object: nil)
    }

    /// 预览版本由 Store 校验。撤销额外核对本进程的确认序号，避免撤销另一窗口刚做的写入。
    func apply(_ change: Change) throws -> Int32 {
        try Task.checkCancellation()
        let db = try library()
        let count: Int32
        switch change {
        case let .merge(plan):
            count = try db.merge(plan: plan)
        case let .replace(plan):
            count = try db.replace(plan: plan.prepareReplacement())
        case let .undo(expected):
            guard expected == exchangeRevision else { throw LiveError.Expired }
            count = try db.undo()
        }
        if count > 0 { listsUpdated() }
        return count
    }
}

/// FFI 提供同步阻塞接口。目录、进房与聊天读取均离开主线程，不占用 Swift 协作线程池等待网络。
func bridgeWork<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
    try Task.checkCancellation()
    return try await withCheckedThrowingContinuation { completion in
        DispatchQueue.global(qos: .userInitiated).async {
            completion.resume(with: Result { try work() })
        }
    }
}

func withSiteRequest<T: Sendable>(_ work: @escaping @Sendable (SiteRequest) throws -> T) async throws -> T {
    let request = SiteRequest()
    return try await withTaskCancellationHandler(operation: {
        let result = try await bridgeWork { try work(request) }
        try Task.checkCancellation()
        return result
    }, onCancel: { request.cancel() })
}

func liveMessage(_ error: Error) -> String {
    guard let error = error as? LiveError else { return "操作未完成，请重试" }
    switch error {
    case .Cancelled: return "已取消"
    case .InvalidInput: return "请检查站点和输入内容"
    case .NotFound: return "未找到房间"
    case .Offline: return "主播未开播"
    case .Forbidden, .VerificationRequired: return "站点要求验证，当前无法访问"
    case .Expired: return "播放凭据已过期，请重新进房"
    case .Unsupported: return "该站点或线路暂不支持此操作"
    case .RateLimited: return "访问过于频繁，请稍后重试"
    case .Timeout, .Network: return "连接失败，请检查网络后重试"
    case .Malformed: return "暂时无法识别站点数据"
    case .Storage: return "无法访问本机资料"
    }
}
