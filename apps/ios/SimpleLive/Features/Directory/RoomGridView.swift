import SwiftUI

public struct RoomGridView: View {
    @Bindable var app: AppContainer
    @Bindable var feed: DirectoryFeed
    var bottomContentInset: CGFloat = 0

    @Environment(\.adaptiveContext) private var context
    @State private var measuredWidth: CGFloat = 0
    @State private var menuRoom: RoomInfo?
    @State private var menuFollowed: Bool?
    @State private var confirmUnfollowRoom: RoomInfo?

    public var body: some View {
        let activeWidth = measuredWidth > 0 ? measuredWidth : context.containerSize.width
        let innerWidth = max(0, activeWidth - AppMetrics.pagePadding * 2)
        let cols = feed.isAnchors
            ? AdaptiveLayoutCalculator.listGridColumns(availableWidth: innerWidth)
            : AdaptiveLayoutCalculator.roomGridColumns(availableWidth: innerWidth)
        let columns = Array(
            repeating: GridItem(.flexible(), spacing: AppMetrics.gridSpacing, alignment: .top),
            count: cols
        )

        let bodyContent = Group {
            if feed.rooms.isEmpty {
                emptyContent
            } else {
                ScrollView {
                    LazyVGrid(columns: columns, spacing: feed.isAnchors ? AppMetrics.compactSpacing : AppMetrics.gridSpacing) {
                        ForEach(feed.rooms, id: \.roomKey) { room in
                            if feed.isAnchors {
                                AnchorCardRow(room: room) {
                                    feed.cancel()
                                    app.openRoom(room)
                                } onMore: {
                                    openMenu(for: room)
                                }
                                .onAppear { feed.loadMoreIfNeeded(currentRoom: room) }
                            } else {
                                RoomCardView(room: room, temporaryCover: feed.covers[room.id]) {
                                    feed.cancel()
                                    app.openRoom(room)
                                }
                                .contextMenu {
                                    Button {
                                        feed.cancel()
                                        app.openRoom(room)
                                    } label: {
                                        Label("进入直播间", systemImage: "play.circle")
                                    }
                                    Button {
                                        toggleQuickFollow(room)
                                    } label: {
                                        Label("关注 / 取消关注", systemImage: "heart")
                                    }
                                    Button {
                                        openMenu(for: room)
                                    } label: {
                                        Label("管理直播间", systemImage: "ellipsis.circle")
                                    }
                                }
                                .onAppear { feed.loadMoreIfNeeded(currentRoom: room) }
                            }
                        }
                    }
                    .padding(.horizontal, AppMetrics.pagePadding)
                    .padding(.vertical, AppMetrics.gridSpacing)

                    if feed.hasMore {
                        HStack {
                            Spacer()
                            if feed.loading {
                                ProgressView()
                            } else {
                                Button("加载更多") { feed.load(append: true) }
                            }
                            Spacer()
                        }
                        .padding(.vertical, 16)
                    }
                }
                .contentMargins(.bottom, bottomContentInset, for: .scrollContent)
                .contentMargins(.bottom, bottomContentInset, for: .scrollIndicators)
                .ignoresSafeArea(edges: bottomContentInset > 0 ? .bottom : [])
                .refreshable {
                    feed.refresh()
                }
                .overlay(alignment: .bottom) {
                    if let error = feed.errorMessage {
                        HStack {
                            Text(error)
                                .font(.caption)
                                .foregroundStyle(.white)
                            Spacer()
                            Button("重试") { feed.refresh() }
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.yellow)
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 10)
                        .background(.black.opacity(0.82), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                        .padding(.horizontal, AppMetrics.pagePadding)
                        .padding(.bottom, 12 + bottomContentInset)
                    }
                }
            }
        }
        bodyContent
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(AppMetrics.pageBackground)
            .ignoresSafeArea(edges: bottomContentInset > 0 ? .bottom : [])
        .background(
            GeometryReader { proxy in
                Color.clear
                    .onAppear {
                        if proxy.size.width > 0 { measuredWidth = proxy.size.width }
                    }
                    .onChange(of: proxy.size.width) { _, w in
                        if w > 0 { measuredWidth = w }
                    }
            }
        )
        .onAppear {
            feed.ensureLoaded()
        }
        .confirmationDialog(menuRoom?.displayName ?? "", isPresented: Binding(
            get: { menuRoom != nil },
            set: { if !$0 { menuRoom = nil } }
        ), titleVisibility: .visible) {
            if let room = menuRoom {
                Button("进入直播间") {
                    feed.cancel()
                    app.openRoom(room)
                }
                if let followed = menuFollowed {
                    if followed {
                        Button("取消关注", role: .destructive) {
                            confirmUnfollowRoom = room
                        }
                    } else {
                        Button("关注主播") {
                            setFollow(room, enabled: true)
                        }
                    }
                }
                Button("取消", role: .cancel) {}
            }
        }
        .alert("取消关注", isPresented: Binding(
            get: { confirmUnfollowRoom != nil },
            set: { if !$0 { confirmUnfollowRoom = nil } }
        )) {
            Button("返回", role: .cancel) {}
            Button("取消关注", role: .destructive) {
                if let room = confirmUnfollowRoom {
                    setFollow(room, enabled: false)
                }
            }
        } message: {
            Text("确定要取消关注「\(confirmUnfollowRoom?.displayName ?? "")」吗？")
        }
    }

    @ViewBuilder
    private var emptyContent: some View {
        if feed.loading {
            ProgressView()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if feed.isUnsupported {
            EmptyStateView(systemImage: "person.slash", message: "抖音暂不支持搜索主播，请切换到房间搜索")
        } else {
            EmptyStateView(
                systemImage: "tv",
                message: feed.errorMessage ?? (feed.isAnchors ? "没有找到相关主播" : "暂无相关直播间"),
                actionTitle: "重新加载",
                action: { feed.refresh() }
            )
        }
    }

    private func openMenu(for room: RoomInfo) {
        menuRoom = room
        menuFollowed = nil
        Task {
            let followed = try? await app.library.isFollowed(site: room.site, id: room.id)
            if menuRoom?.roomKey == room.roomKey {
                menuFollowed = followed
            }
        }
    }

    private func toggleQuickFollow(_ room: RoomInfo) {
        Task {
            let current = (try? await app.library.isFollowed(site: room.site, id: room.id)) ?? false
            if current {
                confirmUnfollowRoom = room
            } else {
                setFollow(room, enabled: true)
            }
        }
    }

    private func setFollow(_ room: RoomInfo, enabled: Bool) {
        Task {
            do {
                try await app.library.setFollow(room: room, enabled: enabled)
                app.markFollowChanged()
                app.notice(enabled ? "已关注" : "已取消关注")
            } catch {
                app.notice(error.userFacingMessage)
            }
        }
    }
}

private struct RoomCardView: View {
    let room: RoomInfo
    let temporaryCover: CardCover?
    let onTap: () -> Void

    var body: some View {
        Button(action: onTap) {
            VStack(alignment: .leading, spacing: 0) {
                AsyncCoverImage(
                    urlString: room.cover.isEmpty ? room.avatar : room.cover,
                    temporaryCover: temporaryCover,
                    placeholderAsset: PlatformInfo.info(for: room.site)?.assetName ?? "Logo"
                )
                .aspectRatio(16.0 / 9.0, contentMode: .fit)
                .frame(maxWidth: .infinity)
                .overlay(alignment: .bottomTrailing) {
                    if room.online > 0 {
                        LinearGradient(
                            colors: [.clear, .black.opacity(0.72)],
                            startPoint: .top,
                            endPoint: .bottom
                        )
                        .frame(height: 30)
                        .overlay(alignment: .bottomTrailing) {
                            HStack(spacing: 3) {
                                Image(systemName: "flame.fill")
                                    .font(.caption2)
                                Text(FormattingHelpers.audienceLabel(room.online))
                                    .font(.caption2.weight(.medium).monospacedDigit())
                            }
                            .foregroundStyle(.white)
                            .padding(.horizontal, 8)
                            .padding(.bottom, 5)
                        }
                    }
                }

                VStack(alignment: .leading, spacing: 4) {
                    Text(room.displayTitle)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                    Text(room.anchor.isEmpty ? "房间号 \(room.id)" : room.anchor)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 9)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxWidth: .infinity, alignment: .topLeading)
            .simpleLiveCard(radius: AppMetrics.cardRadius)
            .shadow(color: .black.opacity(0.05), radius: 2, y: 1)
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("home.roomCard")
    }
}

private struct AnchorCardRow: View {
    let room: RoomInfo
    let onTap: () -> Void
    let onMore: () -> Void

    var body: some View {
        Button(action: onTap) {
            HStack(spacing: 12) {
                AvatarImageView(
                    urlString: room.avatar,
                    fallbackAsset: PlatformInfo.info(for: room.site)?.assetName ?? "Logo",
                    size: AppMetrics.avatarSize
                )
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        Text(room.displayName)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                        Spacer(minLength: 6)
                        HStack(spacing: 4) {
                            Circle()
                                .fill(room.live ? Color.green : Color.secondary.opacity(0.5))
                                .frame(width: 6, height: 6)
                            Text(room.live ? "直播中" : "未开播")
                                .font(.caption2)
                                .foregroundStyle(room.live ? .primary : .secondary)
                        }
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(
                            Capsule()
                                .fill((room.live ? Color.green : Color.secondary).opacity(0.12))
                        )
                        .fixedSize()
                    }
                    Text(PlatformInfo.info(for: room.site)?.name ?? room.site)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                Button(action: onMore) {
                    Image(systemName: "ellipsis")
                        .foregroundStyle(.secondary)
                        .frame(width: 34, height: 34)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.borderless)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
            .simpleLiveCard(radius: AppMetrics.cardRadius)
        }
        .buttonStyle(.plain)
    }
}
