import Combine
import SwiftUI

@MainActor
struct LiveHome: View {
    private struct Request: Equatable {
        let query: DirectoryQuery
        let generation: Int
        let active: Bool
    }

    @Environment(\.scenePhase) private var phase
    @AppStorage("directory.covers") private var covers = true
    @State private var query = DirectoryQuery()
    @State private var page = DirectoryPage()
    @State private var visible = true
    @State private var loaded: Request?
    @State private var generation = 0
    @State private var loading = false
    @State private var failure: String?
    @State private var path = NavigationPath()
    @State private var search = ""
    @FocusState private var editing: Bool
    @State private var removing: RoomInfo?
    @State private var status: [RoomKey: Bool] = [:]
    @State private var check: Task<Void, Never>?

    private var term: String { search.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var request: Request { Request(query: query, generation: generation, active: visible && phase == .active) }

    var body: some View {
        NavigationStack(path: $path) {
            VStack(spacing: 12) {
                controls.padding(.horizontal)
                ScrollViewReader { scroll in
                    ScrollView {
                        Color.clear.frame(height: 1).id("start")
                        results.padding(.horizontal)
                        pagination.padding()
                    }
                    .scrollDismissesKeyboard(.immediately)
                    .refreshable { generation &+= 1 }
                    .onChange(of: query) { _ in scroll.scrollTo("start", anchor: .top) }
                }
            }
            .background(Color(uiColor: .systemGroupedBackground))
            .navigationTitle("Simple Live")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .navigationBarLeading) {
                    Button {
                        query.reset(tab: .search)
                        editing = true
                    } label: { Label("搜索或进入房间", systemImage: "magnifyingglass") }
                    .keyboardShortcut("f")
                }
                ToolbarItem(placement: .navigationBarTrailing) {
                    NavigationLink { AppleSettings() } label: { Label("设置", systemImage: "gearshape") }
                }
            }
            .navigationDestination(for: RoomKey.self) { key in LiveRoom(key: key).id(key) }
            .task(id: request) { await fetch(request) }
            .onReceive(NotificationCenter.default.publisher(for: RoomStore.listsChanged)
                .receive(on: RunLoop.main)) { _ in
                if query.tab.local { generation &+= 1 }
            }
            .onAppear { visible = true }
            .onDisappear { visible = false; stopStatus() }
            .confirmationDialog(query.tab == .history ? "删除这条历史记录？" : "取消关注？",
                isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
                presenting: removing) { room in
                Button(query.tab == .history ? "删除记录" : "取消关注", role: .destructive) { remove(room) }
                Button("保留", role: .cancel) {}
            } message: { room in Text(room.displayName) }
        }
    }

    @ViewBuilder private var controls: some View {
        Picker("目录", selection: Binding(get: { query.tab }, set: { tab in
            query.reset(tab: tab)
            editing = tab == .search
        })) {
            ForEach(DirectoryTab.allCases, id: \.self) { Text($0.rawValue).tag($0) }
        }.pickerStyle(.segmented)
        if !query.tab.local {
            Picker("平台", selection: Binding(get: { query.site }, set: { site in
                query.reset(site: site)
            })) {
                ForEach(LiveSite.allCases) { Text($0.title).tag($0) }
            }.pickerStyle(.segmented)
        }
        if query.tab == .search {
            HStack {
                TextField("关键词或房间号", text: $search)
                    .textFieldStyle(.roundedBorder).textInputAutocapitalization(.never)
                    .autocorrectionDisabled().focused($editing).submitLabel(.search)
                    .onSubmit { submit() }
                Button("搜索") { submit() }.disabled(term.isEmpty)
                Button("进房") {
                    editing = false
                    path.append(RoomKey(site: query.site.id, id: term))
                }.disabled(term.isEmpty || term.count > 128 || term.contains("/"))
            }
        }
        if let category = query.category {
            HStack {
                Button { query.reset(tab: .category) } label: {
                    Label("全部分区", systemImage: "chevron.backward")
                }
                Spacer()
                Text(category.name).font(.headline).lineLimit(1)
            }
        }
        if query.tab.local && !loading && !page.rooms.isEmpty {
            HStack {
                Text("本机记录").font(.subheadline).foregroundStyle(.secondary)
                Spacer()
                if check != nil { ProgressView().controlSize(.small) }
                Button(check == nil ? "检查本页开播状态" : "取消检查") {
                    if check != nil { stopStatus() } else { inspect() }
                }
            }
        }
    }

    @ViewBuilder private var results: some View {
        if loading {
            ProgressView("正在加载…").padding(.top, 50)
        } else if let failure {
            VStack(spacing: 16) {
                Label(failure, systemImage: "exclamationmark.circle")
                Button("重试") { generation &+= 1 }.buttonStyle(.bordered)
            }.padding(.top, 40)
        } else if !page.categories.isEmpty {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 140), spacing: 12)], spacing: 12) {
                ForEach(page.categories, id: \.self) { item in
                    Button { query.category = item } label: {
                        VStack(alignment: .leading, spacing: 5) {
                            Text(item.parentName).font(.caption).foregroundStyle(.secondary)
                            Text(item.name).font(.headline).lineLimit(1)
                        }.frame(maxWidth: .infinity, alignment: .leading).padding()
                            .background(Color(uiColor: .secondarySystemGroupedBackground),
                                in: RoundedRectangle(cornerRadius: 14))
                    }.buttonStyle(.plain)
                }
            }
        } else if !page.rooms.isEmpty {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 158, maximum: 340), spacing: 12)],
                      alignment: .leading, spacing: 16) {
                ForEach(page.rooms, id: \.key) { room in
                    roomCard(room)
                }
            }
        } else {
            VStack(spacing: 16) {
                Image(systemName: query.tab.local ? "play.rectangle.on.rectangle" : "magnifyingglass")
                    .font(.system(size: 40)).foregroundStyle(.secondary)
                Text(emptyTitle).font(.headline)
                if query.tab.local {
                    Text("浏览直播，进入房间后可关注主播。").foregroundStyle(.secondary)
                    Button("浏览推荐") { query.reset(tab: .recommend) }
                        .buttonStyle(.borderedProminent)
                    NavigationLink("播放器与弹幕示例") { PlayerDemo() }
                } else if query.tab != .search || !query.keyword.isEmpty {
                    Button("刷新") { generation &+= 1 }
                }
            }.padding(.top, 52)
        }
    }

    private var emptyTitle: String {
        switch query.tab {
        case .follows: return "还没有关注的主播"
        case .history: return "还没有观看记录"
        case .search where query.keyword.isEmpty: return "搜索主播或直接输入房间号"
        default: return "没有找到匹配的内容"
        }
    }

    private func roomCard(_ room: RoomInfo) -> some View {
        let live = query.tab.local ? status[room.key] : Optional(room.live)
        return VStack(alignment: .leading, spacing: 0) {
            NavigationLink(value: room.key) {
                VStack(alignment: .leading, spacing: 9) {
                    RoomCover(source: covers && !query.tab.local ? room.cover : "", name: room.displayName)
                        .overlay(alignment: .topLeading) {
                            Text(live.map { $0 ? "直播中" : "未开播" } ?? "待检查")
                                .font(.caption2.bold()).padding(.horizontal, 7).padding(.vertical, 4)
                                .foregroundStyle(.white)
                                .background(live == true ? Color.red : Color.black.opacity(0.64), in: Capsule())
                                .padding(8)
                        }
                    Text(room.title.isEmpty ? room.displayName : room.title)
                        .font(.subheadline.weight(.semibold)).lineLimit(2, reservesSpace: true)
                        .padding(.horizontal, 10)
                }
            }.buttonStyle(.plain)
            HStack {
                Text("\(room.key.siteTitle) · \(room.displayName)").lineLimit(1)
                    .font(.caption).foregroundStyle(.secondary)
                Spacer(minLength: 0)
                if query.tab.local {
                    Button { removing = room } label: {
                        Image(systemName: query.tab == .history ? "trash" : "heart.slash")
                            .frame(width: 36, height: 40)
                    }.accessibilityLabel(query.tab == .history ? "删除历史" : "取消关注")
                }
            }.frame(minHeight: 40).padding(.horizontal, 10)
        }.background(Color(uiColor: .secondarySystemGroupedBackground))
            .clipShape(RoundedRectangle(cornerRadius: 14))
    }

    @ViewBuilder private var pagination: some View {
        if !loading && (query.page > 1 || page.more) {
            HStack {
                Button("上一页") { query.page -= 1 }.disabled(query.page == 1)
                    .keyboardShortcut(.leftArrow, modifiers: .command)
                Spacer()
                Text("第 \(query.page) 页").monospacedDigit()
                Spacer()
                Button("下一页") { query.page += 1 }.disabled(!page.more || query.page == Int32.max)
                    .keyboardShortcut(.rightArrow, modifiers: .command)
            }.buttonStyle(.bordered)
        }
    }

    private func submit() {
        guard !term.isEmpty else { return }
        editing = false
        query = DirectoryQuery(tab: .search, site: query.site, keyword: term)
        generation &+= 1
    }

    private func fetch(_ value: Request) async {
        stopStatus()
        guard value.active else { return }
        if loaded == value && !value.query.tab.local { return }
        // 从房间返回时复用现有卡片和滚动位置，再更新本机记录。
        loading = loaded?.query != value.query
        loaded = nil
        failure = nil
        status.removeAll()
        do {
            let result = try await value.query.fetch()
            guard !Task.isCancelled, request == value else { return }
            if result.rooms.isEmpty && query.tab.local && query.page > 1 {
                query.page -= 1
                return
            }
            page = result
            loaded = value
        } catch {
            guard !Task.isCancelled, request == value else { return }
            page = DirectoryPage()
            failure = liveMessage(error)
        }
        loading = false
    }

    private func remove(_ room: RoomInfo) {
        let history = query.tab == .history
        Task {
            do {
                if history { try await RoomStore.shared.forget(room) }
                else { try await RoomStore.shared.follow(room, enabled: false) }
                if query.tab.local { generation &+= 1 }
            } catch { failure = liveMessage(error) }
        }
    }

    private func stopStatus() {
        check?.cancel()
        check = nil
    }

    /// 只在用户要求时检查当前页。每批最多三个短请求，不提前打开播放票据。
    private func inspect() {
        let keys = page.rooms.map(\.key)
        status.removeAll()
        check = Task {
            for first in stride(from: 0, to: keys.count, by: 3) {
                guard !Task.isCancelled else { return }
                await withTaskGroup(of: (RoomKey, Bool?).self) { group in
                    for key in keys[first..<min(first + 3, keys.count)] {
                        group.addTask {
                            let live = try? await withSiteRequest { try $0.liveStatus(site: key.site, id: key.id) }
                            return (key, live)
                        }
                    }
                    for await (key, live) in group where !Task.isCancelled { status[key] = live }
                }
            }
            if !Task.isCancelled { check = nil }
        }
    }
}

struct AppleSettings: View {
    @AppStorage("directory.covers") private var covers = true
    @AppStorage("room.history") private var history = true
    @AppStorage("room.chat") private var chat = true
    @AppStorage("room.overlay") private var overlay = true
    @AppStorage("room.fps") private var fps = ReplayOptions.defaultFPS
    @AppStorage("samples.backgroundAudio") private var backgroundAudio = false

    var body: some View {
        Form {
            Section("目录与记录") {
                Toggle("加载站点封面", isOn: $covers)
                Toggle("播放后记录历史", isOn: $history)
                NavigationLink("局域网同步") { LocalSyncView() }
                NavigationLink("导入与导出") { LibraryFilesView() }
                Text("关注与历史保存在本机。进入首页不会自动连接直播站点。")
                    .font(.footnote).foregroundStyle(.secondary)
            }
            Section("直播间") {
                Toggle("显示聊天", isOn: $chat)
                Toggle("屏幕弹幕", isOn: $overlay)
                NavigationLink("普通屏蔽词") { KeywordEditor() }
                Picker("弹幕刷新目标", selection: $fps) {
                    ForEach([20, 30, 60], id: \.self) { Text("\($0) FPS").tag($0) }
                }.disabled(!overlay)
                Text("直播间目前支持前台 AVC / AAC 的 FLV 线路。离开房间或进入后台将停止播放。")
                    .font(.footnote).foregroundStyle(.secondary)
            }
            Section("播放检查") {
                NavigationLink("播放器与弹幕示例") { PlayerDemo() }
                Toggle("允许 HLS 样例后台音频", isOn: $backgroundAudio)
            }
        }.navigationTitle("设置")
    }
}
