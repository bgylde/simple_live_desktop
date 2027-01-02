import AVFoundation
import MediaPlayer
import Observation
import SwiftUI
import UIKit

@MainActor
@Observable
private final class SystemVolumeBridge {
    private final class ObservationBox: @unchecked Sendable {
        var value: NSKeyValueObservation?
    }

    private(set) var volume: Float = 0.5
    private let observationBox = ObservationBox()
    weak var volumeSlider: UISlider?

    init() {
        let session = AVAudioSession.sharedInstance()
        volume = session.outputVolume
        observationBox.value = session.observe(\.outputVolume, options: [.new]) { [weak self] _, change in
            guard let next = change.newValue else { return }
            Task { @MainActor [weak self] in
                self?.volume = next
            }
        }
    }

    deinit {
        observationBox.value?.invalidate()
    }

    func setVolume(_ value: Float) {
        let clamped = min(max(value, 0.0), 1.0)
        volume = clamped
        volumeSlider?.setValue(clamped, animated: false)
        volumeSlider?.sendActions(for: .valueChanged)
    }
}

private struct SystemVolumeSliderHost: UIViewRepresentable {
    let bridge: SystemVolumeBridge

    func makeUIView(context: Context) -> MPVolumeView {
        let view = MPVolumeView(frame: CGRect(x: 0, y: 0, width: 1, height: 1))
        view.alpha = 0.001
        view.isUserInteractionEnabled = false
        if let slider = view.subviews.compactMap({ $0 as? UISlider }).first {
            bridge.volumeSlider = slider
        }
        return view
    }

    func updateUIView(_ uiView: MPVolumeView, context: Context) {
        if bridge.volumeSlider == nil,
           let slider = uiView.subviews.compactMap({ $0 as? UISlider }).first {
            bridge.volumeSlider = slider
        }
    }
}

public struct RoomPlayerView: View {
    @Bindable var session: RoomSession
    var safeAreaInsets: EdgeInsets? = nil
    var onSwipeOffsetChanged: ((CGFloat) -> Void)? = nil

    @Environment(\.adaptiveContext) private var context

    @State private var directionOverride: FullscreenDirection?
    @State private var portrait = false
    @State private var showControls = true
    @State private var locked = false
    @State private var gestureHint = ""
    @State private var activeMenu: RoomMenuType?
    @State private var menuHistory: [RoomMenuType] = []
    @State private var lastImmersive = false
    @State private var hideControlsTask: Task<Void, Never>?
    @State private var gestureClearTask: Task<Void, Never>?
    @State private var shareItems: [Any]?
    @State private var dragStartRatio: CGFloat?
    @State private var dragIsBrightness = true
    @State private var volumeBridge = SystemVolumeBridge()
    @State private var immersiveSwipeOffset: CGFloat = 0

    public init(
        session: RoomSession,
        safeAreaInsets: EdgeInsets? = nil,
        onSwipeOffsetChanged: ((CGFloat) -> Void)? = nil
    ) {
        self.session = session
        self.safeAreaInsets = safeAreaInsets
        self.onSwipeOffsetChanged = onSwipeOffsetChanged
    }

    private func resolvedSafeInsets(fallback: EdgeInsets) -> EdgeInsets {
        if let provided = safeAreaInsets,
           (provided.top > 0 || provided.bottom > 0 || provided.leading > 0 || provided.trailing > 0) {
            return provided
        }
        if fallback.top > 0 || fallback.bottom > 0 || fallback.leading > 0 || fallback.trailing > 0 {
            return fallback
        }
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let window = scenes.flatMap(\.windows).first(where: \.isKeyWindow)
            ?? scenes.flatMap(\.windows).first
        if let insets = window?.safeAreaInsets {
            return EdgeInsets(
                top: insets.top,
                leading: insets.left,
                bottom: insets.bottom,
                trailing: insets.right
            )
        }
        return providedOrZero(safeAreaInsets ?? fallback)
    }

    private func providedOrZero(_ insets: EdgeInsets) -> EdgeInsets {
        insets
    }

    public var body: some View {
        GeometryReader { proxy in
            let safeInsets = resolvedSafeInsets(fallback: proxy.safeAreaInsets)
            let safeSize = CGSize(
                width: max(1, proxy.size.width - safeInsets.leading - safeInsets.trailing),
                height: max(1, proxy.size.height - safeInsets.top - safeInsets.bottom)
            )
            let localCtx = AdaptiveLayoutContext(
                containerSize: safeSize,
                horizontalSizeClass: context.horizontalSizeClass,
                verticalSizeClass: context.verticalSizeClass,
                division: currentDivisionRegion(from: proxy) ?? context.division
            )
            let isWideOrDuo = (localCtx.division != nil) ||
                (localCtx.horizontalSizeClass == .regular && localCtx.verticalSizeClass == .regular)
            let pipActive = session.player.pipManager.isActive
            let arrangement = AdaptiveLayoutCalculator.playerArrangement(
                context: localCtx,
                fullscreenRequested: session.fullscreen,
                landscapePanelRequested: session.landscapePanel,
                pipActive: pipActive
            )
            let immersive = (arrangement == .immersive)
            let showPanel = !pipActive && !immersive
            let phone = UIDevice.current.userInterfaceIdiom == .phone && !isWideOrDuo
            let defaultPortrait = session.app.settings.defaultWatchMode == .portrait
            let direction: FullscreenDirection = phone && session.fullscreen && !pipActive
                ? (directionOverride ?? (defaultPortrait ? .portrait : session.app.settings.fullscreenDirection.resolved(aspect: session.player.measuredAspect)))
                : .auto
            let vertical = direction == .portrait
            let showChat = showPanel || (vertical && (session.app.settings.portraitMessages == .chat || activeMenu == .chat))
            let scOnVideo = immersive && (!vertical || session.app.settings.portraitMessages != .off) &&
                session.app.settings.showPlayerSc && session.app.settings.danmaku.superChats &&
                session.supportsPinned

            ZStack {
                (showPanel ? Color(.systemBackground) : Color.black)

                layoutBody(
                    arrangement: arrangement,
                    size: proxy.size,
                    safeSize: safeSize,
                    safeInsets: safeInsets,
                    immersive: immersive,
                    isWideOrDuo: isWideOrDuo,
                    showPanel: showPanel,
                    pipActive: pipActive,
                    scOnVideo: scOnVideo
                )

                // Hidden MPVolumeView slider for reliable hardware volume drag adjustments
                SystemVolumeSliderHost(bridge: volumeBridge)
                    .frame(width: 1, height: 1)
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)

                // 横屏从右侧打开菜单，竖屏从底部打开。
                if immersive, let menu = activeMenu {
                    fullscreenDrawerOverlay(menu: menu, size: proxy.size, safeInsets: safeInsets, phone: phone)
                        .zIndex(50)
                }
            }
            .animation(.spring(response: 0.28, dampingFraction: 0.88), value: activeMenu != nil && immersive)
            .background(
                EdgeSwipeBackInstaller(
                    enabled: !locked && !pipActive && activeMenu == nil,
                    onChanged: { translationX in
                        if immersive {
                            immersiveSwipeOffset = min(translationX * 0.35, 120)
                        } else {
                            onSwipeOffsetChanged?(translationX)
                        }
                    },
                    onEnded: { shouldComplete in
                        if immersive {
                            withAnimation(.easeOut(duration: 0.2)) {
                                immersiveSwipeOffset = 0
                            }
                            if shouldComplete {
                                exitImmersive(isWideOrDuo: isWideOrDuo)
                            }
                        } else if shouldComplete {
                            let target = max(proxy.size.width, 400)
                            withAnimation(.easeOut(duration: 0.18)) {
                                onSwipeOffsetChanged?(target)
                            }
                            Task { @MainActor in
                                try? await Task.sleep(nanoseconds: 160_000_000)
                                onSwipeOffsetChanged?(0)
                                session.app.closeRoom(session)
                            }
                        } else {
                            withAnimation(.spring(response: 0.26, dampingFraction: 0.86)) {
                                onSwipeOffsetChanged?(0)
                            }
                        }
                    }
                )
            )
            .offset(x: immersive ? immersiveSwipeOffset : 0)
            .statusBarHidden(immersive && !vertical)
            .onChange(of: [showChat, scOnVideo, pipActive], initial: true) { _, _ in
                session.updateInteractiveChat(showChat: showChat, superChatOnly: !showChat && scOnVideo, inPip: pipActive)
            }
            .onChange(of: direction) { _, next in
                if session.fullscreen {
                    OrientationController.shared.enterRoom(isWideOrDuo: isWideOrDuo, direction: next)
                }
            }
            .onChange(of: vertical, initial: true) { _, enabled in
                portrait = enabled
                if enabled { showControls = true }
                resetHideTimer()
            }
            .onChange(of: immersive) { _, nowImmersive in
                lastImmersive = nowImmersive
                menuHistory.removeAll()
            }
            .onChange(of: isWideOrDuo) { _, wide in
                OrientationController.shared.enterRoom(isWideOrDuo: wide, direction: direction)
            }
            .onChange(of: pipActive) { _, isPip in
                if isPip {
                    closeMenu()
                    showControls = false
                }
            }
            .onAppear {
                lastImmersive = immersive
                OrientationController.shared.enterRoom(
                    isWideOrDuo: isWideOrDuo,
                    direction: direction
                )
                resetHideTimer()
            }
        }
        .ignoresSafeArea()
        .sheet(item: Binding(
            get: { lastImmersive ? nil : activeMenu },
            set: { if !lastImmersive { activeMenu = $0 } }
        )) { menu in
            RoomMenuSheet(
                type: menu,
                session: session,
                onNavigate: { next in activeMenu = next },
                onShare: { items in shareItems = items },
                onClose: { closeMenu() }
            )
        }
        .sheet(isPresented: Binding(
            get: { shareItems != nil },
            set: { if !$0 { shareItems = nil } }
        )) {
            if let shareItems {
                ShareSheet(items: shareItems)
            }
        }
        .alert("定时关闭", isPresented: $session.showTimerExtensionAlert) {
            Button("立即关闭", role: .destructive) {
                session.app.closeRoom(session)
            }
            Button("延长 10 分钟") {
                session.extendTimer(minutes: 10)
            }
        } message: {
            Text("将在 \(session.timerRemainingSeconds) 秒后关闭直播间，是否延长观看时间？")
        }
    }

    @ViewBuilder
    private func layoutBody(
        arrangement: PlayerPaneArrangement,
        size: CGSize,
        safeSize: CGSize,
        safeInsets: EdgeInsets,
        immersive: Bool,
        isWideOrDuo: Bool,
        showPanel: Bool,
        pipActive: Bool,
        scOnVideo: Bool
    ) -> some View {
        // Keep `VideoLayerView` and `DanmakuCanvasView` mounted inside ONE persistent view slot
        // across portrait / fullscreen landscape / side-by-side transitions so AVSampleBufferDisplayLayer
        // never flashes black or detaches mid-playback.
        let topBarHeight: CGFloat = 48
        let actionBarHeight: CGFloat = 48

        ZStack(alignment: .topLeading) {
            if !immersive {
                switch arrangement {
                case .sideBySide(let videoWidth, let gap):
                    HStack(spacing: 0) {
                        VStack(spacing: 0) {
                            roomTopBar(immersive: false, isWideOrDuo: isWideOrDuo)
                                .frame(height: topBarHeight)
                            Spacer(minLength: 0)
                            roomActionBar(wide: videoWidth >= 500)
                                .frame(height: actionBarHeight)
                        }
                        .frame(width: videoWidth)
                        Divider()
                            .frame(width: gap)
                        RoomPanelView(session: session, onOpenMenu: { openMenu($0) })
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                    .padding(.top, safeInsets.top)
                    .padding(.bottom, safeInsets.bottom)
                    .padding(.leading, safeInsets.leading)
                    .padding(.trailing, safeInsets.trailing)

                case .stacked(let videoHeight, let gap):
                    VStack(spacing: 0) {
                        roomTopBar(immersive: false, isWideOrDuo: isWideOrDuo)
                            .frame(height: topBarHeight)
                        Spacer()
                            .frame(height: videoHeight + gap)
                        RoomPanelView(session: session, onOpenMenu: { openMenu($0) })
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                        roomActionBar(wide: safeSize.width >= 500)
                            .frame(height: actionBarHeight)
                    }
                    .padding(.top, safeInsets.top)
                    .padding(.bottom, safeInsets.bottom)
                    .padding(.leading, safeInsets.leading)
                    .padding(.trailing, safeInsets.trailing)

                case .immersive:
                    EmptyView()
                }
            }

            let stageRect: CGRect = {
                switch arrangement {
                case .immersive:
                    return CGRect(origin: .zero, size: size)
                case .sideBySide(let videoWidth, _):
                    return CGRect(
                        x: safeInsets.leading,
                        y: safeInsets.top + topBarHeight,
                        width: videoWidth,
                        height: max(120, safeSize.height - topBarHeight - actionBarHeight)
                    )
                case .stacked(let videoHeight, _):
                    return CGRect(
                        x: safeInsets.leading,
                        y: safeInsets.top + topBarHeight,
                        width: safeSize.width,
                        height: videoHeight
                    )
                }
            }()

            let immersiveControlsInsets = EdgeInsets(
                top: max(safeInsets.top, 8),
                leading: max(safeInsets.leading, 8),
                bottom: max(safeInsets.bottom, 8),
                trailing: max(safeInsets.trailing, 8)
            )

            videoStage(
                immersive: immersive,
                isWideOrDuo: isWideOrDuo,
                pipActive: pipActive,
                scOnVideo: scOnVideo,
                wide: stageRect.width >= (immersive ? 560 : 480),
                controlsSafeInsets: immersive ? immersiveControlsInsets : EdgeInsets()
            )
            .frame(width: stageRect.width, height: stageRect.height)
            .offset(x: stageRect.minX, y: stageRect.minY)
        }
        .frame(width: size.width, height: size.height, alignment: .topLeading)
    }

    private func openMenu(_ type: RoomMenuType) {
        menuHistory.removeAll()
        if lastImmersive {
            showControls = false
            hideControlsTask?.cancel()
            withAnimation(.spring(response: 0.28, dampingFraction: 0.88)) {
                activeMenu = type
            }
        } else {
            activeMenu = type
        }
    }

    private func navigateMenu(to next: RoomMenuType) {
        if let current = activeMenu {
            menuHistory.append(current)
        }
        activeMenu = next
    }

    private func popOrCloseMenu() {
        if let prev = menuHistory.popLast() {
            activeMenu = prev
        } else {
            closeMenu()
        }
    }

    private func closeMenu() {
        if portrait { showControls = true }
        menuHistory.removeAll()
        if lastImmersive {
            withAnimation(.spring(response: 0.26, dampingFraction: 0.9)) {
                activeMenu = nil
            }
        } else {
            activeMenu = nil
        }
        resetHideTimer()
    }

    @ViewBuilder
    private func fullscreenDrawerOverlay(menu: RoomMenuType, size: CGSize, safeInsets: EdgeInsets, phone: Bool) -> some View {
        let contentWidth = min(max(size.width * 0.40, 310), 360)
        let drawerWidth = min(contentWidth + safeInsets.trailing, size.width * 0.58)
        ZStack(alignment: portrait ? .bottom : .trailing) {
            Color.black.opacity(0.26)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .contentShape(Rectangle())
                .onTapGesture {
                    closeMenu()
                }
                .transition(.opacity)

            RoomMenuSheet(
                type: menu,
                session: session,
                isDrawer: true,
                portrait: portrait,
                onRotate: phone ? {
                    closeMenu()
                    directionOverride = portrait ? .landscape : .portrait
                    session.fullscreen = true
                } : nil,
                trailingSafeInset: safeInsets.trailing,
                bottomSafeInset: safeInsets.bottom,
                onBack: menuHistory.isEmpty ? nil : { popOrCloseMenu() },
                onNavigate: { next in navigateMenu(to: next) },
                onShare: { items in shareItems = items },
                onClose: { closeMenu() }
            )
            .padding(.top, portrait ? 4 : max(safeInsets.top, 4))
            .frame(width: portrait ? size.width : drawerWidth, height: portrait ? size.height * 0.66 : size.height)
            .background(.ultraThinMaterial)
            .background(Color.black.opacity(0.72))
            .environment(\.colorScheme, .dark)
            .overlay(alignment: portrait ? .top : .leading) {
                Rectangle()
                    .fill(Color.white.opacity(0.18))
                    .frame(width: portrait ? nil : 0.5, height: portrait ? 0.5 : nil)
            }
            .shadow(color: .black.opacity(0.35), radius: 18, x: portrait ? 0 : -6, y: portrait ? -6 : 0)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("room.fullscreenDrawer")
            .transition(.move(edge: portrait ? .bottom : .trailing))
        }
        .frame(width: size.width, height: size.height)
    }

    private func roomTopBar(immersive: Bool, isWideOrDuo: Bool) -> some View {
        HStack(spacing: 8) {
            Button {
                handleBack(currentlyImmersive: immersive, isWideOrDuo: isWideOrDuo)
            } label: {
                Image(systemName: "chevron.left")
                    .font(.body.weight(.semibold))
                    .frame(width: 36, height: 36)
                    .contentShape(Rectangle())
            }
            .accessibilityLabel("返回")
            .accessibilityIdentifier("room.backButton")
            Text(session.title)
                .font(.headline)
                .lineLimit(1)
                .accessibilityIdentifier("room.title")
                .onTapGesture { openMenu(.profile) }
            Spacer(minLength: 8)
            if session.listening {
                Image(systemName: "headphones")
                    .font(.subheadline)
                    .foregroundStyle(Color.accentColor)
            }
            if let deadline = session.timerDeadline {
                let mins = max(1, Int(ceil(deadline.timeIntervalSinceNow / 60)))
                Button("\(mins)分钟") { openMenu(.timer) }
                    .font(.caption.monospacedDigit())
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
                    .background(Color.accentColor.opacity(0.12), in: Capsule())
            }
            Button { openMenu(.more) } label: {
                Image(systemName: "ellipsis")
                    .font(.body.weight(.semibold))
                    .frame(width: 36, height: 36)
                    .contentShape(Rectangle())
            }
            .accessibilityLabel("更多")
        }
        .padding(.horizontal, 12)
        .frame(height: 48)
    }

    private func roomActionBar(wide: Bool) -> some View {
        VStack(spacing: 0) {
            Divider()
            HStack(spacing: 0) {
                if session.room != nil {
                    actionButton(
                        title: session.followed ? "取消关注" : "关注",
                        systemImage: session.followed ? "heart.fill" : "heart"
                    ) {
                        if session.followed { openMenu(.unfollow) }
                        else { session.toggleFollow() }
                    }
                }
                actionButton(title: "刷新", systemImage: "arrow.clockwise") {
                    session.refresh()
                }
                if let room = session.room, let url = FormattingHelpers.roomUrl(site: room.site, id: room.id) {
                    actionButton(title: "分享", systemImage: "square.and.arrow.up") {
                        shareItems = ["\(session.title)\n\(url.absoluteString)"]
                    }
                    if wide {
                        actionButton(title: "复制链接", systemImage: "doc.on.doc") {
                            UIPasteboard.general.string = url.absoluteString
                            session.app.notice("已复制直播间链接")
                        }
                    }
                }
                if wide && session.entry?.ticket != nil {
                    actionButton(title: "播放直链", systemImage: "link") {
                        openMenu(.copyStream)
                    }
                }
            }
            .frame(height: 48)
        }
        .background(Color(.systemBackground))
    }

    private func actionButton(title: String, systemImage: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 5) {
                Image(systemName: systemImage)
                    .font(.subheadline)
                Text(title)
                    .font(.subheadline)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .buttonStyle(.plain)
    }

    private func videoStage(
        immersive: Bool,
        isWideOrDuo: Bool,
        pipActive: Bool,
        scOnVideo: Bool,
        wide: Bool,
        controlsSafeInsets: EdgeInsets
    ) -> some View {
        GeometryReader { stageGeo in
            ZStack {
                Color.black

                VideoLayerView(
                    layer: session.player.engine.displayLayer,
                    scale: portrait && !pipActive ? session.app.settings.portraitScale : session.app.settings.videoScale,
                    aspect: session.player.videoAspect
                )

                DanmakuCanvasView(
                    controller: session.danmaku,
                    active: !pipActive && session.app.settings.danmakuEnabled &&
                        (!portrait || (showControls && session.app.settings.portraitMessages == .scroll))
                )
                .onChange(of: portrait && (!showControls || session.app.settings.portraitMessages != .scroll), initial: true) { _, hidden in
                    session.danmaku.setScrollingSuppressed(hidden)
                }
                .padding(.top, portrait ? controlsSafeInsets.top + 56 : 0)
                .padding(.bottom, portrait ? controlsSafeInsets.bottom + 56 : 0)

                if !pipActive {
                    // Gesture layer (excludes left edge so interactive swipe-back wins cleanly)
                    Color.clear
                        .contentShape(Rectangle())
                        .onTapGesture(count: 2) {
                            guard !locked else { return }
                            if session.app.settings.doubleTapPause {
                                session.togglePlayback()
                                showControls = true
                            } else {
                                toggleFullscreen(currentlyImmersive: immersive, isWideOrDuo: isWideOrDuo)
                            }
                            resetHideTimer()
                        }
                        .onTapGesture(count: 1) {
                            showControls.toggle()
                            resetHideTimer()
                        }
                        .gesture(
                            DragGesture(minimumDistance: 16)
                                .onChanged { value in
                                    guard !locked else { return }
                                    handleVerticalDrag(value: value, size: stageGeo.size)
                                }
                                .onEnded { _ in
                                    dragStartRatio = nil
                                }
                        )

                    // Diagnostics overlay (isolated subview so 1Hz diagnostics never re-render RoomPlayerView)
                    if session.showDiagnosticsOverlay && (!portrait || showControls) {
                        DiagnosticsOverlayView(
                            player: session.player,
                            showControls: showControls,
                            safeInsets: controlsSafeInsets
                        )
                    }

                    // Fullscreen 15s floating SuperChat cards (isolated subview so chat updates never re-render RoomPlayerView)
                    if !portrait && scOnVideo && !showControls && !locked {
                        FloatingSuperChatHost(danmaku: session.danmaku, safeInsets: controlsSafeInsets)
                    }

                    // Center status / gesture indicator
                    centerBadge

                    // Controls overlay (gradient extends edge-to-edge; interactive buttons stay inside safe area)
                    if showControls || session.player.phase == .failed {
                        if locked {
                            HStack {
                                Button {
                                    locked = false
                                    resetHideTimer()
                                } label: {
                                    Label("解锁", systemImage: "lock.open.fill")
                                        .font(.subheadline)
                                        .padding(.horizontal, 14)
                                        .padding(.vertical, 8)
                                        .background(.black.opacity(0.68), in: Capsule())
                                        .foregroundStyle(.white)
                                }
                                .padding(.leading, max(20, controlsSafeInsets.leading + 8))
                                Spacer()
                            }
                        } else if portrait {
                            PortraitRoomControls(
                                session: session, safeInsets: controlsSafeInsets, showSc: scOnVideo,
                                openMenu: openMenu,
                                onLandscape: {
                                    directionOverride = .landscape
                                    session.fullscreen = true
                                    showControls = true
                                    resetHideTimer()
                                },
                                exit: { exitImmersive(isWideOrDuo: isWideOrDuo) }
                            )
                        } else {
                            videoControlsOverlay(
                                immersive: immersive,
                                isWideOrDuo: isWideOrDuo,
                                wide: wide,
                                safeInsets: controlsSafeInsets
                            )
                        }
                    }
                }
            }
            .clipped()
        }
    }

    @ViewBuilder
    private var centerBadge: some View {
        let label = gestureHint.isEmpty ? session.statusMessage : gestureHint
        if !label.isEmpty {
            if session.player.phase == .failed && gestureHint.isEmpty {
                HStack(spacing: 8) {
                    Button {
                        session.togglePlayback()
                    } label: {
                        Text("\(label)　重试")
                            .font(.subheadline)
                            .foregroundStyle(.white)
                    }
                    Button {
                        openMenu(.info)
                    } label: {
                        Image(systemName: "info.circle")
                            .foregroundStyle(.white)
                    }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .background(.black.opacity(0.72), in: RoundedRectangle(cornerRadius: 12))
            } else {
                Text(label)
                    .font(.subheadline)
                    .foregroundStyle(.white)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)
                    .background(.black.opacity(0.72), in: RoundedRectangle(cornerRadius: 12))
                    .allowsHitTesting(false)
            }
        } else if session.player.phase == .preparing || session.player.phase == .buffering {
            ProgressView()
                .tint(.white)
                .scaleEffect(1.2)
                .allowsHitTesting(false)
        }
    }

    private func videoControlsOverlay(immersive: Bool, isWideOrDuo: Bool, wide: Bool, safeInsets: EdgeInsets) -> some View {
        ZStack {
            LinearGradient(
                stops: [
                    .init(color: .black.opacity(0.62), location: 0),
                    .init(color: .clear, location: 0.35),
                    .init(color: .clear, location: 0.65),
                    .init(color: .black.opacity(0.78), location: 1),
                ],
                startPoint: .top,
                endPoint: .bottom
            )
            .allowsHitTesting(false)

            VStack(spacing: 0) {
                HStack(spacing: 4) {
                    if immersive {
                        Button {
                            handleBack(currentlyImmersive: true, isWideOrDuo: isWideOrDuo)
                        } label: {
                            Image(systemName: "chevron.left")
                                .frame(width: 36, height: 36)
                                .contentShape(Rectangle())
                        }
                        .accessibilityLabel("返回")
                        .accessibilityIdentifier("room.immersiveBackButton")
                        Text(session.title)
                            .font(.subheadline.weight(.medium))
                            .lineLimit(1)
                        Spacer(minLength: 8)
                        if wide && session.isPlaying {
                            Button { performScreenshot() } label: {
                                Image(systemName: "camera")
                                    .frame(width: 36, height: 36)
                                    .contentShape(Rectangle())
                            }
                        }
                        Button { openMenu(.favorites) } label: {
                            Image(systemName: "heart")
                                .frame(width: 36, height: 36)
                                .contentShape(Rectangle())
                        }
                    } else {
                        if let started = session.liveStartedAt, !wide {
                            LiveDurationBadge(startedAt: started)
                                .padding(.leading, 8)
                        }
                        Spacer()
                    }
                    Button {
                        locked = true
                        showControls = false
                    } label: {
                        Image(systemName: "lock")
                            .frame(width: 36, height: 36)
                            .contentShape(Rectangle())
                    }
                    if session.player.pipManager.isSupported && session.isPlaying {
                        Button {
                            session.player.pipManager.start()
                        } label: {
                            Image(systemName: "pip.enter")
                                .frame(width: 36, height: 36)
                                .contentShape(Rectangle())
                        }
                    }
                    if immersive {
                        Button { openMenu(.more) } label: {
                            Image(systemName: "ellipsis")
                                .frame(width: 36, height: 36)
                                .contentShape(Rectangle())
                        }
                        .accessibilityIdentifier("room.moreButton")
                    }
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 4)

                Spacer()

                HStack(spacing: 6) {
                    Button {
                        session.togglePlayback()
                        resetHideTimer()
                    } label: {
                        Image(systemName: session.player.phase == .paused ? "play.fill" : (session.player.phase == .failed ? "arrow.clockwise" : "pause.fill"))
                            .font(.body.weight(.semibold))
                            .frame(width: 36, height: 36)
                            .contentShape(Rectangle())
                    }

                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            if immersive {
                                Button {
                                    session.refresh()
                                    resetHideTimer()
                                } label: {
                                    Image(systemName: "arrow.clockwise")
                                        .frame(width: 32, height: 32)
                                        .contentShape(Rectangle())
                                }
                            }
                            Button {
                                session.toggleDanmaku()
                                resetHideTimer()
                            } label: {
                                Image(systemName: session.app.settings.danmakuEnabled ? "captions.bubble.fill" : "captions.bubble")
                                    .frame(width: 32, height: 32)
                                    .contentShape(Rectangle())
                            }
                            Button { openMenu(.danmaku) } label: {
                                Image(systemName: "slider.horizontal.3")
                                    .frame(width: 32, height: 32)
                                    .contentShape(Rectangle())
                            }
                            .accessibilityIdentifier("room.danmakuSettingsButton")
                            if (wide || immersive), let started = session.liveStartedAt {
                                LiveDurationBadge(startedAt: started)
                            }
                            if let entry = session.entry, entry.ticket != nil {
                                let qLabel = entry.qualities.indices.contains(session.qualityIndex)
                                    ? entry.qualities[session.qualityIndex].label
                                    : "画质"
                                Button(qLabel) { openMenu(.quality) }
                                    .font(.caption.weight(.semibold))
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 5)
                                    .background(.white.opacity(0.2), in: Capsule())
                                    .accessibilityIdentifier("room.qualityButton")

                                Button("线路 \(session.sourceIndex + 1)") { openMenu(.source) }
                                    .font(.caption.weight(.semibold))
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 5)
                                    .background(.white.opacity(0.2), in: Capsule())
                                    .accessibilityIdentifier("room.sourceButton")
                            }
                        }
                    }

                    Button {
                        toggleFullscreen(currentlyImmersive: immersive, isWideOrDuo: isWideOrDuo)
                    } label: {
                        Image(systemName: immersive ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right")
                            .font(.subheadline.weight(.semibold))
                            .frame(width: 36, height: 36)
                            .contentShape(Rectangle())
                    }
                    .accessibilityLabel(immersive ? "退出全屏" : "全屏")
                    .accessibilityIdentifier("room.fullscreenButton")
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 4)
            }
            .padding(.top, safeInsets.top)
            .padding(.bottom, safeInsets.bottom)
            .padding(.leading, safeInsets.leading)
            .padding(.trailing, safeInsets.trailing)
            .foregroundStyle(.white)
        }
    }

    private func exitImmersive(isWideOrDuo: Bool) {
        let defaultPortrait = session.app.settings.defaultWatchMode == .portrait
        if defaultPortrait && !isWideOrDuo && session.fullscreen {
            if directionOverride == .landscape {
                directionOverride = .portrait
                OrientationController.shared.exitFullscreen(isWideOrDuo: isWideOrDuo)
                showControls = true
                resetHideTimer()
                return
            }
            session.app.closeRoom(session)
            return
        }
        session.fullscreen = false
        directionOverride = nil
        session.landscapePanel = false
        OrientationController.shared.exitFullscreen(isWideOrDuo: isWideOrDuo)
        showControls = true
        resetHideTimer()
    }

    private func handleBack(currentlyImmersive: Bool, isWideOrDuo: Bool) {
        if locked {
            locked = false
            showControls = true
            resetHideTimer()
        } else if currentlyImmersive {
            exitImmersive(isWideOrDuo: isWideOrDuo)
        } else {
            session.app.closeRoom(session)
        }
    }

    private func toggleFullscreen(currentlyImmersive: Bool, isWideOrDuo: Bool) {
        if currentlyImmersive {
            exitImmersive(isWideOrDuo: isWideOrDuo)
        } else {
            session.landscapePanel = false
            session.fullscreen = true
            showControls = true
            resetHideTimer()
        }
    }

    private func resetHideTimer() {
        hideControlsTask?.cancel()
        guard !portrait && showControls && activeMenu == nil && session.isPlaying else { return }
        hideControlsTask = Task {
            try? await Task.sleep(nanoseconds: 5_000_000_000)
            guard !Task.isCancelled else { return }
            showControls = false
        }
    }

    private func performScreenshot() {
        Task {
            let result = await session.captureScreenshot()
            if !result.savedToPhotos, let image = result.image {
                shareItems = [image]
            }
        }
    }

    private func handleVerticalDrag(value: DragGesture.Value, size: CGSize) {
        guard value.startLocation.x > EdgeSwipeBackPolicy.edgeWidth else { return }
        guard abs(value.translation.height) > abs(value.translation.width) * 1.2 else { return }
        if dragStartRatio == nil {
            dragIsBrightness = value.startLocation.x < size.width * 0.5
            if dragIsBrightness {
                dragStartRatio = currentScreenBrightness()
            } else {
                dragStartRatio = CGFloat(volumeBridge.volume)
            }
        }
        guard let start = dragStartRatio else { return }
        let delta = -value.translation.height / max(size.height, 1)
        let next = min(max(start + delta, dragIsBrightness ? 0.02 : 0.0), 1.0)
        if dragIsBrightness {
            setScreenBrightness(next)
            showGesture("亮度 \(Int((next * 100).rounded()))%")
        } else {
            volumeBridge.setVolume(Float(next))
            showGesture("音量 \(Int((next * 100).rounded()))%")
        }
    }

    private func showGesture(_ text: String) {
        gestureHint = text
        gestureClearTask?.cancel()
        gestureClearTask = Task {
            try? await Task.sleep(nanoseconds: 900_000_000)
            guard !Task.isCancelled else { return }
            gestureHint = ""
        }
    }

    private func currentScreenBrightness() -> CGFloat {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        return scene?.screen.brightness ?? 0.5
    }

    private func setScreenBrightness(_ value: CGFloat) {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        scene?.screen.brightness = value
    }
}

private struct LiveDurationBadge: View {
    let startedAt: Int64
    @State private var now: Int64 = Int64(Date().timeIntervalSince1970)

    var body: some View {
        let elapsed = now - startedAt
        if elapsed >= 0 {
            Text("已开播 \(FormattingHelpers.elapsedClock(seconds: elapsed))")
                .font(.caption2.monospacedDigit())
                .lineLimit(1)
                .task {
                    while !Task.isCancelled {
                        try? await Task.sleep(nanoseconds: 1_000_000_000)
                        now = Int64(Date().timeIntervalSince1970)
                    }
                }
        }
    }
}

private struct DiagnosticsOverlayView: View {
    let player: LivePlayerController
    let showControls: Bool
    let safeInsets: EdgeInsets

    var body: some View {
        VStack {
            HStack {
                Text(player.diagnostics.overlayText(
                    attempt: player.attempt,
                    audioOnly: player.isAudioOnly,
                    recovery: player.recoveryStats
                ))
                .font(.system(size: 10, design: .monospaced))
                .foregroundStyle(.white)
                .padding(.horizontal, 8)
                .padding(.vertical, 5)
                .background(.black.opacity(0.68), in: RoundedRectangle(cornerRadius: 6))
                Spacer()
            }
            Spacer()
        }
        .padding(.leading, safeInsets.leading + 10)
        .padding(.top, safeInsets.top + (showControls ? 54 : 10))
        .allowsHitTesting(false)
    }
}

private struct PortraitRoomControls: View {
    private let controlSize: CGFloat = 38
    let session: RoomSession
    let safeInsets: EdgeInsets
    let showSc: Bool
    let openMenu: (RoomMenuType) -> Void
    let onLandscape: () -> Void
    let exit: () -> Void
    @State private var previousMode: PortraitMessages = .chat

    private var settings: AppSettings { session.app.settings }
    private var messagesVisible: Bool {
        settings.portraitMessages == .chat || (settings.portraitMessages == .scroll && settings.danmakuEnabled)
    }

    var body: some View {
        GeometryReader { geo in
            let height = min(geo.size.height * 0.25, CGFloat(settings.chatAppearance.size + 16) * 6)
            let chat = settings.portraitMessages == .chat && !session.danmaku.normalMessages.isEmpty
            ZStack {
                if showSc {
                    FloatingSuperChatHost(danmaku: session.danmaku, safeInsets: EdgeInsets(
                        top: safeInsets.top, leading: safeInsets.leading,
                        bottom: safeInsets.bottom + 56 + (chat ? height : 0), trailing: safeInsets.trailing
                    ))
                }
                VStack(alignment: .leading, spacing: 8) {
                    header
                    Spacer(minLength: 0)
                    if chat {
                        ChatListPanel(
                            messages: session.danmaku.normalMessages, pinned: [], statusText: nil,
                            appearance: settings.chatAppearance, enabled: true, floating: true
                        )
                        .frame(width: geo.size.width * 0.75, height: height)
                        .mask(LinearGradient(colors: [.clear, .black, .black], startPoint: .top,
                                             endPoint: UnitPoint(x: 0.5, y: 0.26)))
                        .onTapGesture { openMenu(.chat) }
                    }
                    toolbar
                }
                .padding(safeInsets)
                .padding(.horizontal, 6)
                .padding(.vertical, 4)
            }
        }
        .foregroundStyle(.white)
        .buttonStyle(.plain)
    }

    private var header: some View {
        let room = session.room
        return HStack(spacing: 6) {
            HStack(spacing: 6) {
                Button { openMenu(.profile) } label: {
                    HStack(spacing: 6) {
                        AvatarImageView(urlString: room?.avatar ?? "", fallbackAsset: "Logo", size: 30)
                        Text(room?.displayName ?? session.title).font(.footnote.bold()).lineLimit(1)
                    }
                    .frame(minHeight: controlSize).contentShape(Rectangle())
                }
                if room != nil {
                    Button {
                        if session.followed { openMenu(.unfollow) } else { session.toggleFollow() }
                    } label: {
                        Text(session.followed ? "已关注" : "＋关注")
                            .font(.caption.bold()).fixedSize()
                            .padding(.horizontal, 8).padding(.vertical, 5)
                            .background(session.followed ? Color.white.opacity(0.16) : Color.accentColor, in: Capsule())
                            .frame(minHeight: controlSize).contentShape(Rectangle())
                    }
                }
            }
            .padding(.horizontal, 4).background(.black.opacity(0.43), in: Capsule())
            Spacer(minLength: 0)
            if let online = room?.online, online > 0 {
                Text(FormattingHelpers.audienceLabel(online)).font(.caption.bold()).fixedSize()
                    .padding(.horizontal, 8).padding(.vertical, 7).background(.black.opacity(0.43), in: Capsule())
            }
            icon("xmark", "退出全屏", exit)
                .accessibilityIdentifier("room.immersiveBackButton")
        }
    }

    private var toolbar: some View {
        HStack(spacing: 3) {
            Button { openMenu(.chat) } label: {
                HStack {
                    Text("聊天消息").lineLimit(1)
                    Spacer(minLength: 0)
                    Image(systemName: "chevron.up").font(.caption)
                }
                .font(.footnote).padding(.horizontal, 10)
                .frame(maxWidth: .infinity, minHeight: controlSize)
                .background(.black.opacity(0.43), in: Capsule())
                .frame(minHeight: 44).contentShape(Rectangle())
            }
            .accessibilityIdentifier("room.portraitChatButton")
            icon(session.isPlaying ? "pause.fill" : "play.fill", session.isPlaying ? "暂停" : "继续", session.togglePlayback)
            icon(messagesVisible ? "captions.bubble.fill" : "captions.bubble", messagesVisible ? "关闭消息" : "开启消息") {
                if messagesVisible {
                    previousMode = settings.portraitMessages
                    settings.portraitMessages = .off
                } else {
                    if settings.portraitMessages == .off { settings.portraitMessages = previousMode }
                    if settings.portraitMessages == .scroll && !settings.danmakuEnabled { session.toggleDanmaku() }
                }
            }
            icon("heart", "关注列表") { openMenu(.favorites) }
            icon("rectangle.expand.vertical", "横屏全屏", onLandscape)
            if let entry = session.entry, entry.ticket != nil {
                let label = entry.qualities.indices.contains(session.qualityIndex) ? entry.qualities[session.qualityIndex].label : "画质"
                Button { openMenu(.quality) } label: {
                    Text(label).font(.caption.bold()).lineLimit(1).padding(.horizontal, 8)
                        .frame(maxWidth: 66, minHeight: controlSize)
                        .background(.black.opacity(0.43), in: Capsule())
                        .frame(minHeight: 44).contentShape(Rectangle())
                }
                .accessibilityIdentifier("room.qualityButton")
            }
            icon("ellipsis", "更多") { openMenu(.more) }
        }
    }

    private func icon(_ name: String, _ label: String, _ action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: name).font(.subheadline).frame(width: controlSize, height: controlSize)
                .background(.black.opacity(0.43), in: Circle())
                .frame(width: 44, height: 44).contentShape(Rectangle())
        }
        .accessibilityLabel(label)
    }
}

private struct FloatingSuperChatHost: View {
    let danmaku: DanmakuOverlayController
    let safeInsets: EdgeInsets

    var body: some View {
        FloatingSuperChatOverlay(activeSuperChats: danmaku.activeSuperChats, safeInsets: safeInsets)
    }
}

private struct FloatingSuperChatOverlay: View {
    let activeSuperChats: [ChatLine]
    let safeInsets: EdgeInsets
    @State private var tick = Int64(CACurrentMediaTime() * 1000)

    var body: some View {
        let nowSec = Int64(Date().timeIntervalSince1970)
        let active = activeSuperChats.filter { line in
            guard let sc = line.superChat else { return false }
            return (sc.endTime ?? 0) > nowSec && line.receivedAtUptimeMs + 15_000 > tick
        }.prefix(2)

        if !active.isEmpty {
            VStack {
                Spacer()
                HStack {
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(Array(active)) { line in
                            SuperChatCardView(line: line)
                        }
                    }
                    .frame(maxWidth: 280)
                    Spacer()
                }
                .padding(.leading, safeInsets.leading + 16)
                .padding(.bottom, safeInsets.bottom + 16)
                .padding(.trailing, safeInsets.trailing + 16)
            }
            .task {
                while !Task.isCancelled {
                    try? await Task.sleep(nanoseconds: 1_000_000_000)
                    tick = Int64(CACurrentMediaTime() * 1000)
                }
            }
        }
    }
}
