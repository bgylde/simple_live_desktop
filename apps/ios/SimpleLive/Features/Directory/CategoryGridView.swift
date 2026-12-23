import SwiftUI

public struct CategoryGridView: View {
    @Bindable var app: AppContainer
    @Bindable var feed: DirectoryFeed
    var bottomContentInset: CGFloat = 0
    let onSelectCategory: (String, CategoryInfo) -> Void

    @Environment(\.adaptiveContext) private var context
    @State private var measuredWidth: CGFloat = 0

    public var body: some View {
        let activeWidth = measuredWidth > 0 ? measuredWidth : context.containerSize.width
        let innerWidth = max(0, activeWidth - AppMetrics.pagePadding * 2)
        let colCount = AdaptiveLayoutCalculator.categoryGridColumns(availableWidth: innerWidth)
        let columns = Array(
            repeating: GridItem(.flexible(), spacing: AppMetrics.compactSpacing, alignment: .top),
            count: colCount
        )

        Group {
            if feed.categoryGroups.isEmpty {
                if feed.loading {
                    ProgressView()
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    EmptyStateView(
                        systemImage: "square.grid.2x2",
                        message: feed.errorMessage ?? "暂无分类",
                        actionTitle: "重新加载",
                        action: { feed.refresh() }
                    )
                }
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 18) {
                        ForEach(feed.categoryGroups, id: \.name) { group in
                            let expanded = feed.expandedGroups.contains(group.name)
                            let collapsed = group.items.count > 16 && !expanded
                            let visible = collapsed ? Array(group.items.prefix(15)) : group.items

                            VStack(alignment: .leading, spacing: AppMetrics.compactSpacing) {
                                HStack(alignment: .firstTextBaseline) {
                                    Text(group.name)
                                        .font(.headline)
                                    Spacer()
                                    if group.items.count > 16 {
                                        Button(expanded ? "收起" : "全部 \(group.items.count) 项") {
                                            if expanded {
                                                feed.expandedGroups.remove(group.name)
                                            } else {
                                                feed.expandedGroups.insert(group.name)
                                            }
                                        }
                                        .font(.caption.weight(.medium))
                                    }
                                }

                                LazyVGrid(columns: columns, spacing: AppMetrics.compactSpacing) {
                                    ForEach(visible, id: \.id) { item in
                                        Button {
                                            onSelectCategory(feed.site, item)
                                        } label: {
                                            VStack(spacing: 6) {
                                                AsyncCoverImage(
                                                    urlString: item.icon,
                                                    placeholderAsset: PlatformInfo.info(for: feed.site)?.assetName ?? "Logo"
                                                )
                                                .frame(width: 44, height: 44)
                                                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                                                Text(item.name)
                                                    .font(.caption)
                                                    .foregroundStyle(.primary)
                                                    .lineLimit(1)
                                            }
                                            .padding(.horizontal, 6)
                                            .frame(maxWidth: .infinity)
                                            .frame(height: 88)
                                            .simpleLiveCard(radius: AppMetrics.cardRadius)
                                        }
                                        .buttonStyle(.plain)
                                    }

                                    if collapsed {
                                        Button {
                                            feed.expandedGroups.insert(group.name)
                                        } label: {
                                            VStack(spacing: 6) {
                                                RoundedRectangle(cornerRadius: 10, style: .continuous)
                                                    .fill(Color.accentColor.opacity(0.12))
                                                    .frame(width: 44, height: 44)
                                                    .overlay {
                                                        Image(systemName: "ellipsis")
                                                            .font(.headline)
                                                            .foregroundStyle(Color.accentColor)
                                                    }
                                                Text("显示全部")
                                                    .font(.caption.weight(.medium))
                                                    .foregroundStyle(Color.accentColor)
                                                    .lineLimit(1)
                                            }
                                            .padding(.horizontal, 6)
                                            .frame(maxWidth: .infinity)
                                            .frame(height: 88)
                                            .simpleLiveCard(radius: AppMetrics.cardRadius)
                                        }
                                        .buttonStyle(.plain)
                                    }
                                }
                            }
                        }
                    }
                    .padding(.horizontal, AppMetrics.pagePadding)
                    .padding(.vertical, AppMetrics.gridSpacing)
                }
                .contentMargins(.bottom, bottomContentInset, for: .scrollContent)
                .contentMargins(.bottom, bottomContentInset, for: .scrollIndicators)
                .ignoresSafeArea(edges: bottomContentInset > 0 ? .bottom : [])
                .refreshable { feed.refresh() }
            }
        }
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
        .onAppear { feed.ensureLoaded() }
    }
}

public struct CategoryRoomsView: View {
    @Bindable var app: AppContainer
    let site: String
    let category: CategoryInfo
    @State private var feed: DirectoryFeed

    public init(app: AppContainer, site: String, category: CategoryInfo) {
        self.app = app
        self.site = site
        self.category = category
        _feed = State(initialValue: DirectoryFeed(site: site, category: category))
    }

    public var body: some View {
        RoomGridView(app: app, feed: feed)
            .navigationTitle(category.name)
            .navigationBarTitleDisplayMode(.inline)
            .onDisappear { feed.cancel() }
    }
}
