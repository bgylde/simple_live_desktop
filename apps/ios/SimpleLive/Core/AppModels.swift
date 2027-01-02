import Foundation
import SwiftUI

public struct PlatformInfo: Identifiable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let shortName: String
    public let assetName: String

    public static let all: [PlatformInfo] = [
        PlatformInfo(id: "bilibili", name: "哔哩哔哩", shortName: "B站", assetName: "bilibili"),
        PlatformInfo(id: "douyu", name: "斗鱼", shortName: "斗鱼", assetName: "douyu"),
        PlatformInfo(id: "huya", name: "虎牙", shortName: "虎牙", assetName: "huya"),
        PlatformInfo(id: "douyin", name: "抖音", shortName: "抖音", assetName: "douyin"),
    ]

    public static let byId: [String: PlatformInfo] = Dictionary(uniqueKeysWithValues: all.map { ($0.id, $0) })
    public static let defaultOrder: [String] = all.map(\.id)

    public static func info(for id: String) -> PlatformInfo? {
        byId[id]
    }
}

public enum HomePageId: String, CaseIterable, Identifiable, Sendable {
    case recommend
    case follow
    case category
    case user

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .recommend: return "首页"
        case .follow: return "关注"
        case .category: return "分类"
        case .user: return "我的"
        }
    }

    public var systemImage: String {
        switch self {
        case .recommend: return "house"
        case .follow: return "heart"
        case .category: return "square.grid.2x2"
        case .user: return "person"
        }
    }

    public var selectedSystemImage: String {
        switch self {
        case .recommend: return "house.fill"
        case .follow: return "heart.fill"
        case .category: return "square.grid.2x2.fill"
        case .user: return "person.fill"
        }
    }

    public static let defaultOrder: [String] = allCases.map(\.rawValue)
}

public enum FullscreenDirection: String, CaseIterable, Sendable {
    case auto, portrait, landscape

    public var label: String {
        switch self {
        case .auto: "自动（跟随视频）"
        case .portrait: "始终竖屏"
        case .landscape: "始终横屏"
        }
    }

    public func resolved(aspect: CGFloat?) -> Self {
        guard self == .auto, let aspect, aspect.isFinite, aspect > 0, aspect != 1 else { return self }
        return aspect < 1 ? .portrait : .landscape
    }
}

public enum DefaultWatchMode: String, CaseIterable, Sendable {
    case standard, portrait

    public var label: String {
        switch self {
        case .standard: "标准分栏"
        case .portrait: "竖屏全屏"
        }
    }
}

public enum AutoSwitchInterval: Int, CaseIterable, Sendable {
    case off = 0, m5 = 5, m10 = 10, m15 = 15, m30 = 30

    public var label: String {
        self == .off ? "关闭" : "\(rawValue) 分钟"
    }
}

public enum PortraitMessages: String, CaseIterable, Sendable {
    case chat, scroll, off

    public var label: String {
        switch self {
        case .chat: "聊天列表"
        case .scroll: "滚动弹幕"
        case .off: "关闭"
        }
    }
}

public enum VideoScale: String, CaseIterable, Identifiable, Sendable {
    case fit
    case stretch
    case fill
    case wide
    case classic

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .fit: return "适应"
        case .stretch: return "拉伸"
        case .fill: return "铺满"
        case .wide: return "16:9"
        case .classic: return "4:3"
        }
    }

    public var index: Int {
        Self.allCases.firstIndex(of: self) ?? 0
    }

    public static func from(index: Int) -> VideoScale {
        allCases.indices.contains(index) ? allCases[index] : .fit
    }
}

public enum StartingQuality: String, CaseIterable, Identifiable, Sendable {
    case low
    case medium
    case high

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .low: return "最低"
        case .medium: return "中等"
        case .high: return "最高"
        }
    }

    public var index: Int {
        Self.allCases.firstIndex(of: self) ?? 1
    }

    public static func from(index: Int) -> StartingQuality {
        allCases.indices.contains(index) ? allCases[index] : .medium
    }

    public func choose(site: String, qualityIds: [String], lowerLookup: (String, String, [String]) -> String?) -> String? {
        guard (2...32).contains(qualityIds.count) else { return nil }
        var lowerMap: [String: String] = [:]
        var referenced = Set<String>()
        for id in qualityIds {
            if let next = lowerLookup(site, id, qualityIds) {
                lowerMap[id] = next
                referenced.insert(next)
            }
        }
        let tops = qualityIds.filter { !referenced.contains($0) }
        guard tops.count == 1, let highest = tops.first else { return nil }
        var ordered: [String] = []
        var current: String? = highest
        while let id = current, ordered.count < qualityIds.count {
            if ordered.contains(id) { return nil }
            ordered.append(id)
            current = lowerMap[id]
        }
        guard ordered.count == qualityIds.count else { return nil }
        switch self {
        case .high: return ordered.first
        case .medium: return ordered[ordered.count / 2]
        case .low: return ordered.last
        }
    }
}

public enum BufferProfile: String, CaseIterable, Identifiable, Sendable {
    case lowLatency
    case balanced
    case stable

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .lowLatency: return "低延迟"
        case .balanced: return "均衡"
        case .stable: return "流畅优先"
        }
    }

    public var targetBufferMs: Int64 {
        switch self {
        case .lowLatency: return 250
        case .balanced: return 600
        case .stable: return 1500
        }
    }

    public var resumeBufferMs: Int64 {
        switch self {
        case .lowLatency: return 300
        case .balanced: return 650
        case .stable: return 1500
        }
    }

    public var catchUpStartMs: Int64 {
        switch self {
        case .lowLatency: return 1100
        case .balanced: return 1800
        case .stable: return 3000
        }
    }

    public var catchUpStopMs: Int64 {
        switch self {
        case .lowLatency: return 450
        case .balanced: return 900
        case .stable: return 1800
        }
    }

    public var maxDropAheadMs: Int64 {
        switch self {
        case .lowLatency: return 2400
        case .balanced: return 4000
        case .stable: return 7000
        }
    }
}

public enum ThemeMode: Int, CaseIterable, Identifiable, Sendable {
    case system = 0
    case light = 1
    case dark = 2

    public var id: Int { rawValue }

    public var label: String {
        switch self {
        case .system: return "跟随系统"
        case .light: return "浅色模式"
        case .dark: return "深色模式"
        }
    }

    public var colorScheme: ColorScheme? {
        switch self {
        case .system: return nil
        case .light: return .light
        case .dark: return .dark
        }
    }
}

public struct FollowTag: Identifiable, Hashable, Sendable {
    public var id: String
    public var name: String
    public var members: Set<String>

    public init(id: String, name: String, members: Set<String> = []) {
        self.id = id
        self.name = name
        self.members = members
    }
}

public struct ColorSwatch: Identifiable, Hashable, Sendable {
    public let hex: Int64
    public let label: String

    public var id: Int64 { hex }

    public var color: Color {
        Color(argb: UInt32(truncatingIfNeeded: hex))
    }

    public static let all: [ColorSwatch] = [
        ColorSwatch(hex: 0xffef5350, label: "红色"),
        ColorSwatch(hex: 0xff3498db, label: "蓝色"),
        ColorSwatch(hex: 0xfff06292, label: "粉色"),
        ColorSwatch(hex: 0xff9575cd, label: "紫色"),
        ColorSwatch(hex: 0xff26c6da, label: "青色"),
        ColorSwatch(hex: 0xff26a69a, label: "青绿"),
        ColorSwatch(hex: 0xfffff176, label: "黄色"),
        ColorSwatch(hex: 0xffff9800, label: "橙色"),
    ]
}

extension Color {
    init(argb: UInt32) {
        let a = Double((argb >> 24) & 0xff) / 255.0
        let r = Double((argb >> 16) & 0xff) / 255.0
        let g = Double((argb >> 8) & 0xff) / 255.0
        let b = Double(argb & 0xff) / 255.0
        self.init(.sRGB, red: r, green: g, blue: b, opacity: a)
    }

    init(signedArgb: Int32) {
        self.init(argb: UInt32(bitPattern: signedArgb))
    }
}

public enum FormattingHelpers {
    public static func audienceLabel(_ value: Int64) -> String {
        let divisor: Int64
        let unit: String
        if value >= 100_000_000 {
            divisor = 100_000_000
            unit = "亿"
        } else if value >= 10_000 {
            divisor = 10_000
            unit = "万"
        } else {
            return value > 0 ? "\(value)" : ""
        }
        let whole = value / divisor
        let tenth = (value % divisor) / (divisor / 10)
        return tenth == 0 ? "\(whole)\(unit)" : "\(whole).\(tenth)\(unit)"
    }

    public static func liveDuration(startedAt: Int64?, now: Int64) -> String? {
        guard let startedAt, startedAt > 0, startedAt <= now else { return nil }
        let minutes = (now - startedAt) / 60
        if minutes == 0 {
            return "开播了不足1分钟"
        }
        if minutes >= 60 {
            let h = minutes / 60
            let m = minutes % 60
            return m == 0 ? "开播了\(h)小时" : "开播了\(h)小时\(m)分钟"
        }
        return "开播了\(minutes)分钟"
    }

    public static func elapsedClock(seconds: Int64) -> String {
        let s = max(0, seconds)
        return String(format: "%02lld:%02lld:%02lld", s / 3600, (s / 60) % 60, s % 60)
    }

    public static func historyLabel(watchedAt: String, today: String) -> String {
        let normalized = String(watchedAt.replacingOccurrences(of: "T", with: " ").prefix(16))
        if normalized.hasPrefix(today), normalized.count >= 16 {
            return String(normalized.dropFirst(11))
        }
        let yearPrefix = String(today.prefix(5))
        if normalized.hasPrefix(yearPrefix), normalized.count >= 10 {
            return String(normalized.dropFirst(5))
        }
        return normalized
    }

    public static func todayIsoDate() -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd"
        return formatter.string(from: Date())
    }

    public static func validRoomId(_ id: String) -> Bool {
        guard (1...64).contains(id.count) else { return false }
        var hasAlnum = false
        for scalar in id.unicodeScalars {
            let ok = (scalar.value >= 48 && scalar.value <= 57) ||
                     (scalar.value >= 65 && scalar.value <= 90) ||
                     (scalar.value >= 97 && scalar.value <= 122) ||
                     scalar == "_" || scalar == "-"
            if !ok { return false }
            if scalar != "_" && scalar != "-" { hasAlnum = true }
        }
        return hasAlnum
    }

    public static func roomUrl(site: String, id: String) -> URL? {
        guard validRoomId(id) else { return nil }
        let host: String
        switch site {
        case "bilibili": host = "live.bilibili.com"
        case "douyu": host = "www.douyu.com"
        case "huya": host = "www.huya.com"
        case "douyin": host = "live.douyin.com"
        default: return nil
        }
        return URL(string: "https://\(host)/\(id)")
    }

    public static func parseLanAddress(_ raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 128 else { return nil }
        // Support semicolon-separated QR payloads from Dart/Android/Desktop apps
        let first = trimmed.split(separator: ";").first.map(String.init) ?? trimmed
        var candidate = first.trimmingCharacters(in: .whitespacesAndNewlines)
        if let schemeRange = candidate.range(of: "://") {
            candidate = String(candidate[schemeRange.upperBound...])
        }
        if let slash = candidate.firstIndex(of: "/") {
            candidate = String(candidate[..<slash])
        }
        if let colon = candidate.firstIndex(of: ":") {
            candidate = String(candidate[..<colon])
        }
        let parts = candidate.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 4 else { return nil }
        var octets: [Int] = []
        for part in parts {
            guard !part.isEmpty, part.count <= 3, part.allSatisfy(\.isASCII), part.allSatisfy(\.isNumber),
                  let value = Int(part), (0...255).contains(value) else { return nil }
            if part.count > 1 && part.hasPrefix("0") { return nil }
            octets.append(value)
        }
        // Reject unspecified/loopback/multicast
        if octets[0] == 0 || octets[0] == 127 || octets[0] >= 224 { return nil }
        let isPrivate = (octets[0] == 10) ||
                        (octets[0] == 172 && (16...31).contains(octets[1])) ||
                        (octets[0] == 192 && octets[1] == 168) ||
                        (octets[0] == 169 && octets[1] == 254)
        guard isPrivate else { return nil }
        return "\(octets[0]).\(octets[1]).\(octets[2]).\(octets[3])"
    }

    public static func sanitizeCoverUrl(_ raw: String) -> URL? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 2048 else { return nil }
        let normalized = trimmed.hasPrefix("//") ? "https:\(trimmed)" : trimmed
        guard let url = URL(string: normalized),
              let scheme = url.scheme?.lowercased(),
              scheme == "https" || scheme == "http",
              url.host != nil else { return nil }
        return url
    }

    public static func matchesSearch(site: String, id: String, title: String, anchor: String, query: String) -> Bool {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !needle.isEmpty else { return true }
        let siteName = PlatformInfo.info(for: site)?.name.lowercased() ?? site.lowercased()
        return anchor.lowercased().contains(needle) ||
               title.lowercased().contains(needle) ||
               id.lowercased().contains(needle) ||
               siteName.contains(needle)
    }

    public static func copySensitiveString(_ value: String, expireAfter: TimeInterval = 120) {
        UIPasteboard.general.setItems(
            [[UIPasteboard.typeAutomatic: value]],
            options: [
                .localOnly: true,
                .expirationDate: Date().addingTimeInterval(expireAfter),
            ]
        )
    }
}
