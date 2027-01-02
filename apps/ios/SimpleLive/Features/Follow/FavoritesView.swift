import SwiftUI

public struct FavoritesView: View {
    @Bindable var app: AppContainer
    let reselectToken: Int

    @Environment(\.adaptiveContext) private var context
    @State private var measuredWidth: CGFloat = 0
    @State private var bottomTabInset: CGFloat = 0
    @State private var feed: FollowFeed
    @State private var filter = ""
    @State private var query = ""
    @State private var showTagManager = false
    @State private var editingRoom: RoomInfo?
    @State private var removingRoom: RoomInfo?
    @State private var showSearchAnchor = false
    @State private var showFollowSettings = false
    @State private var autoTimer: Task<Void, Never>?

    public init(app: AppContainer, reselectToken: Int) {
        self.app = app
        self.reselectToken = reselectToken
        _feed = State(initialValue: FollowFeed(app: app))
    }

    public var body: some View {
        let activeWidth = measuredWidth > 0 ? measuredWidth : context.containerSize.width
        let innerWidth = max(0, activeWidth - AppMetrics.pagePadding * 2)
        let listCols = AdaptiveLayoutCalculator.listGridColumns(availableWidth: innerWidth)
        let previewCols = max(2, Int((innerWidth + AppMetrics.gridSpacing) / 192))
        let filterIds = ["", "live", "offline"] + feed.tags.map { "tag/\($0.id)" }
        NavigationStack {
            VStack(spacing: 0) {
                VStack(spacing: 0) {
                    filterStrip
                    Divider()
                    if let error = feed.errorMessage {
                        HStack {
                            Text(error)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            Spacer()
                            Button("重试") { feed.load(reuseRecent: false) }
                                .font(.caption)
                        }
                        .padding(.horizontal, 16)
                        .padding(.vertical, 6)
                    }
                }
                .background(AppMetrics.pageBackground)

                TabView(selection: $filter) {
                    ForEach(filterIds, id: \.self) { id in
                        followPageContent(
                            rows: feed.filtered(filter: id, query: query),
                            cols: app.settings.followPreviewMode ? previewCols : listCols
                        )
                        .tag(id)
                    }
                }
                .tabViewStyle(.page(indexDisplayMode: .never))
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .background(
                GeometryReader { proxy in
                    Color.clear
                        .onAppear {
                            if proxy.size.width > 0 { measuredWidth = proxy.size.width }
                            bottomTabInset = proxy.safeAreaInsets.bottom
                        }
                        .onChange(of: proxy.size.width) { _, w in
                            if w > 0 { measuredWidth = w }
                        }
                        .onChange(of: proxy.safeAreaInsets.bottom) { _, inset in
                            bottomTabInset = inset
                        }
                }
            )
            .background(AppMetrics.pageBackground)
            .ignoresSafeArea(edges: .bottom)
            .navigationTitle("关注用户")
            .navigationBarTitleDisplayMode(.inline)
            .searchable(text: $query, prompt: "主播、平台或房间号")
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button {
                        feed.load(reuseRecent: false)
                    } label: {
                        if feed.loading {
                            ProgressView()
                        } else {
                            Image(systemName: "arrow.clockwise")
                        }
                    }
                    .disabled(feed.loading || feed.saving)
                    .accessibilityLabel("刷新直播状态")
                }
                ToolbarItem(placement: .topBarTrailing) {
                    HStack(spacing: 12) {
                        Button {
                            app.settings.followPreviewMode.toggle()
                        } label: {
                            Image(systemName: app.settings.followPreviewMode ? "list.bullet" : "square.grid.2x2")
                        }
                        .accessibilityLabel(app.settings.followPreviewMode ? "切换为列表视图" : "切换为预览卡片")
                        Menu {
                            Button { showTagManager = true } label: { Label("标签管理", systemImage: "tag") }
                            Button { showSearchAnchor = true } label: { Label("搜索主播", systemImage: "magnifyingglass") }
                            Button { showFollowSettings = true } label: { Label("关注设置", systemImage: "gear") }
                        } label: {
                            Image(systemName: "ellipsis.circle")
                        }
                    }
                }
            }
            .navigationDestination(isPresented: $showSearchAnchor) {
                SearchView(app: app, initialSite: app.settings.siteOrder.first ?? "bilibili", initialAnchors: true)
            }
            .navigationDestination(isPresented: $showFollowSettings) {
                FollowSettingsView(app: app)
            }
            .sheet(isPresented: $showTagManager) {
                TagManagerSheet(feed: feed)
            }
            .sheet(item: Binding(
                get: { editingRoom.map { IdentifiableRoom(room: $0) } },
                set: { editingRoom = $0?.room }
            )) { wrapper in
                AssignTagSheet(feed: feed, room: wrapper.room) {
                    editingRoom = nil
                    showTagManager = true
                }
            }
            .alert("取消关注", isPresented: Binding(
                get: { removingRoom != nil },
                set: { if !$0 { removingRoom = nil } }
            )) {
                Button("取消", role: .cancel) {}
                Button("确定", role: .destructive) {
                    if let room = removingRoom { feed.remove(room: room) }
                }
            } message: {
                Text("确定要取消关注「\(removingRoom?.displayName ?? "")」吗？")
            }
            .onAppear {
                feed.load(reuseRecent: true)
                startAutoRefresh()
            }
            .onDisappear {
                autoTimer?.cancel()
                autoTimer = nil
                feed.cancel()
            }
            .onChange(of: app.followRevision) { _, _ in
                feed.load(reuseRecent: true)
            }
            .onChange(of: reselectToken) { _, _ in
                feed.load(reuseRecent: false)
            }
        }
    }

    @ViewBuilder
    private func followPageContent(rows: [RoomInfo], cols: Int) -> some View {
        if rows.isEmpty && !feed.loading {
            EmptyStateView(
                systemImage: "heart",
                message: feed.totalCount == 0 ? "还没有关注的主播" : "没有符合条件的关注",
                actionTitle: feed.totalCount == 0 ? "搜索主播" : "刷新状态",
                action: {
                    if feed.totalCount == 0 { showSearchAnchor = true }
                    else { feed.load(reuseRecent: false) }
                }
            )
        } else {
            ScrollView {
                LazyVGrid(
                    columns: Array(repeating: GridItem(.flexible(), spacing: AppMetrics.gridSpacing, alignment: .top), count: cols),
                    spacing: AppMetrics.compactSpacing
                ) {
                    ForEach(rows, id: \.roomKey) { room in
                        Group {
                            if app.settings.followPreviewMode {
                                FollowPreviewCard(
                                    room: room,
                                    isLive: feed.status(for: room),
                                    loading: feed.loading,
                                    title: feed.previewTitle(for: room) ?? room.displayTitle,
                                    coverUrl: feed.previewCover(for: room) ?? room.cover,
                                    temporaryCover: feed.cardCover(for: room),
                                    online: feed.previewOnline(for: room),
                                    detail: feed.duration(for: room) ?? feed.tagName(for: room),
                                    onTap: { app.openRoom(room) }
                                )
                            } else {
                                FollowRowCard(
                                    room: room,
                                    isLive: feed.status(for: room),
                                    loading: feed.loading,
                                    detail: feed.duration(for: room) ?? feed.tagName(for: room),
                                    onTap: { app.openRoom(room) },
                                    onUnfollow: { removingRoom = room }
                                )
                            }
                        }
                        .contextMenu {
                            Button {
                                editingRoom = room
                            } label: {
                                Label("设置标签", systemImage: "tag")
                            }
                            Button(role: .destructive) {
                                removingRoom = room
                            } label: {
                                Label("取消关注", systemImage: "heart.slash")
                            }
                        }
                    }
                }
                .padding(.horizontal, AppMetrics.pagePadding)
                .padding(.vertical, AppMetrics.gridSpacing)
            }
            .contentMargins(.bottom, max(bottomTabInset, 16), for: .scrollContent)
            .contentMargins(.bottom, max(bottomTabInset, 16), for: .scrollIndicators)
            .ignoresSafeArea(edges: .bottom)
            .refreshable {
                feed.load(reuseRecent: false)
            }
        }
    }

    private var filterStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                let allActive = filter.isEmpty || (filter.hasPrefix("tag/") && !feed.tags.contains { "tag/\($0.id)" == filter })
                FilterPill(title: "全部", active: allActive) { filter = "" }
                FilterPill(title: "直播中", active: filter == "live") { filter = "live" }
                FilterPill(title: "未开播", active: filter == "offline") { filter = "offline" }
                ForEach(feed.tags) { tag in
                    FilterPill(title: tag.name, active: filter == "tag/\(tag.id)") {
                        filter = "tag/\(tag.id)"
                    }
                }
            }
            .padding(.horizontal, AppMetrics.pagePadding)
            .padding(.vertical, 8)
        }
        .background(Color.clear)
    }

    private func startAutoRefresh() {
        autoTimer?.cancel()
        guard app.settings.autoUpdateFollowEnable else { return }
        let minutes = max(1, app.settings.autoUpdateFollowDuration)
        autoTimer = Task {
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: UInt64(minutes) * 60_000_000_000)
                guard !Task.isCancelled else { return }
                feed.tickClock()
                feed.load(reuseRecent: false)
            }
        }
    }
}

private struct IdentifiableRoom: Identifiable {
    let room: RoomInfo
    var id: String { room.roomKey }
}

private struct FilterPill: View {
    let title: String
    let active: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(title)
                .font(.subheadline.weight(active ? .semibold : .regular))
                .lineLimit(1)
                .padding(.horizontal, 14)
                .frame(height: AppMetrics.pillHeight)
                .foregroundStyle(active ? Color.white : Color.primary.opacity(0.8))
                .background(active ? Color.accentColor : AppMetrics.cardBackground, in: Capsule())
                .overlay(
                    Capsule()
                        .strokeBorder(active ? Color.accentColor : AppMetrics.cardBorder, lineWidth: 0.5)
                )
        }
        .buttonStyle(.plain)
    }
}

public struct FollowPreviewCard: View {
    let room: RoomInfo
    let isLive: Bool?
    let loading: Bool
    let title: String
    let coverUrl: String
    let temporaryCover: CardCover?
    let online: Int64?
    let detail: String?
    let onTap: () -> Void

    public var body: some View {
        let info = PlatformInfo.info(for: room.site)
        let asset = info?.assetName ?? "Logo"
        Button(action: onTap) {
            VStack(alignment: .leading, spacing: 0) {
                ZStack(alignment: .topLeading) {
                    AsyncCoverImage(
                        urlString: coverUrl.isEmpty ? room.avatar : coverUrl,
                        temporaryCover: temporaryCover,
                        placeholderAsset: asset
                    )
                    .aspectRatio(16.0 / 9.0, contentMode: .fill)
                    .clipped()

                    if isLive != nil || !loading {
                        HStack(spacing: 4) {
                            Circle()
                                .fill(isLive == true ? Color.green : Color.gray)
                                .frame(width: 6, height: 6)
                            Text(isLive == true ? "直播中" : (isLive == false ? "未开播" : "未知"))
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(.white)
                        }
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(.black.opacity(0.66), in: Capsule())
                        .padding(6)
                    }

                    if let online, online > 0 {
                        VStack {
                            Spacer()
                            HStack {
                                Spacer()
                                Text(FormattingHelpers.audienceLabel(online))
                                    .font(.caption2.weight(.medium).monospacedDigit())
                                    .foregroundStyle(.white)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(.black.opacity(0.66), in: Capsule())
                                    .padding(6)
                            }
                        }
                    }
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text(title)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                    HStack(spacing: 5) {
                        Image(asset)
                            .resizable()
                            .scaledToFit()
                            .frame(width: 14, height: 14)
                            .clipShape(RoundedRectangle(cornerRadius: 3, style: .continuous))
                        Text(room.displayName)
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                        Spacer(minLength: 4)
                        if let detail, !detail.isEmpty {
                            Text(detail)
                                .font(.caption2.monospacedDigit())
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                    }
                }
                .padding(.horizontal, 9)
                .padding(.vertical, 7)
            }
            .simpleLiveCard(radius: AppMetrics.cardRadius)
        }
        .buttonStyle(.plain)
    }
}

public struct FollowRowCard: View {
    let room: RoomInfo
    let isLive: Bool?
    let loading: Bool
    let detail: String?
    var playing: Bool = false
    let onTap: () -> Void
    var onUnfollow: (() -> Void)? = nil

    public var body: some View {
        let info = PlatformInfo.info(for: room.site)
        let asset = info?.assetName ?? "Logo"
        Button(action: onTap) {
            HStack(spacing: 12) {
                AvatarImageView(urlString: room.avatar, fallbackAsset: asset, size: AppMetrics.avatarSize)
                VStack(alignment: .leading, spacing: 5) {
                    HStack(spacing: 6) {
                        Text(room.displayName)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                        Spacer(minLength: 8)
                        if isLive != nil || !loading {
                            HStack(spacing: 4) {
                                Circle()
                                    .fill(isLive == true ? Color.green : Color.secondary.opacity(0.5))
                                    .frame(width: 6, height: 6)
                                Text(isLive == true ? "直播中" : (isLive == false ? "未开播" : "未知"))
                                    .font(.caption2)
                                    .foregroundStyle(isLive == true ? .primary : .secondary)
                            }
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(
                                Capsule()
                                    .fill((isLive == true ? Color.green : Color.secondary).opacity(0.12))
                            )
                            .fixedSize()
                        }
                    }
                    HStack(spacing: 6) {
                        Image(asset)
                            .resizable()
                            .scaledToFit()
                            .frame(width: AppMetrics.platformBadgeSize, height: AppMetrics.platformBadgeSize)
                            .clipShape(RoundedRectangle(cornerRadius: 4, style: .continuous))
                        Text(info?.name ?? room.site)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                        Spacer(minLength: 8)
                        if playing {
                            Text("正在观看")
                                .font(.caption.weight(.medium))
                                .foregroundStyle(Color.accentColor)
                        } else if let detail, !detail.isEmpty {
                            Text(detail)
                                .font(.caption.monospacedDigit())
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                    }
                }
                if let onUnfollow {
                    Button(action: onUnfollow) {
                        Image(systemName: "heart.slash")
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .frame(width: 34, height: 34)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel("取消关注\(room.displayName)")
                } else if playing {
                    Image(systemName: "play.fill")
                        .font(.caption)
                        .foregroundStyle(Color.accentColor)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
            .simpleLiveCard(radius: AppMetrics.cardRadius, highlighted: playing)
        }
        .buttonStyle(.plain)
    }
}
