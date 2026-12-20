import Foundation

extension Collection {
    var listName: String {
        switch self {
        case .favorites: return "关注"
        case .history: return "历史"
        case .keywords: return "屏蔽词"
        case .tags: return "分组"
        }
    }
}

enum LibraryFile: Hashable, Sendable {
    case archive
    case json(Collection)

    static let choices: [LibraryFile] = [.archive, .json(.favorites), .json(.tags), .json(.history), .json(.keywords)]

    var title: String {
        switch self {
        case .archive: return "ZIP 备份"
        case let .json(list): return "\(list.listName) · JSON"
        }
    }

    var filename: String {
        switch self {
        case .archive: return "SimpleLive_backup"
        case .json(.favorites): return "SimpleLive_follows"
        case .json(.history): return "SimpleLive_histories"
        case .json(.keywords): return "SimpleLive_blocked_word"
        case .json(.tags): return "SimpleLive_Tags"
        }
    }

    var limit: Int {
        switch self {
        case .archive: return 32 * 1024 * 1024
        case .json(.keywords): return 64 * 1024
        case .json: return 8 * 1024 * 1024
        }
    }

    enum Problem: Error { case unreadable, tooLarge, empty, changed }

    enum Input: Sendable {
        case archive(ZipImport, [Collection])
        case json(Collection, Data)
    }

    func load(_ url: URL) async throws -> Input {
        let access = FileAccess()
        return try await withTaskCancellationHandler(operation: {
            let value = try await bridgeWork { try access.read(url, format: self) }
            try Task.checkCancellation()
            return value
        }, onCancel: { access.cancel() })
    }

    func export(store: RoomStore = .shared) async throws -> Data {
        let bytes: Data
        switch self {
        case .archive:
            let backup = try await store.backup()
            var encoded = Data()
            while true {
                try Task.checkCancellation()
                let chunk = try backup.readChunk()
                if chunk.isEmpty { break }
                guard chunk.count <= limit - encoded.count else { throw Problem.tooLarge }
                encoded.append(chunk)
            }
            bytes = encoded
        case let .json(list):
            bytes = try await store.export(list)
        }
        guard !bytes.isEmpty, bytes.count <= limit else { throw Problem.tooLarge }
        return bytes
    }

    /// 不依赖文件提供者声明的长度。读到上限后再读一个字节，防止截断成另一份合法输入。
    func decode(_ url: URL, check: () throws -> Void) throws -> Input {
        try check()
        let keys: Set<URLResourceKey> = [.fileSizeKey, .isRegularFileKey, .isSymbolicLinkKey]
        let info = try url.resourceValues(forKeys: keys)
        guard info.isRegularFile == true, info.isSymbolicLink != true else { throw Problem.unreadable }
        if let size = info.fileSize, size > limit { throw Problem.tooLarge }
        let stream = try FileHandle(forReadingFrom: url)
        defer { try? stream.close() }
        let zip = self == .archive ? ZipImport() : nil
        var json = Data()
        var count = 0
        while true {
            try check()
            let chunkSize = min(64 * 1024, limit + 1 - count)
            guard let chunk = try stream.read(upToCount: chunkSize), !chunk.isEmpty else { break }
            count += chunk.count
            guard count <= limit else { throw Problem.tooLarge }
            if let zip { try zip.append(chunk: chunk) }
            else { json.append(chunk) }
        }
        try check()
        guard count > 0 else { throw Problem.empty }
        if let size = info.fileSize, size != count { throw Problem.changed }
        if let zip { return .archive(zip, try zip.finish()) }
        guard case let .json(list) = self else { throw Problem.unreadable }
        return .json(list, json)
    }
}

/// 每次选取独立协调，取消和工作队列通过锁共享唯一的中止标记。不给文件创建持久访问书签。
private final class FileAccess: @unchecked Sendable {
    private let coordinator = NSFileCoordinator(filePresenter: nil)
    private let lock = NSLock()
    private var cancelled = false

    func cancel() {
        lock.lock()
        cancelled = true
        lock.unlock()
        coordinator.cancel()
    }

    private func check() throws {
        lock.lock()
        defer { lock.unlock() }
        if cancelled { throw CancellationError() }
    }

    func read(_ url: URL, format: LibraryFile) throws -> LibraryFile.Input {
        guard url.isFileURL else { throw LibraryFile.Problem.unreadable }
        try check()
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        var error: NSError?
        var result: Result<LibraryFile.Input, Error>?
        coordinator.coordinate(readingItemAt: url, options: .withoutChanges, error: &error) { source in
            result = Result { try format.decode(source, check: self.check) }
        }
        try check()
        guard error == nil, let result else { throw LibraryFile.Problem.unreadable }
        return try result.get()
    }
}
