import SwiftUI

/// Represents an active hardware folding division/hinge region reported by iOS 27.1+ (iPhone Duo).
public struct FoldDivision: Equatable, Sendable {
    public let axis: Axis
    public let rect: CGRect
    public let margins: EdgeInsets

    public init(axis: Axis, rect: CGRect, margins: EdgeInsets = .init()) {
        self.axis = axis
        self.rect = rect
        self.margins = margins
    }

    public var isVertical: Bool { axis == .vertical }

    /// Leading/top coordinate of the divider in container space.
    public var start: CGFloat { isVertical ? rect.minX : rect.minY }
    /// Trailing/bottom coordinate of the divider in container space.
    public var end: CGFloat { isVertical ? rect.maxX : rect.maxY }
    public var thickness: CGFloat { max(0, end - start) }
}

public struct AdaptiveLayoutContext: Equatable, Sendable {
    public let containerSize: CGSize
    public let horizontalSizeClass: UserInterfaceSizeClass?
    public let verticalSizeClass: UserInterfaceSizeClass?
    public let division: FoldDivision?

    public init(
        containerSize: CGSize,
        horizontalSizeClass: UserInterfaceSizeClass?,
        verticalSizeClass: UserInterfaceSizeClass?,
        division: FoldDivision? = nil
    ) {
        self.containerSize = containerSize
        self.horizontalSizeClass = horizontalSizeClass
        self.verticalSizeClass = verticalSizeClass
        self.division = division
    }

    public var isLandscape: Bool { containerSize.width > containerSize.height }
    public var isWide: Bool { containerSize.width >= 700 || horizontalSizeClass == .regular }
}

public enum NavigationChrome: Equatable, Sendable {
    case bottomTabBar
    case sidebarAdaptable
}

public enum PlayerPaneArrangement: Equatable, Sendable {
    /// Video fills the entire screen; chat panel hidden (e.g. phone landscape or fullscreen toggle).
    case immersive
    /// Video on top, chat/tabs panel underneath (e.g. phone portrait, iPhone Duo folded outer display).
    case stacked(videoHeight: CGFloat, gap: CGFloat)
    /// Video on leading side, chat/tabs panel on trailing side (e.g. iPad landscape, iPhone Duo unfolded inner display / book pose).
    case sideBySide(videoWidth: CGFloat, gap: CGFloat)
}

public enum AdaptiveLayoutCalculator {
    /// Pure, deterministic layout calculation — tested directly across iPhone, iPad, and iPhone Duo states.
    public static func navigationChrome(for context: AdaptiveLayoutContext) -> NavigationChrome {
        if context.horizontalSizeClass == .regular && context.containerSize.width >= 680 {
            return .sidebarAdaptable
        }
        return .bottomTabBar
    }

    public static func useSplitMine(for context: AdaptiveLayoutContext) -> Bool {
        if let div = context.division, div.isVertical,
           div.start >= 260, context.containerSize.width - div.end >= 320 {
            return true
        }
        return context.containerSize.width >= 760
    }

    public static func roomGridColumns(availableWidth: CGFloat) -> Int {
        if availableWidth < 280 { return 1 }
        return max(2, Int(availableWidth / 200))
    }

    public static func categoryGridColumns(availableWidth: CGFloat) -> Int {
        max(3, Int(availableWidth / 84))
    }

    public static func listGridColumns(availableWidth: CGFloat) -> Int {
        if availableWidth >= 700 { return 2 }
        return 1
    }

    public static func validDivision(for context: AdaptiveLayoutContext, minPaneSize: CGFloat = 140) -> FoldDivision? {
        guard let div = context.division else { return nil }
        let total = div.isVertical ? context.containerSize.width : context.containerSize.height
        let before = div.start
        let after = total - div.end
        guard before >= minPaneSize, after >= minPaneSize else { return nil }
        return div
    }

    public static func playerArrangement(
        context: AdaptiveLayoutContext,
        fullscreenRequested: Bool,
        landscapePanelRequested: Bool,
        pipActive: Bool
    ) -> PlayerPaneArrangement {
        if pipActive { return .immersive }
        let w = context.containerSize.width
        let h = context.containerSize.height
        guard w > 0, h > 0 else { return .immersive }

        // If an active hardware fold division exists (iPhone Duo book / tabletop pose), always split around it.
        if let hinge = validDivision(for: context, minPaneSize: 160) {
            if hinge.isVertical {
                return .sideBySide(videoWidth: hinge.start, gap: max(1, hinge.thickness))
            } else {
                return .stacked(videoHeight: hinge.start, gap: max(1, hinge.thickness))
            }
        }

        let tabletOrUnfolded = w >= 720 && h >= 480 && w > h
        let phoneLandscape = w > h && !tabletOrUnfolded

        if fullscreenRequested || (phoneLandscape && !landscapePanelRequested) {
            return .immersive
        }

        if tabletOrUnfolded || (phoneLandscape && landscapePanelRequested) {
            let panelWidth = min(w * 0.5, min(max(w * 0.34, 300), 420))
            return .sideBySide(videoWidth: max(160, w - panelWidth), gap: 1)
        }

        let videoHeight = min(w * 9.0 / 16.0, h * 0.46)
        return .stacked(videoHeight: max(120, videoHeight), gap: 1)
    }

    public static func splitDirectoryRects(
        for context: AdaptiveLayoutContext
    ) -> (primary: CGRect, secondary: CGRect, divider: CGRect, axis: Axis)? {
        guard let hinge = validDivision(for: context, minPaneSize: 180) else { return nil }
        let w = context.containerSize.width
        let h = context.containerSize.height
        let gap = max(1, hinge.thickness)
        if hinge.isVertical {
            let primary = CGRect(x: 0, y: 0, width: hinge.start, height: h)
            let divider = CGRect(x: hinge.start, y: 0, width: gap, height: h)
            let secondary = CGRect(x: hinge.start + gap, y: 0, width: max(0, w - hinge.start - gap), height: h)
            return (primary, secondary, divider, .vertical)
        } else {
            let primary = CGRect(x: 0, y: 0, width: w, height: hinge.start)
            let divider = CGRect(x: 0, y: hinge.start, width: w, height: gap)
            let secondary = CGRect(x: 0, y: hinge.start + gap, width: w, height: max(0, h - hinge.start - gap))
            return (primary, secondary, divider, .horizontal)
        }
    }
}

private struct AdaptiveContextKey: EnvironmentKey {
    static let defaultValue = AdaptiveLayoutContext(
        containerSize: .zero,
        horizontalSizeClass: nil,
        verticalSizeClass: nil,
        division: nil
    )
}

public extension EnvironmentValues {
    var adaptiveContext: AdaptiveLayoutContext {
        get { self[AdaptiveContextKey.self] }
        set { self[AdaptiveContextKey.self] = newValue }
    }
}

/// Reads the live division region on iOS 27.1+ (iPhone Duo) safely via GeometryProxy.
/// Guarded by an explicit `SIMPLE_LIVE_IOS_27_1_SDK` flag so Xcode 26 / Swift 6.2 without the iOS 27.1 SDK still builds cleanly.
public func currentDivisionRegion(from proxy: GeometryProxy) -> FoldDivision? {
    #if SIMPLE_LIVE_IOS_27_1_SDK
    if #available(iOS 27.1, *) {
        let regions = proxy.reservedRegions(kind: .division)
        guard let region = regions.first(where: { $0.isActive }) else { return nil }
        let rect = region.frame
        let axis: Axis = rect.height >= rect.width ? .vertical : .horizontal
        return FoldDivision(axis: axis, rect: rect, margins: region.margins)
    }
    #endif
    return nil
}

public extension View {
    @ViewBuilder
    func duoTabBarCompression() -> some View {
        #if SIMPLE_LIVE_IOS_27_1_SDK
        if #available(iOS 27.1, *) {
            self.toolbarVerticalCompressionBehavior(.prefersTabBar)
        } else {
            self
        }
        #else
        self
        #endif
    }

    @ViewBuilder
    func adaptiveSidebarTabStyle() -> some View {
        if #available(iOS 18.0, *) {
            self.tabViewStyle(.sidebarAdaptable)
        } else {
            self
        }
    }
}

/// Helper container that adopts SwiftUI 27.1 `ArrangementView` when available on iPhone Duo.
public struct AdaptiveSplitContainer<Primary: View, Secondary: View>: View {
    private let axis: Axis?
    private let primaryRatio: CGFloat
    private let gap: CGFloat
    private let primary: Primary
    private let secondary: Secondary

    public init(
        axis: Axis?,
        primaryRatio: CGFloat = 0.5,
        gap: CGFloat = 1,
        @ViewBuilder primary: () -> Primary,
        @ViewBuilder secondary: () -> Secondary
    ) {
        self.axis = axis
        self.primaryRatio = primaryRatio
        self.gap = gap
        self.primary = primary()
        self.secondary = secondary()
    }

    public var body: some View {
        #if SIMPLE_LIVE_IOS_27_1_SDK
        if #available(iOS 27.1, *) {
            ArrangementView {
                primary
            } secondary: {
                secondary
            }
            .arrangementViewStyle(.split)
        } else {
            legacyBody
        }
        #else
        legacyBody
        #endif
    }

    @ViewBuilder
    private var legacyBody: some View {
        if axis == .vertical {
            HStack(spacing: 0) {
                primary
                Divider()
                    .frame(width: gap)
                secondary
            }
        } else {
            VStack(spacing: 0) {
                primary
                Divider()
                    .frame(height: gap)
                secondary
            }
        }
    }
}
