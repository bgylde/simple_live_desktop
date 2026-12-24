import SwiftUI
import UIKit

@MainActor
@Observable
public final class AppContainer {
    public let settings: AppSettings
    public let library: LibraryActor
    public let diagnostics: PlaybackDiagnosticsLog
    public let updates: UpdateChecker
    public let accounts = AccountStore.shared
    public let webDavAutoSync: WebDavAutoSync

    public var session: RoomSession?
    public var toastMessage: String?
    public var selectedTab: HomePageId
    public var showDisclaimer: Bool
    public var followRevision: Int = 0

    public init() {
        let settings = AppSettings()
        let library = LibraryActor()
        self.settings = settings
        self.library = library
        self.diagnostics = PlaybackDiagnosticsLog(settings: settings)
        self.updates = UpdateChecker(settings: settings)
        self.selectedTab = HomePageId(rawValue: settings.homeOrder.first ?? "recommend") ?? .recommend
        self.showDisclaimer = !settings.disclaimerRead

        let autoSync = WebDavAutoSync(settings: settings, library: library)
        self.webDavAutoSync = autoSync
        autoSync.onSynced = { [weak self] _, localChanged in
            if localChanged {
                self?.markFollowChanged()
            }
        }

        Task {
            await library.setMutationHandler {
                Task { @MainActor in
                    autoSync.scheduleAfterChange()
                }
            }
        }

        accounts.initialize()
        updates.checkIfEnabled()
        autoSync.syncOnStart()
    }

    public func notice(_ message: String) {
        toastMessage = message
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: 2_200_000_000)
            if self.toastMessage == message {
                self.toastMessage = nil
            }
        }
    }

    public func openRoom(_ room: RoomInfo) {
        session?.close()
        let next = RoomSession(app: self, room: room, demoFilename: nil)
        session = next
        next.start()
    }

    public func openDemo(_ filename: String) {
        #if SIMPLE_LIVE_DEBUG_DEMO
        session?.close()
        let next = RoomSession(app: self, room: nil, demoFilename: filename)
        session = next
        next.start()
        #endif
    }

    public func closeRoom(_ current: RoomSession) {
        if session === current {
            session = nil
            current.close()
            OrientationController.shared.leaveRoom()
        }
    }

    public func markFollowChanged() {
        followRevision += 1
    }
}

public final class SimpleLiveAppDelegate: NSObject, UIApplicationDelegate {
    public func application(
        _ application: UIApplication,
        supportedInterfaceOrientationsFor window: UIWindow?
    ) -> UIInterfaceOrientationMask {
        OrientationController.shared.supportedMask
    }
}

@main
struct SimpleLiveApp: App {
    @UIApplicationDelegateAdaptor(SimpleLiveAppDelegate.self) private var appDelegate
    @State private var container = AppContainer()
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            AdaptiveRootWrapper(container: container)
                .tint(container.settings.accentColor)
            .preferredColorScheme(container.settings.themeMode.colorScheme)
            .onChange(of: scenePhase) { _, newPhase in
                switch newPhase {
                case .background:
                    container.session?.handleBackground()
                case .active:
                    container.session?.handleForeground()
                default:
                    break
                }
            }
            .overlay(alignment: .bottom) {
                if let toast = container.toastMessage {
                    Text(toast)
                        .font(.subheadline)
                        .foregroundStyle(.white)
                        .multilineTextAlignment(.center)
                        .padding(.horizontal, 18)
                        .padding(.vertical, 10)
                        .frame(maxWidth: 420)
                        .background(.black.opacity(0.84), in: Capsule())
                        .shadow(color: .black.opacity(0.18), radius: 8, y: 3)
                        .padding(.horizontal, 20)
                        .padding(.bottom, 76)
                        .transition(.opacity.combined(with: .move(edge: .bottom)))
                        .animation(.easeInOut(duration: 0.2), value: container.toastMessage)
                        .allowsHitTesting(false)
                }
            }
            .alert(
                "发现新版本 \(container.updates.state.availableVersion ?? "")",
                isPresented: Binding(
                    get: { container.updates.presentAvailableAlert },
                    set: { container.updates.presentAvailableAlert = $0 }
                )
            ) {
                if let page = container.updates.state.releasePage {
                    Button("前往下载") { UIApplication.shared.open(page) }
                }
                Button("稍后再说", role: .cancel) {}
            } message: {
                Text(container.updates.state.notes ?? "可前往 GitHub Releases 查看更新详情。")
            }
        }
    }
}

private struct AdaptiveRootWrapper: View {
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @Bindable var container: AppContainer
    @State private var roomSwipeOffset: CGFloat = 0
    @State private var measuredSize: CGSize = AdaptiveRootWrapper.initialWindowSize()
    @State private var measuredSafeInsets: EdgeInsets = AdaptiveRootWrapper.initialSafeInsets()
    @State private var measuredDivision: FoldDivision? = nil

    private static func activeWindow() -> UIWindow? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        return scenes.flatMap(\.windows).first(where: \.isKeyWindow)
            ?? scenes.flatMap(\.windows).first
    }

    private static func initialWindowSize() -> CGSize {
        if let bounds = activeWindow()?.bounds.size, bounds.width > 0, bounds.height > 0 {
            return bounds
        }
        return CGSize(width: 393, height: 852)
    }

    private static func initialSafeInsets() -> EdgeInsets {
        guard let insets = activeWindow()?.safeAreaInsets else { return .init() }
        return EdgeInsets(
            top: insets.top,
            leading: insets.left,
            bottom: insets.bottom,
            trailing: insets.right
        )
    }

    var body: some View {
        let context = AdaptiveLayoutContext(
            containerSize: measuredSize,
            horizontalSizeClass: horizontalSizeClass,
            verticalSizeClass: verticalSizeClass,
            division: measuredDivision
        )
        let swipeProgress = min(max(roomSwipeOffset / max(measuredSize.width, 1), 0), 1)
        ZStack {
            RootTabView(app: container)
                .opacity((container.session == nil || roomSwipeOffset > 0) ? 1 : 0)
                .allowsHitTesting(container.session == nil)

            if container.session != nil && roomSwipeOffset > 0 {
                Color.black.opacity(0.32 * (1.0 - swipeProgress))
                    .ignoresSafeArea()
                    .allowsHitTesting(false)
                    .zIndex(5)
            }

            if let session = container.session {
                RoomPlayerView(
                    session: session,
                    safeAreaInsets: measuredSafeInsets,
                    onSwipeOffsetChanged: { offset in
                        roomSwipeOffset = max(0, offset)
                    }
                )
                .id(ObjectIdentifier(session))
                .offset(x: roomSwipeOffset)
                .shadow(color: roomSwipeOffset > 0 ? .black.opacity(0.28) : .clear, radius: 14, x: -4, y: 0)
                .transition(.opacity)
                .zIndex(10)
            }
        }
        .background(
            GeometryReader { proxy in
                Color.clear
                    .onAppear {
                        measuredSize = proxy.size
                        measuredSafeInsets = proxy.safeAreaInsets
                        measuredDivision = currentDivisionRegion(from: proxy)
                    }
                    .onChange(of: proxy.size) { _, newSize in
                        measuredSize = newSize
                        measuredDivision = currentDivisionRegion(from: proxy)
                    }
                    .onChange(of: proxy.safeAreaInsets) { _, newInsets in
                        measuredSafeInsets = newInsets
                        measuredDivision = currentDivisionRegion(from: proxy)
                    }
            }
        )
        .onChange(of: container.session?.room?.roomKey) { _, _ in
            roomSwipeOffset = 0
        }
        .onChange(of: container.session == nil) { _, isNil in
            if isNil {
                roomSwipeOffset = 0
            }
        }
        .environment(\.adaptiveContext, context)
        .sheet(isPresented: $container.showDisclaimer) {
            DisclaimerSheet {
                container.settings.disclaimerRead = true
                container.showDisclaimer = false
            }
            .interactiveDismissDisabled()
        }
    }
}
