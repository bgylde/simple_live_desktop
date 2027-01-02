import Foundation
import Observation

@MainActor
@Observable
public final class FollowFeed {
    private let app: AppContainer
    private var rooms: [RoomInfo] = []
    private var byMember: [String: RoomInfo] = [:]
    private var rawTagsData = Data("[]".utf8)
    private var tagNames: [String: String] = [:]
    private var statuses: [String: FollowStatus] = [:]
    private var cardCovers: [String: CardCover] = [:]
    private var recentCache: [String: (status: FollowStatus, until: TimeInterval)] = [:]
    private var limitedUntil: TimeInterval = 0
    private var activeRequests: [SiteRequest] = []
    private var refreshTask: Task<Void, Never>?
    private var generation: UInt64 = 0
    private var nowEpoch: Int64 = Int64(Date().timeIntervalSince1970)

    public private(set) var tags: [FollowTag] = []
    public private(set) var loading = false
    public private(set) var saving = false
    public private(set) var errorMessage: String?

    public var totalCount: Int { rooms.count }

    public init(app: AppContainer) {
        self.app = app
    }

    public func status(for room: RoomInfo) -> Bool? {
        statuses[room.roomKey]?.live
    }

    public func previewTitle(for room: RoomInfo) -> String? {
        guard let title = statuses[room.roomKey]?.title, !title.isEmpty else { return nil }
        return title
    }

    public func previewCover(for room: RoomInfo) -> String? {
        guard let cover = statuses[room.roomKey]?.cover, !cover.isEmpty else { return nil }
        return cover
    }

    public func previewOnline(for room: RoomInfo) -> Int64? {
        guard statuses[room.roomKey]?.live == true, let online = statuses[room.roomKey]?.online, online > 0 else { return nil }
        return online
    }

    public func cardCover(for room: RoomInfo) -> CardCover? {
        cardCovers[room.roomKey]
    }

    public func duration(for room: RoomInfo) -> String? {
        guard let st = statuses[room.roomKey], st.live else { return nil }
        return FormattingHelpers.liveDuration(startedAt: st.startedAt, now: nowEpoch)
    }

    public func tagName(for room: RoomInfo) -> String? {
        tagNames[room.memberId]
    }

    public func filtered(filter: String, query: String) -> [RoomInfo] {
        let source: [RoomInfo]
        if filter.hasPrefix("tag/"), let group = tags.first(where: { "tag/\($0.id)" == filter }) {
            source = group.members.compactMap { byMember[$0] }.sorted { rank($0) > rank($1) }
        } else {
            source = rooms
        }
        return source.filter { room in
            let matchesFilter: Bool
            switch filter {
            case "live": matchesFilter = status(for: room) == true
            case "offline": matchesFilter = status(for: room) == false
            default: matchesFilter = true
            }
            return matchesFilter && FormattingHelpers.matchesSearch(
                site: room.site, id: room.id, title: room.title, anchor: room.anchor, query: query
            )
        }
    }

    public func tickClock() {
        nowEpoch = Int64(Date().timeIntervalSince1970)
    }

    public func cancel() {
        generation &+= 1
        refreshTask?.cancel()
        refreshTask = nil
        for req in activeRequests { req.cancel() }
        activeRequests.removeAll()
        loading = false
    }

    public func load(reuseRecent: Bool = false) {
        cancel()
        let token = generation
        loading = true
        errorMessage = nil

        Task {
            do {
                let rows = try await app.library.favorites()
                let tagsData = try await app.library.tagsData()
                guard generation == token else { return }

                applyTagsSnapshot(tagsData)
                rooms = rows
                byMember = Dictionary(uniqueKeysWithValues: rows.map { ($0.memberId, $0) })

                let now = CFAbsoluteTimeGetCurrent()
                recentCache = recentCache.filter { byMember[$0.key] != nil }
                statuses.removeAll()
                if reuseRecent {
                    for row in rows {
                        if let cached = recentCache[row.memberId], now < cached.until {
                            statuses[row.roomKey] = cached.status
                        }
                    }
                }
                rooms.sort { rank($0) > rank($1) }

                if reuseRecent && now < limitedUntil && !rows.isEmpty {
                    errorMessage = LiveError.RateLimited.publicMessage
                    loading = false
                    return
                }
                limitedUntil = 0

                let pending = rows.filter { statuses[$0.roomKey] == nil }
                if pending.isEmpty {
                    loading = false
                    return
                }
                await refreshStatuses(rows: pending, token: token)
            } catch {
                guard generation == token else { return }
                loading = false
                errorMessage = error.userFacingMessage
            }
        }
    }

    public func remove(room: RoomInfo) {
        saving = true
        Task {
            do {
                try await app.library.setFollow(room: room, enabled: false)
                app.markFollowChanged()
                rooms.removeAll { $0.roomKey == room.roomKey }
                byMember.removeValue(forKey: room.memberId)
                statuses.removeValue(forKey: room.roomKey)
                recentCache.removeValue(forKey: room.memberId)
            } catch {
                app.notice(error.userFacingMessage)
            }
            saving = false
        }
    }

    public func saveTags(_ nextTags: [FollowTag]) {
        saving = true
        let expected = rawTagsData
        let encoded = Self.encodeTags(nextTags)
        Task {
            do {
                try await app.library.saveTags(expected: expected, next: encoded)
                applyTagsSnapshot(encoded)
                app.markFollowChanged()
            } catch {
                app.notice("保存标签失败，列表可能已更新，请刷新后重试")
                load(reuseRecent: true)
            }
            saving = false
        }
    }

    private func rank(_ room: RoomInfo) -> Int {
        switch statuses[room.roomKey]?.live {
        case .some(true): return 2
        case .some(false): return 1
        case .none: return 0
        }
    }

    private func refreshStatuses(rows: [RoomInfo], token: UInt64) async {
        // Round-robin by platform so no single site receives a burst.
        var grouped: [String: [RoomInfo]] = [:]
        for row in rows { grouped[row.site, default: []].append(row) }
        var queues = Array(grouped.values)
        var ordered: [RoomInfo] = []
        var cursor = 0
        while !queues.isEmpty {
            let idx = cursor % queues.count
            if let first = queues[idx].first {
                queues[idx].removeFirst()
                ordered.append(first)
                if queues[idx].isEmpty { queues.remove(at: idx) } else { cursor += 1 }
            }
        }

        let workerCount = min(app.settings.followWorkerLimit(), ordered.count)
        let queueBox = QueueBox(ordered)

        await withTaskGroup(of: Void.self) { group in
            for _ in 0..<workerCount {
                group.addTask { [weak self] in
                    let req = SiteRequest()
                    await MainActor.run { [weak self] in
                        self?.activeRequests.append(req)
                    }
                    defer {
                        Task { @MainActor [weak self] in
                            self?.activeRequests.removeAll { $0 === req }
                        }
                    }

                    while !Task.isCancelled {
                        guard let room = queueBox.pop() else { break }
                        do {
                            let status = try await FFIWork.run {
                                try req.followStatus(site: room.site, id: room.id)
                            }
                            let tempCover = room.site == "douyin"
                                ? (try? await FFIWork.run { try req.takeCardCover(id: room.id) }) ?? nil
                                : nil
                            guard !Task.isCancelled else { return }
                            await MainActor.run { [weak self] in
                                guard let self, self.generation == token else { return }
                                self.statuses[room.roomKey] = status
                                if let tempCover {
                                    self.cardCovers[room.roomKey] = tempCover
                                } else {
                                    self.cardCovers.removeValue(forKey: room.roomKey)
                                }
                                self.recentCache[room.memberId] = (status, CFAbsoluteTimeGetCurrent() + 60)
                            }
                        } catch let error as LiveError {
                            if error == .Cancelled { return }
                            if error == .RateLimited {
                                await MainActor.run { [weak self] in
                                    guard let self, self.generation == token else { return }
                                    self.limitedUntil = CFAbsoluteTimeGetCurrent() + 60
                                    self.errorMessage = error.publicMessage
                                    self.cancel()
                                }
                                return
                            }
                            if error == .Offline {
                                let offline = FollowStatus(live: false, startedAt: nil, title: nil, cover: nil, online: nil)
                                await MainActor.run { [weak self] in
                                    guard let self, self.generation == token else { return }
                                    self.statuses[room.roomKey] = offline
                                    self.recentCache[room.memberId] = (offline, CFAbsoluteTimeGetCurrent() + 60)
                                }
                            } else {
                                await MainActor.run { [weak self] in
                                    guard let self, self.generation == token, self.errorMessage == nil else { return }
                                    self.errorMessage = error.publicMessage
                                }
                            }
                        } catch {
                            continue
                        }
                    }
                }
            }
        }

        if generation == token {
            tickClock()
            rooms.sort { rank($0) > rank($1) }
            loading = false
        }
    }

    private func applyTagsSnapshot(_ data: Data) {
        rawTagsData = data
        guard let array = (try? JSONSerialization.jsonObject(with: data)) as? [[String: Any]] else {
            tags = []
            tagNames = [:]
            return
        }
        var parsed: [FollowTag] = []
        var names: [String: String] = [:]
        for row in array {
            guard let id = row["id"] as? String,
                  let name = row["tag"] as? String,
                  let members = row["userId"] as? [String] else { continue }
            parsed.append(FollowTag(id: id, name: name, members: Set(members)))
            for m in members { names[m] = name }
        }
        tags = parsed
        tagNames = names
    }

    private static func encodeTags(_ tags: [FollowTag]) -> Data {
        let array: [[String: Any]] = tags.map { tag in
            ["id": tag.id, "tag": tag.name, "userId": Array(tag.members).sorted()]
        }
        return (try? JSONSerialization.data(withJSONObject: array)) ?? Data("[]".utf8)
    }

    private final class QueueBox: @unchecked Sendable {
        private let lock = NSLock()
        private var items: [RoomInfo]

        init(_ items: [RoomInfo]) { self.items = items }

        func pop() -> RoomInfo? {
            lock.lock()
            defer { lock.unlock() }
            return items.isEmpty ? nil : items.removeFirst()
        }
    }
}
