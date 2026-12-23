import SwiftUI

public enum DirectoryMode {
    case recommend
    case categories
}

public struct DirectoryContainerView: View {
    @Bindable var app: AppContainer
    let mode: DirectoryMode
    let reselectToken: Int

    @Environment(\.adaptiveContext) private var context
    @State private var shelf: SiteShelf
    @State private var companionShelf: SiteShelf
    @State private var selectedSite: String
    @State private var showSearch = false
    @State private var selectedCategory: (site: String, info: CategoryInfo)?
    @State private var bottomTabInset: CGFloat = 0

    public init(app: AppContainer, mode: DirectoryMode, reselectToken: Int) {
        self.app = app
        self.mode = mode
        self.reselectToken = reselectToken
        _shelf = State(initialValue: SiteShelf(isCategories: mode == .categories))
        _companionShelf = State(initialValue: SiteShelf(isCategories: mode != .categories))
        _selectedSite = State(initialValue: app.settings.siteOrder.first ?? "bilibili")
    }

    public var body: some View {
        let sites = app.settings.siteOrder.compactMap { PlatformInfo.info(for: $0) }
        NavigationStack {
            Group {
                if AdaptiveLayoutCalculator.splitDirectoryRects(for: context) != nil {
                    // iPhone Duo active fold split: show recommend & categories side by side on separate panes.
                    AdaptiveSplitContainer(axis: context.division?.axis) {
                        primaryDirectory(sites: sites)
                    } secondary: {
                        CategoryGridView(
                            app: app,
                            feed: companionShelf.feed(for: selectedSite),
                            bottomContentInset: bottomTabInset,
                            onSelectCategory: { site, cat in
                                selectedCategory = (site, cat)
                            }
                        )
                    }
                } else {
                    primaryDirectory(sites: sites)
                }
            }
            .navigationTitle(mode == .recommend ? "首页" : "分类")
            .navigationBarTitleDisplayMode(.inline)
            .background(
                GeometryReader { proxy in
                    Color.clear
                        .onAppear {
                            bottomTabInset = proxy.safeAreaInsets.bottom
                        }
                        .onChange(of: proxy.safeAreaInsets.bottom) { _, inset in
                            bottomTabInset = inset
                        }
                }
            )
            .toolbar {
                if mode == .recommend {
                    ToolbarItem(placement: .topBarTrailing) {
                        Button {
                            showSearch = true
                        } label: {
                            Image(systemName: "magnifyingglass")
                        }
                        .accessibilityLabel("搜索")
                    }
                }
            }
            .navigationDestination(isPresented: $showSearch) {
                SearchView(app: app, initialSite: selectedSite)
            }
            .navigationDestination(isPresented: Binding(
                get: { selectedCategory != nil },
                set: { if !$0 { selectedCategory = nil } }
            )) {
                if let pair = selectedCategory {
                    CategoryRoomsView(app: app, site: pair.site, category: pair.info)
                }
            }
            .onChange(of: app.settings.siteOrder) { _, order in
                if !order.contains(selectedSite), let first = order.first {
                    selectedSite = first
                }
            }
            .onChange(of: reselectToken) { _, _ in
                shelf.feed(for: selectedSite).refresh()
            }
            .onDisappear {
                shelf.cancelAll()
                companionShelf.cancelAll()
            }
        }
    }

    @ViewBuilder
    private func primaryDirectory(sites: [PlatformInfo]) -> some View {
        VStack(spacing: 0) {
            PlatformTabStrip(sites: sites, selected: $selectedSite) {
                shelf.feed(for: selectedSite).refresh()
            }
            Divider()
            TabView(selection: $selectedSite) {
                ForEach(sites) { site in
                    Group {
                        if mode == .recommend {
                            RoomGridView(app: app, feed: shelf.feed(for: site.id), bottomContentInset: max(bottomTabInset, 16))
                        } else {
                            CategoryGridView(
                                app: app,
                                feed: shelf.feed(for: site.id),
                                bottomContentInset: max(bottomTabInset, 16)
                            ) { siteId, cat in
                                selectedCategory = (siteId, cat)
                            }
                        }
                    }
                    .tag(site.id)
                }
            }
            .tabViewStyle(.page(indexDisplayMode: .never))
            .ignoresSafeArea(edges: .bottom)
        }
        .background(AppMetrics.pageBackground)
        .ignoresSafeArea(edges: .bottom)
    }
}

public struct PlatformTabStrip: View {
    let sites: [PlatformInfo]
    @Binding var selected: String
    var onReselect: (() -> Void)? = nil

    public var body: some View {
        ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(sites) { site in
                        let isSelected = site.id == selected
                        Button {
                            if isSelected {
                                onReselect?()
                            } else {
                                withAnimation(.easeInOut(duration: 0.2)) {
                                    selected = site.id
                                }
                            }
                        } label: {
                            HStack(spacing: 6) {
                                Image(site.assetName)
                                    .resizable()
                                    .scaledToFit()
                                    .frame(width: 18, height: 18)
                                    .clipShape(RoundedRectangle(cornerRadius: 4, style: .continuous))
                                Text(site.name)
                                    .font(.subheadline.weight(isSelected ? .semibold : .regular))
                                    .lineLimit(1)
                            }
                            .padding(.horizontal, 12)
                            .frame(height: AppMetrics.pillHeight)
                            .foregroundStyle(isSelected ? Color.accentColor : Color.primary.opacity(0.8))
                            .background(
                                Capsule()
                                    .fill(isSelected ? Color.accentColor.opacity(0.14) : AppMetrics.cardBackground)
                            )
                            .overlay(
                                Capsule()
                                    .strokeBorder(
                                        isSelected ? Color.accentColor.opacity(0.45) : AppMetrics.cardBorder,
                                        lineWidth: isSelected ? 1 : 0.5
                                    )
                            )
                        }
                        .buttonStyle(.plain)
                        .id(site.id)
                    }
                }
                .padding(.horizontal, AppMetrics.pagePadding)
                .padding(.vertical, 8)
            }
            .background(AppMetrics.pageBackground)
            .onChange(of: selected) { _, target in
                withAnimation { proxy.scrollTo(target, anchor: .center) }
            }
        }
    }
}
