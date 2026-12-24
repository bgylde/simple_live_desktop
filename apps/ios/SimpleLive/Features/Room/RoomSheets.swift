import SwiftUI

public enum RoomMenuType: String, Identifiable {
    case more
    case chat
    case quality
    case source
    case scale
    case timer
    case danmaku
    case keywords
    case profile
    case favorites
    case copyStream
    case info
    case unfollow

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .more: return "更多"
        case .chat: return "聊天消息"
        case .quality: return "切换清晰度"
        case .source: return "切换线路"
        case .scale: return "画面尺寸"
        case .timer: return "定时关闭"
        case .danmaku: return "弹幕设置"
        case .keywords: return "关键词屏蔽"
        case .profile: return "直播间资料"
        case .favorites: return "关注列表"
        case .copyStream: return "复制播放直链"
        case .info: return "播放信息"
        case .unfollow: return "取消关注"
        }
    }
}

public struct RoomMenuSheet: View {
    let type: RoomMenuType
    @Bindable var session: RoomSession
    var isDrawer: Bool = false
    var portrait: Bool = false
    var onRotate: (() -> Void)? = nil
    var trailingSafeInset: CGFloat = 0
    var bottomSafeInset: CGFloat = 0
    var onBack: (() -> Void)? = nil
    let onNavigate: (RoomMenuType) -> Void
    let onShare: ([Any]) -> Void
    let onClose: () -> Void

    @State private var customMinutesText = "60"

    private var drawerTrailingPad: CGFloat { max(16, trailingSafeInset) }
    private var drawerBottomPad: CGFloat { max(20, bottomSafeInset) }

    public var body: some View {
        if isDrawer {
            drawerBody
                .environment(\.colorScheme, .dark)
        } else {
            sheetBody
        }
    }

    @ViewBuilder
    private var drawerBody: some View {
        switch type {
        case .keywords:
            KeywordShieldSheet(
                app: session.app,
                embeddedInDrawer: true,
                trailingSafeInset: trailingSafeInset,
                bottomSafeInset: bottomSafeInset,
                onSaved: { Task { await session.loadKeywords() } },
                onClose: onBack ?? onClose
            )
        default:
            VStack(spacing: 0) {
                HStack(spacing: 6) {
                    if let onBack {
                        Button(action: onBack) {
                            Image(systemName: "chevron.left")
                                .font(.subheadline.weight(.semibold))
                                .frame(width: 30, height: 30)
                                .contentShape(Rectangle())
                        }
                        .accessibilityLabel("返回")
                    }
                    Text(type.title)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.white)
                        .lineLimit(1)
                    Spacer()
                    Button(type == .danmaku ? "完成" : "关闭", action: onClose)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.white)
                        .accessibilityIdentifier("room.drawerCloseButton")
                }
                .foregroundStyle(.white)
                .padding(.leading, 16)
                .padding(.trailing, drawerTrailingPad)
                .frame(height: 44)
                .contentShape(Rectangle())
                .gesture(
                    DragGesture(minimumDistance: 16)
                        .onEnded { value in
                            let delta = value.translation
                            if portrait ? (delta.height > 64 && delta.height > abs(delta.width))
                                : (delta.width > 64 && delta.width > abs(delta.height)) {
                                onClose()
                            }
                        }
                )

                Rectangle()
                    .fill(Color.white.opacity(0.14))
                    .frame(height: 0.5)

                switch type {
                case .chat:
                    ChatListPanel(
                        messages: session.danmaku.normalMessages,
                        pinned: session.danmaku.activeSuperChats,
                        statusText: session.danmaku.chatStatus,
                        appearance: session.app.settings.chatAppearance,
                        enabled: session.app.settings.danmaku.messages || session.app.settings.danmaku.superChats
                    )
                    .padding(.bottom, bottomSafeInset)
                case .danmaku:
                    DanmakuDrawerSettingsView(
                        settings: Binding(
                            get: { session.app.settings.danmaku },
                            set: { session.applyDanmakuSettings($0) }
                        ),
                        danmakuEnabled: Binding(
                            get: { session.app.settings.danmakuEnabled },
                            set: { _ in session.toggleDanmaku() }
                        ),
                        trailingSafeInset: trailingSafeInset,
                        bottomSafeInset: bottomSafeInset
                    )
                case .favorites:
                    FavoriteQuickSwitchPanel(session: session)
                        .padding(.trailing, max(0, trailingSafeInset - 12))
                        .padding(.bottom, max(0, bottomSafeInset - 8))
                default:
                    ScrollView {
                        VStack(alignment: .leading, spacing: 10) {
                            drawerContent
                        }
                        .padding(.leading, 16)
                        .padding(.trailing, drawerTrailingPad)
                        .padding(.top, 12)
                        .padding(.bottom, drawerBottomPad)
                    }
                    .scrollIndicators(.hidden)
                }
            }
        }
    }

    @ViewBuilder
    private var drawerContent: some View {
        switch type {
        case .quality:
            if let qualities = session.entry?.qualities {
                ForEach(Array(qualities.enumerated()), id: \.offset) { idx, q in
                    let selected = idx == session.qualityIndex
                    drawerOptionRow(
                        title: selected && session.player.recoveryStats.qualityFallbacks > 0
                            ? "\(q.label)（自动降档）" : q.label,
                        selected: selected
                    ) {
                        session.selectQuality(index: idx)
                        onClose()
                    }
                }
            }

        case .source:
            if let sources = session.entry?.sources {
                ForEach(Array(sources.enumerated()), id: \.offset) { idx, s in
                    let selected = idx == session.sourceIndex
                    drawerOptionRow(
                        title: selected && session.player.recoveryStats.sourceFallbacks > 0
                            ? "\(s.label)（自动换线）" : s.label,
                        selected: selected
                    ) {
                        session.selectSource(index: idx)
                        onClose()
                    }
                }
            }

        case .scale:
            let current = portrait ? session.app.settings.portraitScale : session.app.settings.videoScale
            ForEach(portrait ? [VideoScale.fill, .fit] : VideoScale.allCases) { scale in
                drawerOptionRow(title: scale.label, selected: current == scale) {
                    if portrait { session.app.settings.portraitScale = scale }
                    else { session.app.settings.videoScale = scale }
                    onClose()
                }
            }

        case .timer:
            if let deadline = session.timerDeadline {
                let mins = max(1, Int(ceil(deadline.timeIntervalSinceNow / 60)))
                drawerCard {
                    HStack {
                        Text("当前定时：约剩 \(mins) 分钟")
                            .font(.subheadline)
                            .foregroundStyle(.white)
                        Spacer()
                        Button("取消定时", role: .destructive) {
                            session.setTimer(minutes: 0)
                            onClose()
                        }
                        .font(.subheadline.weight(.medium))
                    }
                    .frame(minHeight: 40)
                }
            }
            Text("快捷预设")
                .font(.caption.weight(.medium))
                .foregroundStyle(.white.opacity(0.6))
                .padding(.horizontal, 4)
            LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 8), count: 3), spacing: 8) {
                ForEach([15, 30, 45, 60, 90, 120], id: \.self) { m in
                    Button {
                        session.setTimer(minutes: m)
                        onClose()
                    } label: {
                        Text("\(m) 分钟")
                            .font(.subheadline)
                            .foregroundStyle(.white)
                            .frame(maxWidth: .infinity, minHeight: 38)
                            .background(Color.white.opacity(0.09), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    }
                    .buttonStyle(.plain)
                }
            }
            Text("自定义（1–1439 分钟）")
                .font(.caption.weight(.medium))
                .foregroundStyle(.white.opacity(0.6))
                .padding(.horizontal, 4)
            drawerCard {
                HStack {
                    TextField("分钟", text: $customMinutesText)
                        .keyboardType(.numberPad)
                        .foregroundStyle(.white)
                    Button("确定") {
                        if let mins = Int(customMinutesText), (1...1439).contains(mins) {
                            session.setTimer(minutes: mins)
                            onClose()
                        }
                    }
                    .font(.subheadline.weight(.semibold))
                }
                .frame(minHeight: 40)
            }

        case .more:
            LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 8), count: 3), spacing: 8) {
                if let onRotate {
                    drawerTile(portrait ? "切换到横屏" : "切换到竖屏", systemImage: "rotate.right") { onRotate() }
                }
                drawerTile("刷新", systemImage: "arrow.clockwise") {
                    onClose(); session.refresh()
                }
                if session.isPlaying {
                    drawerTile("截图", systemImage: "camera") {
                        onClose()
                        Task {
                            let res = await session.captureScreenshot()
                            if !res.savedToPhotos, let img = res.image { onShare([img]) }
                        }
                    }
                    if session.player.pipManager.isSupported {
                        drawerTile("小窗", systemImage: "pip.enter") {
                            onClose(); session.player.pipManager.start()
                        }
                    }
                }
                drawerTile(session.listening ? "取消听" : "听直播", systemImage: "headphones") {
                    session.setListening(!session.listening); onClose()
                }
                if session.room != nil {
                    drawerTile(session.followed ? "已关注" : "关注", systemImage: session.followed ? "heart.fill" : "heart") {
                        if session.followed { onNavigate(.unfollow) }
                        else { session.toggleFollow(); onClose() }
                    }
                }
                if let room = session.room, let url = FormattingHelpers.roomUrl(site: room.site, id: room.id) {
                    drawerTile("分享", systemImage: "square.and.arrow.up") {
                        onClose(); onShare(["\(session.title)\n\(url.absoluteString)"])
                    }
                }
            }

            drawerCard {
                if session.entry?.ticket != nil {
                    drawerNavRow("切换清晰度", systemImage: "sparkles.tv") { onNavigate(.quality) }
                    drawerLine
                    drawerNavRow("切换线路", systemImage: "arrow.left.arrow.right") { onNavigate(.source) }
                    drawerLine
                }
                if portrait {
                    Picker("竖屏全屏消息样式", selection: Binding(
                        get: { session.app.settings.portraitMessages },
                        set: { next in
                            session.app.settings.portraitMessages = next
                            if next == .scroll && !session.app.settings.danmakuEnabled { session.toggleDanmaku() }
                        }
                    )) {
                        ForEach(PortraitMessages.allCases, id: \.self) { Text($0.label).tag($0) }
                    }
                    .pickerStyle(.segmented)
                    .padding(10)
                    drawerLine
                }
                drawerNavRow("画面尺寸", systemImage: "aspectratio",
                             detail: (portrait ? session.app.settings.portraitScale : session.app.settings.videoScale).label) {
                    onNavigate(.scale)
                }
                drawerLine
                drawerNavRow("弹幕设置", systemImage: "captions.bubble") { onNavigate(.danmaku) }
                drawerLine
                drawerNavRow("关键词屏蔽", systemImage: "nosign") { onNavigate(.keywords) }
                drawerLine
                drawerNavRow("定时关闭", systemImage: "timer") { onNavigate(.timer) }
            }

            drawerCard {
                if session.room != nil {
                    drawerNavRow("直播间资料", systemImage: "info.circle") { onNavigate(.profile) }
                    drawerLine
                }
                drawerNavRow("关注列表", systemImage: "list.bullet") { onNavigate(.favorites) }
                if let room = session.room, let url = FormattingHelpers.roomUrl(site: room.site, id: room.id) {
                    drawerLine
                    drawerNavRow("复制链接", systemImage: "doc.on.doc") {
                        UIPasteboard.general.string = url.absoluteString
                        session.app.notice("已复制直播间链接")
                        onClose()
                    }
                    drawerLine
                    drawerNavRow("原站打开", systemImage: "arrow.up.right.square") {
                        _ = RoomExternalLauncher.openInSourceApp(room: room)
                        onClose()
                    }
                }
                if session.entry?.ticket != nil {
                    drawerLine
                    drawerNavRow("复制播放直链", systemImage: "link") { onNavigate(.copyStream) }
                }
                drawerLine
                drawerNavRow("播放信息", systemImage: "speedometer") { onNavigate(.info) }
            }

        case .profile:
            drawerCard {
                HostProfileHeader(room: session.room)
            }
            drawerCard {
                VStack(alignment: .leading, spacing: 6) {
                    if let room = session.room {
                        Text("房间号 \(room.id)")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.white.opacity(0.62))
                    }
                    Text(session.title)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(.white)
                    if !session.introduction.isEmpty {
                        Text(session.introduction)
                            .font(.caption)
                            .foregroundStyle(.white.opacity(0.72))
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 10)
            }
            if let room = session.room, let url = FormattingHelpers.roomUrl(site: room.site, id: room.id) {
                drawerCard {
                    drawerNavRow("复制链接", systemImage: "doc.on.doc") {
                        UIPasteboard.general.string = url.absoluteString
                        session.app.notice("已复制直播间链接")
                        onClose()
                    }
                    drawerLine
                    drawerNavRow("在原站应用中打开", systemImage: "arrow.up.right.square") {
                        _ = RoomExternalLauncher.openInSourceApp(room: room)
                        onClose()
                    }
                }
            }

        case .copyStream:
            drawerCard {
                VStack(alignment: .leading, spacing: 10) {
                    Text("直链包含有时效的播放参数，仅供本人使用，请勿公开转发。")
                        .font(.caption)
                        .foregroundStyle(.white.opacity(0.72))
                    Button {
                        session.copyStreamLink()
                        onClose()
                    } label: {
                        Text("复制当前线路")
                            .font(.subheadline.weight(.semibold))
                            .frame(maxWidth: .infinity, minHeight: 38)
                            .background(Color.accentColor, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                            .foregroundStyle(.white)
                    }
                    .buttonStyle(.plain)
                }
                .padding(.vertical, 10)
            }

        case .info:
            drawerCard {
                Text(session.playbackSummary())
                    .font(.system(.caption, design: .monospaced))
                    .foregroundStyle(.white)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.vertical, 10)
            }
            drawerCard {
                drawerNavRow("复制播放信息", systemImage: "doc.on.doc") {
                    UIPasteboard.general.string = session.playbackSummary()
                    session.app.notice("已复制播放信息")
                }
                drawerLine
                drawerNavRow(session.showDiagnosticsOverlay ? "隐藏诊断浮层" : "显示诊断浮层", systemImage: "speedometer") {
                    session.showDiagnosticsOverlay.toggle()
                    onClose()
                }
            }

        case .unfollow:
            drawerCard {
                VStack(alignment: .leading, spacing: 10) {
                    Text("确定取消关注「\(session.room?.displayName ?? "")」吗？")
                        .font(.subheadline)
                        .foregroundStyle(.white)
                    Button(role: .destructive) {
                        if session.followed { session.toggleFollow() }
                        onClose()
                    } label: {
                        Text("确认取消关注")
                            .font(.subheadline.weight(.semibold))
                            .frame(maxWidth: .infinity, minHeight: 38)
                            .background(Color.red.opacity(0.24), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                            .foregroundStyle(.red)
                    }
                    .buttonStyle(.plain)
                }
                .padding(.vertical, 10)
            }

        default:
            EmptyView()
        }
    }

    private var drawerLine: some View {
        Rectangle()
            .fill(Color.white.opacity(0.10))
            .frame(height: 0.5)
    }

    private func drawerCard<Content: View>(@ViewBuilder content: () -> Content) -> some View {
        VStack(spacing: 0) {
            content()
        }
        .padding(.horizontal, 12)
        .background(Color.white.opacity(0.09), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(Color.white.opacity(0.10), lineWidth: 0.5)
        )
    }

    private func drawerOptionRow(title: String, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack {
                Text(title)
                    .font(.subheadline.weight(selected ? .semibold : .regular))
                    .foregroundStyle(.white)
                Spacer()
                if selected {
                    Image(systemName: "checkmark")
                        .font(.caption.weight(.bold))
                        .foregroundStyle(Color.accentColor)
                }
            }
            .padding(.horizontal, 14)
            .frame(maxWidth: .infinity, minHeight: 42)
            .background(
                selected ? Color.accentColor.opacity(0.26) : Color.white.opacity(0.09),
                in: RoundedRectangle(cornerRadius: 10, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(selected ? Color.accentColor.opacity(0.85) : Color.white.opacity(0.10), lineWidth: selected ? 1 : 0.5)
            )
        }
        .buttonStyle(.plain)
    }

    private func drawerTile(_ title: String, systemImage: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            VStack(spacing: 5) {
                Image(systemName: systemImage)
                    .font(.subheadline.weight(.medium))
                Text(title)
                    .font(.caption2)
                    .lineLimit(1)
            }
            .foregroundStyle(.white)
            .frame(maxWidth: .infinity, minHeight: 54)
            .background(Color.white.opacity(0.09), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        }
        .buttonStyle(.plain)
    }

    private func drawerNavRow(_ title: String, systemImage: String, detail: String? = nil, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 10) {
                Image(systemName: systemImage)
                    .font(.subheadline)
                    .foregroundStyle(.white.opacity(0.82))
                    .frame(width: 20)
                Text(title)
                    .font(.subheadline)
                    .foregroundStyle(.white)
                Spacer()
                if let detail {
                    Text(detail)
                        .font(.caption)
                        .foregroundStyle(.white.opacity(0.55))
                }
                Image(systemName: "chevron.right")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(.white.opacity(0.4))
            }
            .frame(minHeight: 40)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    @ViewBuilder
    private var sheetBody: some View {
        switch type {
        case .danmaku:
            NavigationStack {
                DanmakuSettingsForm(
                    settings: Binding(
                        get: { session.app.settings.danmaku },
                        set: { session.applyDanmakuSettings($0) }
                    ),
                    danmakuEnabled: Binding(
                        get: { session.app.settings.danmakuEnabled },
                        set: { _ in session.toggleDanmaku() }
                    )
                )
                .navigationTitle("弹幕设置")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("完成", action: onClose)
                    }
                }
            }
        case .keywords:
            KeywordShieldSheet(app: session.app) {
                Task { await session.loadKeywords() }
            }
        case .favorites:
            NavigationStack {
                FavoriteQuickSwitchPanel(session: session)
                    .navigationTitle("关注列表")
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .confirmationAction) {
                            Button("关闭", action: onClose)
                        }
                    }
            }
        default:
            NavigationStack {
                List {
                    content
                }
                .listStyle(.insetGrouped)
                .navigationTitle(type.title)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("关闭", action: onClose)
                    }
                }
            }
        }
    }

    @ViewBuilder
    private var content: some View {
        switch type {
        case .more:
            Section {
                Button { onClose(); session.refresh() } label: {
                    Label("刷新", systemImage: "arrow.clockwise")
                }
                if session.entry?.ticket != nil {
                    Button { onNavigate(.quality) } label: { Label("切换清晰度", systemImage: "sparkles.tv") }
                    Button { onNavigate(.source) } label: { Label("切换线路", systemImage: "arrow.left.arrow.right") }
                }
                Button { onNavigate(.scale) } label: { Label("画面尺寸", systemImage: "aspectratio") }
                if session.isPlaying {
                    Button {
                        onClose()
                        Task {
                            let res = await session.captureScreenshot()
                            if !res.savedToPhotos, let img = res.image { onShare([img]) }
                        }
                    } label: {
                        Label("截图并保存到相册", systemImage: "camera")
                    }
                    if session.player.pipManager.isSupported {
                        Button {
                            onClose()
                            session.player.pipManager.start()
                        } label: {
                            Label("小窗播放", systemImage: "pip.enter")
                        }
                    }
                }
                Button {
                    session.setListening(!session.listening)
                    onClose()
                } label: {
                    Label(session.listening ? "关闭后台听直播" : "开启后台听直播", systemImage: "headphones")
                }
                Button { onNavigate(.timer) } label: { Label("定时关闭", systemImage: "timer") }
                Button { onNavigate(.danmaku) } label: { Label("弹幕设置", systemImage: "captions.bubble") }
                Button { onNavigate(.keywords) } label: { Label("关键词屏蔽", systemImage: "nosign") }
            }
            Section {
                if session.room != nil {
                    Button { onNavigate(.profile) } label: { Label("直播间资料", systemImage: "info.circle") }
                    Button {
                        if session.followed { onNavigate(.unfollow) }
                        else { session.toggleFollow(); onClose() }
                    } label: {
                        Label(session.followed ? "取消关注" : "关注主播", systemImage: session.followed ? "heart.fill" : "heart")
                    }
                }
                Button { onNavigate(.favorites) } label: { Label("关注列表", systemImage: "list.bullet") }
                if let room = session.room, let url = FormattingHelpers.roomUrl(site: room.site, id: room.id) {
                    Button {
                        onClose()
                        onShare(["\(session.title)\n\(url.absoluteString)"])
                    } label: { Label("分享直播间", systemImage: "square.and.arrow.up") }
                    Button {
                        UIPasteboard.general.string = url.absoluteString
                        session.app.notice("已复制直播间链接")
                        onClose()
                    } label: { Label("复制链接", systemImage: "doc.on.doc") }
                    Button {
                        _ = RoomExternalLauncher.openInSourceApp(room: room)
                        onClose()
                    } label: { Label("在原站应用中打开", systemImage: "arrow.up.right.square") }
                }
                if session.entry?.ticket != nil {
                    Button { onNavigate(.copyStream) } label: { Label("复制播放直链", systemImage: "link") }
                }
                Button { onNavigate(.info) } label: { Label("播放信息", systemImage: "speedometer") }
            }

        case .quality:
            if let qualities = session.entry?.qualities {
                ForEach(Array(qualities.enumerated()), id: \.offset) { idx, q in
                    Button {
                        session.selectQuality(index: idx)
                        onClose()
                    } label: {
                        HStack {
                            Text(idx == session.qualityIndex && session.player.recoveryStats.qualityFallbacks > 0
                                 ? "\(q.label)（自动降档）" : q.label)
                                .foregroundStyle(.primary)
                            Spacer()
                            if idx == session.qualityIndex {
                                Image(systemName: "checkmark").foregroundStyle(Color.accentColor)
                            }
                        }
                    }
                }
            }

        case .source:
            if let sources = session.entry?.sources {
                ForEach(Array(sources.enumerated()), id: \.offset) { idx, s in
                    Button {
                        session.selectSource(index: idx)
                        onClose()
                    } label: {
                        HStack {
                            Text(idx == session.sourceIndex && session.player.recoveryStats.sourceFallbacks > 0
                                 ? "\(s.label)（自动换线）" : s.label)
                                .foregroundStyle(.primary)
                            Spacer()
                            if idx == session.sourceIndex {
                                Image(systemName: "checkmark").foregroundStyle(Color.accentColor)
                            }
                        }
                    }
                }
            }

        case .scale:
            ForEach(VideoScale.allCases) { scale in
                Button {
                    session.app.settings.videoScale = scale
                    onClose()
                } label: {
                    HStack {
                        Text(scale.label).foregroundStyle(.primary)
                        Spacer()
                        if session.app.settings.videoScale == scale {
                            Image(systemName: "checkmark").foregroundStyle(Color.accentColor)
                        }
                    }
                }
            }

        case .timer:
            if let deadline = session.timerDeadline {
                let mins = max(1, Int(ceil(deadline.timeIntervalSinceNow / 60)))
                Section("当前定时：约剩 \(mins) 分钟") {
                    Button("取消定时", role: .destructive) {
                        session.setTimer(minutes: 0)
                        onClose()
                    }
                }
            }
            Section("快捷预设") {
                ForEach([15, 30, 45, 60, 90, 120], id: \.self) { m in
                    Button("\(m) 分钟") {
                        session.setTimer(minutes: m)
                        onClose()
                    }
                }
            }
            Section("自定义（1–1439 分钟）") {
                HStack {
                    TextField("分钟", text: $customMinutesText)
                        .keyboardType(.numberPad)
                    Button("确定") {
                        if let mins = Int(customMinutesText), (1...1439).contains(mins) {
                            session.setTimer(minutes: mins)
                            onClose()
                        }
                    }
                }
            }

        case .profile:
            Section {
                HostProfileHeader(room: session.room)
            }
            Section("房间信息") {
                if let room = session.room {
                    LabeledContent("房间号", value: room.id)
                }
                Text(session.title)
                if !session.introduction.isEmpty {
                    Text(session.introduction)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
            if let room = session.room, let url = FormattingHelpers.roomUrl(site: room.site, id: room.id) {
                Section {
                    Button("复制链接") {
                        UIPasteboard.general.string = url.absoluteString
                        session.app.notice("已复制直播间链接")
                        onClose()
                    }
                    Button("在原站应用中打开") {
                        _ = RoomExternalLauncher.openInSourceApp(room: room)
                        onClose()
                    }
                }
            }

        case .copyStream:
            Section {
                Text("直链包含有时效的播放参数，仅供本人使用，请勿公开转发。")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                Button("复制当前线路") {
                    session.copyStreamLink()
                    onClose()
                }
            }

        case .info:
            Section {
                Text(session.playbackSummary())
                    .font(.system(.footnote, design: .monospaced))
            }
            Section {
                Button("复制播放信息") {
                    UIPasteboard.general.string = session.playbackSummary()
                    session.app.notice("已复制播放信息")
                }
                Button(session.showDiagnosticsOverlay ? "隐藏诊断浮层" : "显示诊断浮层") {
                    session.showDiagnosticsOverlay.toggle()
                    onClose()
                }
            }

        case .unfollow:
            Section {
                Text("确定取消关注「\(session.room?.displayName ?? "")」吗？")
                Button("确认取消关注", role: .destructive) {
                    if session.followed { session.toggleFollow() }
                    onClose()
                }
            }

        default:
            EmptyView()
        }
    }
}
