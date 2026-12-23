import SwiftUI

public struct SearchView: View {
    @Bindable var app: AppContainer
    @State private var query = ""
    @State private var searchAnchors: Bool
    @State private var selectedSite: String
    @State private var resultsShelf: SiteShelf?
    @State private var resolving = false
    @State private var requestSlot = RequestSlot()
    @State private var bottomTabInset: CGFloat = 0

    public init(app: AppContainer, initialSite: String, initialAnchors: Bool = false) {
        self.app = app
        _selectedSite = State(initialValue: initialSite)
        _searchAnchors = State(initialValue: initialAnchors)
    }

    public var body: some View {
        let sites = app.settings.siteOrder.compactMap { PlatformInfo.info(for: $0) }
        VStack(spacing: 0) {
            VStack(spacing: 0) {
                VStack(spacing: 8) {
                    HStack(spacing: AppMetrics.compactSpacing) {
                        Picker("搜索类型", selection: $searchAnchors) {
                            Text("房间").tag(false)
                            Text("主播").tag(true)
                        }
                        .pickerStyle(.segmented)
                        .frame(width: 104)
                        .onChange(of: searchAnchors) { _, _ in
                            if !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                submit(direct: false)
                            }
                        }

                        HStack(spacing: 6) {
                            Image(systemName: "magnifyingglass")
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                            TextField("搜点什么吧", text: $query)
                                .submitLabel(.search)
                                .onSubmit { submit(direct: false) }
                                .autocorrectionDisabled()
                                .textInputAutocapitalization(.never)
                            if !query.isEmpty {
                                Button {
                                    query = ""
                                    resultsShelf?.cancelAll()
                                    resultsShelf = nil
                                } label: {
                                    Image(systemName: "xmark.circle.fill")
                                        .font(.subheadline)
                                        .foregroundStyle(.secondary)
                                }
                                .buttonStyle(.plain)
                            }
                        }
                        .padding(.horizontal, 10)
                        .frame(height: 38)
                        .simpleLiveCard(radius: 10)
                    }

                    let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
                    if !searchAnchors && (FormattingHelpers.validRoomId(trimmed) || trimmed.contains("://")) {
                        HStack {
                            Spacer()
                            Button("按房间号或链接进入") { submit(direct: true) }
                                .font(.subheadline.weight(.medium))
                                .disabled(resolving)
                        }
                    }
                }
                .padding(.horizontal, AppMetrics.pagePadding)
                .padding(.top, 10)
                .padding(.bottom, 4)

                if resolving {
                    ProgressView()
                        .padding(.vertical, 4)
                }

                PlatformTabStrip(sites: sites, selected: $selectedSite)
                Divider()
            }
            .background(AppMetrics.pageBackground)

            Group {
                if let resultsShelf {
                    TabView(selection: $selectedSite) {
                        ForEach(sites) { site in
                            RoomGridView(app: app, feed: resultsShelf.feed(for: site.id), bottomContentInset: max(bottomTabInset, 16))
                                .tag(site.id)
                        }
                    }
                    .tabViewStyle(.page(indexDisplayMode: .never))
                    .ignoresSafeArea(edges: .bottom)
                } else {
                    EmptyStateView(
                        systemImage: "magnifyingglass",
                        message: "选择平台，搜索直播间或主播\n也可以粘贴直播间分享链接"
                    )
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(
            GeometryReader { proxy in
                Color.clear
                    .onAppear { bottomTabInset = proxy.safeAreaInsets.bottom }
                    .onChange(of: proxy.safeAreaInsets.bottom) { _, inset in
                        bottomTabInset = inset
                    }
            }
        )
        .background(AppMetrics.pageBackground)
        .ignoresSafeArea(edges: .bottom)
        .background(EnableInteractivePopForPagedView())
        .navigationTitle("搜索")
        .navigationBarTitleDisplayMode(.inline)
        .onDisappear {
            requestSlot.cancel()
            resultsShelf?.cancelAll()
        }
    }

    private func submit(direct: Bool) {
        let input = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !input.isEmpty else { return }
        resolving = true
        let site = selectedSite
        let anchors = searchAnchors

        Task {
            do {
                let resolved = try await requestSlot.run { req in
                    try req.resolveShare(text: input)
                }
                resolving = false
                if let room = resolved {
                    app.openRoom(room)
                    return
                }
                if direct {
                    if FormattingHelpers.validRoomId(input) {
                        app.openRoom(RoomInfo(site: site, id: input, title: "", anchor: "", cover: "", avatar: "", online: 0, live: false))
                    } else {
                        app.notice("请输入房间号或直播间链接")
                    }
                    return
                }
                if input.count > 128 {
                    app.notice("关键词不能超过 128 个字符")
                    return
                }
                resultsShelf?.cancelAll()
                resultsShelf = SiteShelf(query: input, isAnchors: anchors)
            } catch let error as LiveError {
                resolving = false
                if error != .Cancelled {
                    app.notice(error.publicMessage)
                }
            } catch {
                resolving = false
                app.notice(error.userFacingMessage)
            }
        }
    }
}
