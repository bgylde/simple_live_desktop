import AVFoundation
import Combine
import SwiftUI

@MainActor
struct LiveRoom: View {
    let key: RoomKey
    @Environment(\.scenePhase) private var phase
    @StateObject private var session = MediaSession()
    @StateObject private var mediaKeys = RoomMediaCommands()
    @State private var chat = RoomChat()
    @State private var monitor = ReplayMonitor()
    @AppStorage("room.chat") private var showChat = true
    @AppStorage("room.overlay") private var showOverlay = true
    @AppStorage("room.history") private var history = true
    @AppStorage("room.fps") private var fps = ReplayOptions.defaultFPS
    @State private var lookup: Task<Void, Never>?
    @State private var room: RoomInfo?
    @State private var entry: RoomEntry?
    @State private var followed: Bool?
    @State private var saving = false
    @State private var recorded = false
    @State private var started = false
    @State private var foreground = false
    @State private var fullscreen = false
    @State private var controls = RoomControls()
    @State private var filterRevision: UInt64 = 0
    @State private var editingKeywords = false
    @State private var overlayRevision: UInt64 = 0
    @State private var blocked: [String]?
    @State private var filterFailed = false
    @State private var selected: Int?
    @State private var quality = ""
    @State private var notice: String?
    @State private var storageIssue: String?

    private var status: String {
        if lookup != nil { return "正在获取房间…" }
        if let notice { return notice }
        return session.message
    }

    private var sleepKey: RoomControls.Instant? {
        phase == .background ? nil : controls.deadline
    }

    private var filterRequest: UInt64? {
        guard phase == .active, session.playing, showOverlay || (showChat && !fullscreen) else { return nil }
        return filterRevision
    }

    var body: some View {
        GeometryReader { proxy in
            let wide = proxy.size.width >= 760 || (proxy.size.width >= 600 && proxy.size.width > proxy.size.height)
            let layout = wide ? AnyLayout(HStackLayout(spacing: 0)) : AnyLayout(VStackLayout(spacing: 0))
            layout {
                video
                    .frame(height: wide || fullscreen ? nil : min(proxy.size.height * 0.45, proxy.size.width * 9 / 16))
                    .frame(maxWidth: .infinity, maxHeight: wide || fullscreen ? .infinity : nil)
                    .background(.black)
                if !fullscreen {
                    panel(height: proxy.size.height)
                        .frame(width: wide ? min(390, proxy.size.width * 0.40) : nil)
                }
            }
        }
        .navigationTitle(room?.displayName ?? key.siteTitle)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(fullscreen ? .hidden : .visible, for: .navigationBar)
        .sheet(isPresented: $editingKeywords) {
            NavigationStack { KeywordEditor(sheet: true) }
        }
        .onAppear {
            foreground = phase == .active
            if foreground && !started { started = true; openRoom() }
        }
        .onDisappear { foreground = false; release(.stop) }
        .task(id: sleepKey) { [sleepKey] in
            if let sleepKey { await waitForTimer(sleepKey) }
        }
        .task(id: filterRequest) { [filterRequest] in
            if let filterRequest { await loadFilters(filterRequest) }
        }
        .onReceive(NotificationCenter.default.publisher(for: RoomStore.listsChanged)
            .receive(on: RunLoop.main)) { _ in filterRevision &+= 1 }
        .onChange(of: phase) { current in
            foreground = current == .active
            session.background(current == .background)
            if current == .background {
                release(.background)
                notice = "已在后台停止，点按重新连接"
            } else if !closeIfDue() {
                if foreground && !started { started = true; openRoom() }
                resumeIfReady()
                updateChat()
            }
        }
        .onChange(of: session.playing) { playing in
            updateChat()
            if !playing { fullscreen = false }
            if playing { mediaKeys.update(playing: true) }
            else if controls.pause == .open { mediaKeys.clear() }
            recordIfReady()
        }
        .onChange(of: session.firstFrameMs) { _ in recordIfReady() }
        .onChange(of: fullscreen) { _ in updateChat() }
        .onChange(of: showChat) { _ in updateChat() }
        .onChange(of: showOverlay) { _ in updateChat() }
        .onReceive(mediaKeys.events, perform: mediaCommand)
        .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.mediaServicesWereLostNotification)
            .receive(on: RunLoop.main)) { _ in mediaServices(restored: false) }
        .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.mediaServicesWereResetNotification)
            .receive(on: RunLoop.main)) { _ in mediaServices(restored: true) }
        .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.interruptionNotification)
            .receive(on: RunLoop.main), perform: interruption)
        .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.routeChangeNotification)
            .receive(on: RunLoop.main)) { notification in
                guard let reason = notification.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt,
                      reason == AVAudioSession.RouteChangeReason.oldDeviceUnavailable.rawValue else { return }
                pause(.pause, reason: "音频设备已断开")
            }
    }

    private var video: some View {
        ZStack {
            Color.black
            if let movie = session.movie {
                SampleSurface(movie: movie).id(ObjectIdentifier(movie))
                if session.playing {
                    PictureGestures(movie: movie, levels: $controls.levels, fullscreen: $fullscreen)
                        .id(ObjectIdentifier(movie)).allowsHitTesting(phase == .active)
                }
                if phase == .active && session.playing && showOverlay, let blocked {
                    RoomOverlay(chat: chat, blocked: blocked, fps: fps, monitor: monitor)
                        .id(overlayRevision).allowsHitTesting(false)
                }
                if !session.playing { ProgressView().tint(.white) }
            } else {
                VStack(spacing: 10) {
                    if lookup != nil { ProgressView().tint(.white) }
                    else { Image(systemName: "play.rectangle").font(.largeTitle) }
                    Text(status).font(.subheadline).multilineTextAlignment(.center)
                }.foregroundStyle(.white).padding()
            }
        }
        .overlay(alignment: .topTrailing) {
            if let movie = session.movie, session.playing { playerBar(movie) }
        }
    }

    private func playerBar(_ movie: SampleMovie) -> some View {
        HStack(spacing: 2) {
            sleepMenu
            if fullscreen {
                Menu {
                    Toggle("弹幕", isOn: $showOverlay)
                    Section("上下滑动 · 左侧调亮度，右侧调音量") {
                        levelMenu(.brightness, title: "画面亮度", movie: movie)
                        levelMenu(.volume, title: "播放音量", movie: movie)
                        Button("还原画面和音量") {
                            if session.movie === movie { controls.levels = RoomLevels() }
                        }
                    }
                    Button("退出全屏") { fullscreen = false }.keyboardShortcut(.cancelAction)
                    Button("暂停播放") {
                        if session.movie === movie { mediaCommand(.pause) }
                    }
                    Button("停止播放", role: .destructive) {
                        guard session.movie === movie else { return }
                        release(.stop)
                        notice = "已停止播放"
                    }
                } label: {
                    Image(systemName: "slider.horizontal.3").frame(width: 44, height: 44)
                }
                .accessibilityLabel("播放设置")
            }
            Button { fullscreen.toggle() } label: {
                Image(systemName: fullscreen ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right")
                    .frame(width: 44, height: 44)
            }
            .keyboardShortcut("f", modifiers: [.command, .control])
            .accessibilityLabel(fullscreen ? "退出全屏" : "全屏")
            .accessibilityHint("双击画面也可切换全屏")
        }
        .font(.subheadline.weight(.semibold)).foregroundStyle(.white).tint(.white)
        .background(.black.opacity(0.65), in: Capsule()).padding(8)
    }

    private func levelMenu(_ side: RoomLevels.Side, title: String, movie: SampleMovie) -> some View {
        let percent = Int((controls.levels.value(side) * 100).rounded())
        return Menu("\(title) · \(percent)%") {
            ForEach(side == .volume ? [100, 75, 50, 25, 0] : [100, 75, 50, 25], id: \.self) { choice in
                Button("\(choice)%") {
                    guard session.movie === movie else { return }
                    controls.levels.set(side, value: Double(choice) / 100)
                }
            }
        }
    }

    private var sleepMenu: some View {
        Menu {
            Section("定时关闭") {
                ForEach([15, 30, 45, 60, 90, 120], id: \.self) { minutes in
                    Button("\(minutes) 分钟后关闭") {
                        guard session.playing || controls.deadline != nil, !closeIfDue() else { return }
                        controls.schedule(minutes: minutes, from: ContinuousClock().now)
                    }
                }
                if controls.deadline != nil {
                    Button("取消定时", role: .destructive) {
                        if !closeIfDue() { controls.schedule(minutes: nil, from: ContinuousClock().now) }
                    }
                }
            }
        } label: {
            HStack(spacing: 4) {
                Image(systemName: "moon.zzz")
                if let minutes = controls.minutesLeft { Text("\(minutes) 分").monospacedDigit() }
            }.padding(.horizontal, 8).frame(minWidth: 44, minHeight: 44)
        }
        .accessibilityLabel("定时关闭")
        .accessibilityValue(controls.minutesLeft.map { "剩余 \($0) 分钟" } ?? "未设置")
    }

    private func panel(height: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let room {
                        HStack(spacing: 10) {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(room.title.isEmpty ? room.displayName : room.title)
                                    .font(.headline).lineLimit(2)
                                Text("\(room.key.siteTitle) · \(room.displayName) · \(room.id)")
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                            Spacer(minLength: 0)
                            Button(followed == true ? "已关注" : "关注") { toggleFollow(room) }
                                .buttonStyle(.bordered)
                                .disabled(followed == nil || saving)
                        }
                    }
                    if let storageIssue { Text(storageIssue).font(.footnote).foregroundStyle(.orange) }
                    if filterFailed, filterRequest != nil {
                        Button("屏蔽词读取失败，互动已暂停。点按重试") { filterRevision &+= 1 }
                            .font(.footnote)
                    }
                    Text(status).font(.subheadline).foregroundStyle(.secondary)
                    if !session.playing && controls.deadline != nil {
                        HStack { Text("定时关闭"); Spacer(); sleepMenu }
                    }
                    HStack {
                        if lookup != nil {
                            Button("取消") { release(.stop); notice = "已取消" }
                        } else if session.movie != nil || controls.pause != .open {
                            if session.playing || controls.pause == .interrupted || controls.pause == .pending {
                                Button(controls.pause == .interrupted ? "保持暂停" : "暂停") { mediaCommand(.pause) }
                            } else if controls.pause == .paused {
                                Button("继续直播") { mediaCommand(.play) }.buttonStyle(.borderedProminent)
                            }
                            Button("停止") { release(.stop); notice = "已停止播放" }
                        } else {
                            Button("重新连接") { openRoom() }.buttonStyle(.borderedProminent)
                                .disabled(!session.servicesAvailable)
                        }
                        Spacer()
                        if controls.pause == .open, let entry, let ticket = entry.ticket {
                            if !entry.qualities.isEmpty {
                                Menu(quality.isEmpty ? "画质" : quality) {
                                    ForEach(entry.qualities, id: \.id) { item in
                                        Button(item.label) {
                                            guard self.entry?.ticket === ticket else { return }
                                            openRoom(quality: item)
                                        }
                                    }
                                }
                            }
                            Menu("线路") {
                                ForEach(entry.sources.indices, id: \.self) { index in
                                    let source = entry.sources[index]
                                    Button {
                                        play(entry, index: index)
                                    } label: {
                                        let name = source.label.isEmpty ? "线路 \(index + 1)" : source.label
                                        if source.hls { Text("\(name) · 暂不支持 HLS") }
                                        else if selected == index { Label(name, systemImage: "checkmark") }
                                        else { Text(name) }
                                    }.disabled(source.hls)
                                }
                            }
                        }
                    }
                    HStack(spacing: 16) {
                        Toggle("弹幕", isOn: $showOverlay)
                        Toggle("聊天", isOn: $showChat)
                    }.font(.subheadline)
                    Button("普通屏蔽词") { editingKeywords = true }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxHeight: session.playing && showChat ? min(225, height * 0.49) : .infinity)
            if session.playing && showChat {
                Divider()
                ChatPanel(chat: chat)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .padding(14)
    }

    private func mediaServices(restored: Bool) {
        started = true
        session.mediaServices(restored: restored)
        release(.stop)
        notice = restored ? "媒体服务已重置，请重新连接" : "媒体服务暂不可用"
    }

    private func interruption(_ notification: Notification) {
        guard let info = notification.userInfo,
              let raw = info[AVAudioSessionInterruptionTypeKey] as? UInt,
              let type = AVAudioSession.InterruptionType(rawValue: raw) else { return }
        switch type {
        case .began:
            pause(session.playing ? .beganPlaying : .beganSilent, reason: "音频中断")
        case .ended:
            guard controls.pause == .interrupted || controls.pause == .held || controls.pause == .pending else { return }
            let options = info[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0
            let allowed = AVAudioSession.InterruptionOptions(rawValue: options).contains(.shouldResume)
            controls.pause.receive(allowed ? .allow : .deny)
            notice = controls.pause == .pending ? "回到前台后继续直播" : "已暂停"
            resumeIfReady()
        @unknown default: break
        }
    }

    private func mediaCommand(_ command: RoomMediaCommands.Command) {
        switch command {
        case .play:
            controls.pause.receive(.play)
            resumeIfReady()
        case .pause:
            pause(.pause, reason: "已暂停")
        case .toggle:
            mediaCommand(controls.pause == .paused ? .play : .pause)
        }
    }

    private func pause(_ event: RoomPause.Event, reason: String) {
        if lookup != nil {
            release(.restart)
            notice = reason + "，请重新连接"
            return
        }
        guard session.movie != nil || controls.pause != .open else { return }
        controls.pause.receive(event)
        chat.stop()
        blocked = nil
        filterRevision &+= 1
        session.stop()
        fullscreen = false
        mediaKeys.update(playing: false)
        notice = reason
    }

    private func resumeIfReady() {
        guard controls.pause == .pending, !closeIfDue(),
              controls.pause.takeResume(active: foreground) else { return }
        guard let entry, let selected else {
            mediaKeys.clear()
            notice = "请重新连接"
            return
        }
        // 仅尝试原票据、原线路。新建读取器和渲染时钟，从直播关键帧重新开始。
        play(entry, index: selected)
    }

    private func openRoom(quality choice: QualityInfo? = nil) {
        guard session.servicesAvailable, controls.pause == .open, !closeIfDue() else { return }
        let prior = entry?.ticket
        release(.restart)
        notice = nil
        selected = nil
        quality = choice?.label ?? ""
        let address = room?.key ?? key
        lookup = Task {
            do {
                let next = try await withSiteRequest { request -> RoomEntry in
                    if let prior, let choice {
                        return try request.selectQuality(ticket: prior, qualityId: choice.id)
                    }
                    do {
                        return try request.openRoom(site: address.site, id: address.id)
                    } catch LiveError.Offline {
                        let info = try request.roomDetail(site: address.site, id: address.id)
                        return RoomEntry(room: info, qualities: [], sources: [], ticket: nil)
                    }
                }
                guard !Task.isCancelled else { return }
                let following = try? await RoomStore.shared.followed(next.room)
                guard !Task.isCancelled else { return }
                followed = following
                storageIssue = following == nil ? "无法读取关注状态" : nil
                room = next.room
                entry = next
                lookup = nil
                if next.ticket == nil {
                    notice = next.room.live ? "站点需要验证，当前仅可查看房间" : "主播未开播"
                } else if let index = next.sources.firstIndex(where: { !$0.hls }) {
                    play(next, index: index)
                } else {
                    notice = "当前画质只提供 HLS，请尝试其他画质"
                }
            } catch {
                guard !Task.isCancelled else { return }
                lookup = nil
                notice = liveMessage(error)
            }
        }
    }

    private func play(_ next: RoomEntry, index: Int) {
        guard session.servicesAvailable, controls.pause == .open, !closeIfDue(), let ticket = next.ticket,
              entry?.ticket === ticket, next.sources.indices.contains(index),
              !next.sources[index].hls else { return }
        guard foreground else {
            notice = "窗口未激活，请回到前台后重试"
            return
        }
        notice = nil
        mediaKeys.clear()
        selected = index
        chat.stop()
        blocked = nil
        filterRevision &+= 1
        session.startLive(ticket: ticket, index: index, volume: controls.levels.volume)
    }

    private func recordIfReady() {
        guard let room, history, session.playing, !recorded else { return }
        if #available(iOS 17.4, *), session.firstFrameMs == nil { return }
        recorded = true
        Task {
            do { try await RoomStore.shared.watched(room) }
            catch { storageIssue = "无法保存观看记录" }
        }
    }

    private func toggleFollow(_ room: RoomInfo) {
        guard let existing = followed, !saving else { return }
        saving = true
        Task {
            defer { saving = false }
            do {
                try await RoomStore.shared.follow(room, enabled: !existing)
                followed = !existing
                storageIssue = nil
            } catch { storageIssue = "关注状态更新失败，请重试" }
        }
    }

    private func loadFilters(_ requested: UInt64) async {
        do {
            let words = try await RoomStore.shared.keywords()
            guard !Task.isCancelled, requested == filterRequest else { return }
            if let blocked, !KeywordSnapshot.equal(blocked, words) {
                chat.canvas?.stop()
                overlayRevision &+= 1
            }
            blocked = words
            filterFailed = false
            updateChat()
        } catch {
            guard !Task.isCancelled, requested == filterRequest else { return }
            chat.stop()
            chat.canvas?.stop()
            blocked = nil
            filterFailed = true
        }
    }

    private func updateChat() {
        guard filterRequest != nil else { blocked = nil; chat.stop(); return }
        guard let blocked else { return }
        chat.update(ticket: entry?.ticket, list: showChat && !fullscreen, overlay: showOverlay, blocked: blocked)
    }

    private func waitForTimer(_ expected: RoomControls.Instant) async {
        let clock = ContinuousClock()
        while !Task.isCancelled && phase != .background {
            switch controls.tick(expected, at: clock.now) {
            case .inactive: return
            case .stop: timedStop(); return
            case let .wait(next):
                do { try await clock.sleep(until: next, tolerance: nil) }
                catch { return }
            }
        }
    }

    private func closeIfDue() -> Bool {
        guard let deadline = controls.deadline, ContinuousClock().now >= deadline else { return false }
        timedStop()
        return true
    }

    private func timedStop() {
        release(.stop)
        notice = "定时已到，已停止播放"
    }

    private func release(_ reason: RoomControls.Release) {
        controls.release(reason)
        mediaKeys.clear()
        lookup?.cancel()
        lookup = nil
        chat.stop()
        blocked = nil
        filterFailed = false
        session.stop()
        entry = nil
        fullscreen = false
    }
}

/// 交互层避开两侧系统手势和顶部控制栏。滑动期间只更新局部预览，结束时才写回房间。
@MainActor
private struct PictureGestures: View {
    let movie: SampleMovie
    @Binding var levels: RoomLevels
    @Binding var fullscreen: Bool
    @GestureState private var preview: (side: RoomLevels.Side, levels: RoomLevels)? = nil

    var body: some View {
        let current = fullscreen ? (preview?.levels ?? levels) : levels
        ZStack {
            Color.black.opacity(1 - current.brightness).allowsHitTesting(false)
            GeometryReader { proxy in
                let area = Color.clear.contentShape(Rectangle())
                    .onTapGesture(count: 2) { fullscreen.toggle() }
                if fullscreen {
                    area.simultaneousGesture(adjustment(in: proxy.size))
                } else {
                    area
                }
            }
            .padding(.horizontal, 36).padding(.top, 64).padding(.bottom, 28)
            if fullscreen, let preview {
                let percent = Int((current.value(preview.side) * 100).rounded())
                Label("\(percent)%", systemImage: preview.side == .brightness ? "sun.max.fill" : "speaker.wave.2.fill")
                    .font(.headline.monospacedDigit()).foregroundStyle(.white)
                    .padding(.vertical, 10).padding(.horizontal, 16)
                    .background(.black.opacity(0.75), in: Capsule()).allowsHitTesting(false)
            }
        }
        .onAppear { movie.setVolume(levels.volume) }
        .onChange(of: current.volume) { volume in movie.setVolume(volume) }
    }

    private func adjustment(in size: CGSize) -> some Gesture {
        DragGesture(minimumDistance: 12)
            .updating($preview) { value, state, _ in
                state = change(value, in: size)
            }
            .onEnded { value in
                if let result = change(value, in: size), fullscreen {
                    levels = result.levels
                }
            }
    }

    private func change(_ value: DragGesture.Value, in size: CGSize)
        -> (side: RoomLevels.Side, levels: RoomLevels)? {
        levels.drag(x: Double(value.startLocation.x), width: Double(size.width), height: Double(size.height),
                    dx: Double(value.translation.width), dy: Double(value.translation.height))
    }
}
