import Foundation
import Observation

@MainActor
@Observable
public final class DirectoryFeed {
    public let site: String
    public let isCategories: Bool
    public let category: CategoryInfo?
    public let query: String
    public let isAnchors: Bool

    public private(set) var rooms: [RoomInfo] = []
    public private(set) var covers: [String: CardCover] = [:]
    public private(set) var categoryGroups: [(name: String, items: [CategoryInfo])] = []
    public private(set) var loading = false
    public private(set) var refreshing = false
    public private(set) var hasMore = false
    public private(set) var errorMessage: String?

    public var expandedGroups: Set<String> = []
    private let slot = RequestSlot()
    private var page: Int32 = 0
    private var loadedOnce = false

    public var isUnsupported: Bool {
        isAnchors && site == "douyin"
    }

    public init(site: String, isCategories: Bool = false, category: CategoryInfo? = nil, query: String = "", isAnchors: Bool = false) {
        self.site = site
        self.isCategories = isCategories
        self.category = category
        self.query = query
        self.isAnchors = isAnchors
    }

    public func ensureLoaded() {
        if !loadedOnce && !loading && errorMessage == nil && !isUnsupported {
            load(append: false)
        }
    }

    public func cancel() {
        slot.cancel()
        loading = false
        refreshing = false
    }

    public func refresh() {
        load(append: false)
    }

    public func loadMoreIfNeeded(currentRoom: RoomInfo) {
        guard hasMore, !loading, let last = rooms.last, last.roomKey == currentRoom.roomKey else { return }
        load(append: true)
    }

    public func load(append: Bool) {
        guard !isUnsupported else { return }
        if append && (!hasMore || loading) { return }
        let nextPage: Int32 = append ? page + 1 : 1
        refreshing = !append && loadedOnce
        loading = true
        errorMessage = nil

        let siteId = site
        let cat = category
        let q = query
        let anchors = isAnchors
        let isCats = isCategories

        Task {
            do {
                if isCats {
                    let rows = try await slot.run { req in
                        try req.categories(site: siteId)
                    }
                    var seen = Set<String>()
                    var orderedNames: [String] = []
                    var map: [String: [CategoryInfo]] = [:]
                    for row in rows {
                        let key = "\(row.parentId)/\(row.id)"
                        guard seen.insert(key).inserted else { continue }
                        let groupName = row.parentName.isEmpty ? "全部分类" : row.parentName
                        if map[groupName] == nil {
                            orderedNames.append(groupName)
                            map[groupName] = []
                        }
                        map[groupName]?.append(row)
                    }
                    categoryGroups = orderedNames.map { ($0, map[$0] ?? []) }
                    loadedOnce = true
                    page = 1
                } else {
                    let (result, fetchedCovers) = try await slot.run { req -> (RoomPage, [String: CardCover]) in
                        let roomPage: RoomPage
                        if let cat {
                            roomPage = try req.categoryRooms(site: siteId, category: cat, page: nextPage)
                        } else if anchors {
                            roomPage = try req.searchAnchors(site: siteId, keyword: q, page: nextPage)
                        } else if !q.isEmpty {
                            roomPage = try req.search(site: siteId, keyword: q, page: nextPage)
                        } else {
                            roomPage = try req.recommend(site: siteId, page: nextPage)
                        }
                        let tempCovers = siteId == "douyin" ? (try? req.takeCardCovers()) ?? [:] : [:]
                        return (roomPage, tempCovers)
                    }
                    if !append {
                        covers = fetchedCovers
                        rooms = deduplicate(result.rooms)
                        hasMore = result.hasMore && !rooms.isEmpty
                    } else {
                        for (id, cover) in fetchedCovers {
                            covers[id] = cover
                        }
                        let previousCount = rooms.count
                        rooms = deduplicate(rooms + result.rooms)
                        hasMore = result.hasMore && rooms.count > previousCount
                    }
                    loadedOnce = true
                    page = nextPage
                }
            } catch let error as LiveError {
                if error != .Cancelled {
                    errorMessage = error.publicMessage
                }
            } catch {
                errorMessage = error.userFacingMessage
            }
            loading = false
            refreshing = false
        }
    }

    private func deduplicate(_ list: [RoomInfo]) -> [RoomInfo] {
        var seen = Set<String>()
        var output: [RoomInfo] = []
        output.reserveCapacity(list.count)
        for item in list {
            if seen.insert(item.roomKey).inserted {
                output.append(item)
            }
        }
        return output
    }
}

@MainActor
@Observable
public final class SiteShelf {
    public let isCategories: Bool
    public let query: String
    public let isAnchors: Bool
    private var feeds: [String: DirectoryFeed] = [:]

    public init(isCategories: Bool = false, query: String = "", isAnchors: Bool = false) {
        self.isCategories = isCategories
        self.query = query
        self.isAnchors = isAnchors
    }

    public func feed(for site: String) -> DirectoryFeed {
        if let existing = feeds[site] { return existing }
        let created = DirectoryFeed(site: site, isCategories: isCategories, query: query, isAnchors: isAnchors)
        feeds[site] = created
        return created
    }

    public func cancelAll() {
        for feed in feeds.values {
            feed.cancel()
        }
    }
}
