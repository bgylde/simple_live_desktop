import SwiftUI

public enum RoomPanelTab: String, CaseIterable, Identifiable {
    case chat
    case superChat
    case favorites
    case settings

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .chat: return "聊天"
        case .superChat: return "SC"
        case .favorites: return "关注"
        case .settings: return "设置"
        }
    }
}

public struct RoomPanelView: View {
    @Bindable var session: RoomSession
    let onOpenMenu: (RoomMenuType) -> Void

    @State private var selectedTab: RoomPanelTab = .chat
    @State private var followFeed: FollowFeed?

    public var body: some View {
        let tabs = RoomPanelTab.allCases.filter {
            $0 != .superChat || session.supportsPinned
        }
        let activeSC = session.danmaku.activeSuperChats
        let history = session.danmaku.lines.reversed().filter { $0.superChat != nil && $0.superChat?.endTime == nil }

        VStack(spacing: 0) {
            HostProfileHeader(room: session.room) {
                onOpenMenu(.profile)
            }
            Picker("面板", selection: $selectedTab) {
                ForEach(tabs) { tab in
                    if tab == .superChat && !activeSC.isEmpty {
                        Text("SC(\(activeSC.count))").tag(tab)
                    } else {
                        Text(tab.title).tag(tab)
                    }
                }
            }
            .pickerStyle(.segmented)
            .padding(.horizontal, AppMetrics.pagePadding)
            .padding(.bottom, AppMetrics.compactSpacing)

            Divider()

            TabView(selection: $selectedTab) {
                ForEach(tabs) { tab in
                    Group {
                        switch tab {
                        case .chat:
                            ChatListPanel(
                                messages: session.danmaku.normalMessages,
                                pinned: activeSC,
                                statusText: session.danmaku.chatStatus,
                                appearance: session.app.settings.chatAppearance,
                                enabled: session.app.settings.danmaku.messages || session.app.settings.danmaku.superChats
                            )
                        case .superChat:
                            if activeSC.isEmpty && history.isEmpty {
                                EmptyStateView(systemImage: "star", message: "暂无置顶留言")
                            } else {
                                ScrollView {
                                    LazyVStack(spacing: AppMetrics.compactSpacing) {
                                        ForEach(activeSC + history) { line in
                                            SuperChatCardView(line: line)
                                        }
                                    }
                                    .padding(.horizontal, AppMetrics.pagePadding)
                                    .padding(.vertical, AppMetrics.gridSpacing)
                                }
                            }
                        case .favorites:
                            FavoriteQuickSwitchPanel(session: session)
                        case .settings:
                            InRoomSettingsPanel(session: session, onOpenMenu: onOpenMenu)
                        }
                    }
                    .tag(tab)
                }
            }
            .tabViewStyle(.page(indexDisplayMode: .never))
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .onChange(of: session.supportsPinned) { _, supported in
                if !supported && selectedTab == .superChat {
                    selectedTab = .chat
                }
            }
        }
        .background(Color(.systemBackground))
    }
}

public struct HostProfileHeader: View {
    let room: RoomInfo?
    var onTap: (() -> Void)? = nil

    public var body: some View {
        let info = room.flatMap { PlatformInfo.info(for: $0.site) }
        let asset = info?.assetName ?? "Logo"
        Button {
            onTap?()
        } label: {
            HStack(spacing: 12) {
                AvatarImageView(urlString: room?.avatar ?? "", fallbackAsset: asset, size: 40)
                VStack(alignment: .leading, spacing: 3) {
                    Text(room?.displayName ?? "Simple Live")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                    HStack(spacing: 5) {
                        Image(asset)
                            .resizable()
                            .scaledToFit()
                            .frame(width: AppMetrics.platformBadgeSize, height: AppMetrics.platformBadgeSize)
                            .clipShape(RoundedRectangle(cornerRadius: 4, style: .continuous))
                        Text(info?.name ?? "本地播放")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                Spacer(minLength: 8)
                if let online = room?.online, online > 0 {
                    HStack(spacing: 3) {
                        Image(systemName: "flame.fill")
                            .foregroundStyle(.orange)
                            .font(.caption)
                        Text(FormattingHelpers.audienceLabel(online))
                            .font(.caption.weight(.medium).monospacedDigit())
                            .foregroundStyle(.primary)
                    }
                }
            }
            .padding(.horizontal, AppMetrics.pagePadding)
            .padding(.vertical, AppMetrics.compactSpacing)
        }
        .buttonStyle(.plain)
        .disabled(onTap == nil)
    }
}

public struct ChatListPanel: View {
    let messages: [ChatLine]
    let pinned: [ChatLine]
    let statusText: String?
    let appearance: ChatAppearance
    let enabled: Bool
    var floating = false

    @State private var following = true

    public var body: some View {
        VStack(spacing: 0) {
            if let statusText {
                Text(statusText)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 4)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            if !enabled {
                EmptyStateView(systemImage: "bubble.left.and.exclamationmark.bubble.right", message: "已关闭聊天与付费留言")
            } else {
                if !pinned.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(pinned) { line in
                                SuperChatCardView(line: line)
                                    .frame(width: pinned.count == 1 ? 300 : 260)
                            }
                        }
                        .padding(.horizontal, 12)
                        .padding(.vertical, 6)
                    }
                }

                if messages.isEmpty {
                    EmptyStateView(systemImage: "bubble.left.and.bubble.right", message: "等待聊天消息")
                } else {
                    ScrollViewReader { proxy in
                        ScrollView {
                            LazyVStack(alignment: .leading, spacing: CGFloat(appearance.gap)) {
                                ForEach(messages) { line in
                                    chatRow(line)
                                        .id(line.sequence)
                                }
                            }
                            .padding(.horizontal, floating ? 0 : 12)
                            .padding(.vertical, 8)
                        }
                        .defaultScrollAnchor(floating ? .bottom : nil)
                        .accessibilityIdentifier("room.chatScrollView")
                        .modifier(ChatFollowTrackingModifier(following: $following))
                        .onChange(of: messages.last?.sequence) { _, latest in
                            if following, let latest {
                                proxy.scrollTo(latest, anchor: .bottom)
                            }
                        }
                        .overlay(alignment: .bottomTrailing) {
                            if !following, let latest = messages.last?.sequence {
                                Button {
                                    following = true
                                    withAnimation { proxy.scrollTo(latest, anchor: .bottom) }
                                } label: {
                                    Label("回到最新", systemImage: "arrow.down")
                                        .font(.caption)
                                        .padding(.horizontal, 12)
                                        .padding(.vertical, 6)
                                        .background(Color.accentColor, in: Capsule())
                                        .foregroundStyle(.white)
                                }
                                .padding(12)
                            }
                        }
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func chatRow(_ line: ChatLine) -> some View {
        let user = line.user.isEmpty ? "访客" : line.user
        if floating {
            (Text("\(user)：").foregroundStyle(Color(white: 0.84)) + line.bodyText(size: CGFloat(appearance.size)).foregroundStyle(.white))
                .font(.system(size: CGFloat(appearance.size)))
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(.black.opacity(0.44), in: RoundedRectangle(cornerRadius: 14))
        } else {
            (Text("\(user)：").foregroundStyle(Color(.secondaryLabel)) + line.bodyText(size: CGFloat(appearance.size)).foregroundStyle(Color(.label)))
                .font(.system(size: CGFloat(appearance.size)))
                .padding(.horizontal, appearance.bubbles ? 10 : 0)
                .padding(.vertical, appearance.bubbles ? 5 : 2)
                .background(
                    appearance.bubbles ? Color(.secondarySystemBackground) : Color.clear,
                    in: RoundedRectangle(cornerRadius: 10)
                )
        }
    }
}

public struct SuperChatCardView: View {
    let line: ChatLine
    @State private var expanded = false

    public var body: some View {
        if let sc = line.superChat {
            Button { expanded = true } label: {
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Image(systemName: "star.fill")
                            .font(.caption2)
                            .foregroundStyle(Color.accentColor)
                        Text(line.user.isEmpty ? "访客" : line.user)
                            .font(.caption.weight(.medium))
                            .lineLimit(1)
                        Spacer()
                        if let label = sc.priceLabel {
                            Text(label)
                                .font(.caption.weight(.bold))
                                .foregroundStyle(Color.accentColor)
                        }
                    }
                    Text(line.text)
                        .font(.subheadline)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                }
                .foregroundStyle(.primary)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    LinearGradient(
                        colors: [
                            Color(signedArgb: line.color).opacity(0.28),
                            Color(signedArgb: sc.bottomColor).opacity(0.18),
                        ],
                        startPoint: .leading,
                        endPoint: .trailing
                    ),
                    in: RoundedRectangle(cornerRadius: 12)
                )
            }
            .buttonStyle(.plain)
            .alert([line.user, sc.priceLabel].compactMap { $0 }.joined(separator: "  "), isPresented: $expanded) {
                Button("关闭", role: .cancel) {}
            } message: {
                Text(line.text)
            }
        }
    }
}

public struct FavoriteQuickSwitchPanel: View {
    @Bindable var session: RoomSession
    @State private var feed: FollowFeed?
    @State private var filter: String = "live"

    public var body: some View {
        let rows = feed?.filtered(filter: filter, query: "") ?? []
        VStack(spacing: 0) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    quickChip(title: "直播中", id: "live")
                    quickChip(title: "全部", id: "")
                    ForEach(feed?.tags ?? []) { tag in
                        quickChip(title: tag.name, id: "tag/\(tag.id)")
                    }
                }
                .padding(.horizontal, AppMetrics.pagePadding)
                .padding(.vertical, 8)
            }
            Divider()
            Group {
                if let feed {
                    if feed.loading && rows.isEmpty {
                        ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
                    } else if rows.isEmpty {
                        EmptyStateView(
                            systemImage: "heart",
                            message: feed.totalCount == 0 ? "还没有关注的主播" : "暂无符合条件的关注",
                            actionTitle: "刷新",
                            action: { feed.load(reuseRecent: false) }
                        )
                    } else {
                        ScrollView {
                            LazyVStack(spacing: AppMetrics.compactSpacing) {
                                ForEach(rows, id: \.roomKey) { room in
                                    FollowRowCard(
                                        room: room,
                                        isLive: feed.status(for: room),
                                        loading: feed.loading,
                                        detail: feed.duration(for: room) ?? feed.tagName(for: room),
                                        playing: room.roomKey == session.room?.roomKey,
                                        onTap: { session.switchRoom(room) }
                                    )
                                }
                            }
                            .padding(.horizontal, AppMetrics.pagePadding)
                            .padding(.vertical, AppMetrics.gridSpacing)
                        }
                        .background(AppMetrics.pageBackground)
                        .refreshable { feed.load(reuseRecent: false) }
                    }
                } else {
                    ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
        }
        .onAppear {
            if feed == nil {
                let created = FollowFeed(app: session.app)
                feed = created
                created.load(reuseRecent: true)
            }
        }
        .onDisappear {
            feed?.cancel()
        }
    }

    private func quickChip(title: String, id: String) -> some View {
        let active = filter == id
        return Button {
            filter = id
        } label: {
            Text(title)
                .font(.caption.weight(active ? .semibold : .regular))
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .foregroundStyle(active ? Color.white : Color.primary)
                .background(active ? Color.accentColor : AppMetrics.cardBackground, in: Capsule())
                .overlay(
                    Capsule()
                        .strokeBorder(active ? Color.accentColor : AppMetrics.cardBorder, lineWidth: 0.5)
                )
        }
        .buttonStyle(.plain)
    }
}

private struct ChatFollowTrackingModifier: ViewModifier {
    @Binding var following: Bool
    @State private var isNearBottom = true
    @State private var interacting = false

    func body(content: Content) -> some View {
        if #available(iOS 18.0, *) {
            content
                .onScrollGeometryChange(for: Bool.self) { geo in
                    geo.contentSize.height <= geo.containerSize.height + 24 ||
                        geo.contentOffset.y + geo.containerSize.height >= geo.contentSize.height - 32
                } action: { _, nearBottom in
                    isNearBottom = nearBottom
                    if interacting && !nearBottom && following { following = false }
                    if nearBottom && !following {
                        following = true
                    }
                }
                .onScrollPhaseChange { _, newPhase in
                    interacting = newPhase == .interacting || newPhase == .decelerating
                    if newPhase == .interacting && !isNearBottom && following {
                        following = false
                    } else if (newPhase == .idle || newPhase == .decelerating) && isNearBottom && !following {
                        following = true
                    }
                }
        } else {
            content
                .simultaneousGesture(
                    DragGesture(minimumDistance: 20)
                        .onChanged { value in
                            guard value.startLocation.x > EdgeSwipeBackPolicy.edgeWidth else { return }
                            if value.translation.height > 14 &&
                                abs(value.translation.height) > abs(value.translation.width) * 1.5 &&
                                following {
                                following = false
                            }
                        }
                )
        }
    }
}

private struct InRoomSettingsPanel: View {
    @Bindable var session: RoomSession
    let onOpenMenu: (RoomMenuType) -> Void

    var body: some View {
        Form {
            if let deadline = session.timerDeadline {
                let mins = max(1, Int(ceil(deadline.timeIntervalSinceNow / 60)))
                Section {
                    Text("\(mins) 分钟后自动关闭")
                }
            }
            Section("聊天区") {
                Stepper("文字大小：\(session.app.settings.chatAppearance.size)", value: Binding(
                    get: { session.app.settings.chatAppearance.size },
                    set: { session.app.settings.chatAppearance.size = $0 }
                ), in: 8...36)
                Stepper("上下间隔：\(session.app.settings.chatAppearance.gap)", value: Binding(
                    get: { session.app.settings.chatAppearance.gap },
                    set: { session.app.settings.chatAppearance.gap = $0 }
                ), in: 0...12)
                Toggle("气泡样式", isOn: Binding(
                    get: { session.app.settings.chatAppearance.bubbles },
                    set: { session.app.settings.chatAppearance.bubbles = $0 }
                ))
                Toggle("全屏显示 SC", isOn: Binding(
                    get: { session.app.settings.showPlayerSc },
                    set: { session.app.settings.showPlayerSc = $0 }
                ))
            }
            Section("直播间") {
                Button("关键词屏蔽") { onOpenMenu(.keywords) }
                Button("弹幕设置") { onOpenMenu(.danmaku) }
                Button("定时关闭") { onOpenMenu(.timer) }
                HStack {
                    Text("画面尺寸")
                    Spacer()
                    Button(session.app.settings.videoScale.label) { onOpenMenu(.scale) }
                }
                Toggle("后台听直播", isOn: Binding(
                    get: { session.listening },
                    set: { session.setListening($0) }
                ))
            }
        }
    }
}
