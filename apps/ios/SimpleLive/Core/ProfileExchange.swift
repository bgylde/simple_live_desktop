import Foundation

public enum ProfilePart: String, CaseIterable, Identifiable, Sendable {
    case appearance
    case follow
    case danmaku
    case playback
    case timer

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .appearance: return "外观和主页"
        case .follow: return "关注设置"
        case .danmaku: return "弹幕设置"
        case .playback: return "直播与聊天"
        case .timer: return "定时关闭"
        }
    }
}

public struct ProfileDocument: Sendable {
    public static let sizeLimit = 256 * 1024
    private static let validPlatforms: Set<String> = ["android", "ios", "windows", "macos", "linux", "fuchsia"]
    private static let validSpeeds: Set<Int> = [50, 75, 100, 125, 150, 200]

    public let platform: String
    public let values: [String: AnyValue]
    public let words: [String]
    public let skipped: Int

    public enum AnyValue: Equatable, Sendable {
        case int(Int)
        case int64(Int64)
        case bool(Bool)
        case string(String)
    }

    public var count: Int { values.count }

    public var parts: [ProfilePart: Int] {
        var result: [ProfilePart: Int] = [:]
        for key in values.keys {
            if let part = Self.part(for: key) {
                result[part, default: 0] += 1
            }
        }
        return result
    }

    public static func part(for key: String) -> ProfilePart? {
        switch key {
        case "ThemeMode", "kStyleColor", "SiteSort", "HomeSort":
            return .appearance
        case "AutoUpdateFollowEnable", "AutoUpdateFollowDuration", "UpdateFollowThreadCount":
            return .follow
        case "AutoExitEnable", "AutoExitDuration", "RoomAutoExitDuration":
            return .timer
        case "DanmuEnable", "DanmuBlockRoomEmoji", "DanmuSize", "DanmuFontWeight", "DanmuArea", "DanmuOpacity",
             "DanmuTopMargin", "DanmuBottomMargin",
             "ios.speed", "ios.color", "ios.fps", "ios.superChats", "ios.messages", "ios.adaptiveDanmaku":
            return .danmaku
        case "ChatTextSize", "ChatTextGap", "ChatBubbleStyle", "PlayerShowSuperChat",
             "AutoFullScreen", "PIPHideDanmu", "ScaleMode", "QualityLevel", "QualityLevelCellular",
             "ios.buffer":
            return .playback
        default:
            return nil
        }
    }

    public static func export(settings: AppSettings, words: [String]) throws -> Data {
        var config: [String: Any] = [
            "ThemeMode": settings.themeMode.rawValue,
            "kStyleColor": settings.accentHex,
            "SiteSort": settings.siteOrder.joined(separator: ","),
            "HomeSort": settings.homeOrder.joined(separator: ","),
            "AutoUpdateFollowEnable": settings.autoUpdateFollowEnable,
            "AutoUpdateFollowDuration": settings.autoUpdateFollowDuration,
            "UpdateFollowThreadCount": settings.updateFollowThreadCount,
            "DanmuEnable": settings.danmakuEnabled,
            "DanmuBlockRoomEmoji": settings.danmaku.blockEmotes,
            "DanmuSize": Double(settings.danmaku.size),
            "DanmuFontWeight": settings.danmaku.fontWeight,
            "DanmuArea": Double(settings.danmaku.area) / 100.0,
            "DanmuOpacity": Double(settings.danmaku.opacity) / 100.0,
            "DanmuTopMargin": Double(settings.danmaku.topMargin),
            "DanmuBottomMargin": Double(settings.danmaku.bottomMargin),
            "ChatTextSize": Double(settings.chatAppearance.size),
            "ChatTextGap": Double(settings.chatAppearance.gap),
            "ChatBubbleStyle": settings.chatAppearance.bubbles,
            "PlayerShowSuperChat": settings.showPlayerSc,
            "AutoExitEnable": settings.autoTimer,
            "AutoExitDuration": settings.timerMinutes,
            "RoomAutoExitDuration": settings.roomTimerMinutes,
            "AutoFullScreen": settings.autoFullscreen,
            "PIPHideDanmu": settings.hidePipDanmaku,
            "ScaleMode": settings.videoScale.index,
            "QualityLevel": settings.defaultQuality.index,
            "QualityLevelCellular": settings.cellularQuality.index,
        ]
        config["kIsDynamic"] = false

        let iosSection: [String: Any] = [
            "buffer": settings.bufferProfile.rawValue,
            "doubleTapPause": settings.doubleTapPause,
            "adaptiveDanmaku": settings.danmaku.adaptive,
            "messages": settings.danmaku.messages,
            "superChats": settings.danmaku.superChats,
            "color": settings.danmaku.color,
            "fps": validOverlayFps(settings.danmaku.fps) ? settings.danmaku.fps : DanmakuSettings.fpsAuto,
            "speed": settings.danmaku.speed,
        ]

        var shield: [String: String] = [:]
        for word in words where !looksLikePattern(word) && !word.isEmpty {
            shield[word] = word
        }

        let payload: [String: Any] = [
            "type": "simple_live",
            "version": 1,
            "platform": "ios",
            "time": Int64(Date().timeIntervalSince1970 * 1000),
            "config": config,
            "ios": iosSection,
            "shield": shield,
        ]
        return try JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys])
    }

    public static func read(data: Data) throws -> ProfileDocument {
        guard (2...sizeLimit).contains(data.count) else {
            throw ProfileError.invalidSize
        }
        let body: Data
        if data.count >= 3 && data[0] == 0xef && data[1] == 0xbb && data[2] == 0xbf {
            body = data.dropFirst(3)
        } else {
            body = data
        }
        guard let root = try JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            throw ProfileError.malformed
        }
        guard root["type"] as? String == "simple_live",
              let version = root["version"] as? NSNumber, version.intValue == 1,
              !isBool(version),
              let platform = root["platform"] as? String, validPlatforms.contains(platform),
              let config = root["config"] as? [String: Any],
              let shield = root["shield"] as? [String: Any] else {
            throw ProfileError.malformed
        }
        guard config.count <= 512, shield.count <= 512 else {
            throw ProfileError.malformed
        }

        var values: [String: AnyValue] = [:]
        var skipped = 0

        func intVal(_ raw: Any?) -> Int? {
            guard let num = raw as? NSNumber, !isBool(num) else { return nil }
            let d = num.doubleValue
            guard d.isFinite, d.rounded() == d, d >= Double(Int.min), d <= Double(Int.max) else { return nil }
            return Int(d)
        }

        func scaledVal(_ raw: Any?, factor: Double, range: ClosedRange<Int>) -> Int? {
            guard let num = raw as? NSNumber, !isBool(num) else { return nil }
            let scaled = (num.doubleValue * factor).rounded()
            guard scaled.isFinite, abs(num.doubleValue * factor - scaled) < 1e-6 else { return nil }
            let v = Int(scaled)
            return range.contains(v) ? v : nil
        }

        func orderVal(_ raw: Any?, allowed: [String]) -> String? {
            guard let text = raw as? String else { return nil }
            let parts = text.split(separator: ",", omittingEmptySubsequences: false).map(String.init)
            guard parts.count == allowed.count, Set(parts) == Set(allowed) else { return nil }
            return text
        }

        for (key, raw) in config {
            switch key {
            case "ThemeMode":
                if let v = intVal(raw), (0...2).contains(v) { values[key] = .int(v) } else { skipped += 1 }
            case "kStyleColor":
                if let num = raw as? NSNumber, !isBool(num) {
                    let hex = num.int64Value
                    if ColorSwatch.all.contains(where: { $0.hex == hex }) {
                        values[key] = .int64(hex)
                    } else { skipped += 1 }
                } else { skipped += 1 }
            case "SiteSort":
                if let s = orderVal(raw, allowed: PlatformInfo.defaultOrder) { values[key] = .string(s) } else { skipped += 1 }
            case "HomeSort":
                if let s = orderVal(raw, allowed: HomePageId.defaultOrder) { values[key] = .string(s) } else { skipped += 1 }
            case "AutoUpdateFollowEnable", "DanmuEnable", "DanmuBlockRoomEmoji", "ChatBubbleStyle", "PlayerShowSuperChat",
                 "AutoExitEnable", "AutoFullScreen", "PIPHideDanmu":
                if let b = raw as? Bool { values[key] = .bool(b) } else { skipped += 1 }
            case "AutoUpdateFollowDuration", "AutoExitDuration", "RoomAutoExitDuration":
                if let v = intVal(raw), (1...1439).contains(v) { values[key] = .int(v) } else { skipped += 1 }
            case "UpdateFollowThreadCount":
                if let v = intVal(raw), (0...20).contains(v) { values[key] = .int(v) } else { skipped += 1 }
            case "DanmuSize":
                if let v = scaledVal(raw, factor: 1, range: 10...40) { values[key] = .int(v) } else { skipped += 1 }
            case "DanmuFontWeight":
                if let v = intVal(raw), (1...9).contains(v) { values[key] = .int(v) } else { skipped += 1 }
            case "DanmuArea", "DanmuOpacity":
                if let v = scaledVal(raw, factor: 100, range: 10...100) { values[key] = .int(v) } else { skipped += 1 }
            case "DanmuTopMargin", "DanmuBottomMargin":
                if let v = scaledVal(raw, factor: 1, range: 0...48) { values[key] = .int(v) } else { skipped += 1 }
            case "ChatTextSize":
                if let v = scaledVal(raw, factor: 1, range: 8...36) { values[key] = .int(v) } else { skipped += 1 }
            case "ChatTextGap":
                if let v = scaledVal(raw, factor: 1, range: 0...12) { values[key] = .int(v) } else { skipped += 1 }
            case "ScaleMode":
                if let v = intVal(raw), VideoScale.allCases.indices.contains(v) { values[key] = .int(v) } else { skipped += 1 }
            case "QualityLevel", "QualityLevelCellular":
                if let v = intVal(raw), StartingQuality.allCases.indices.contains(v) { values[key] = .int(v) } else { skipped += 1 }
            default:
                skipped += 1
            }
        }

        if let ios = root["ios"] as? [String: Any] {
            for (key, raw) in ios {
                let fullKey = "ios.\(key)"
                switch key {
                case "buffer":
                    if let s = raw as? String, BufferProfile(rawValue: s) != nil { values[fullKey] = .string(s) } else { skipped += 1 }
                case "doubleTapPause", "adaptiveDanmaku", "messages", "superChats", "color":
                    if let b = raw as? Bool { values[fullKey] = .bool(b) } else { skipped += 1 }
                case "fps":
                    if let v = intVal(raw), validOverlayFps(v) { values[fullKey] = .int(v) } else { skipped += 1 }
                case "speed":
                    if let v = intVal(raw), validSpeeds.contains(v) { values[fullKey] = .int(v) } else { skipped += 1 }
                default:
                    skipped += 1
                }
            }
        }

        var words: [String] = []
        for (key, raw) in shield {
            guard let text = raw as? String, text == key else { throw ProfileError.malformed }
            let trimmed = key.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.isEmpty || key.count > 64 || hasControl(key) || looksLikePattern(key) {
                skipped += 1
            } else {
                words.append(key)
            }
        }
        guard words.count <= 256 else { throw ProfileError.malformed }

        return ProfileDocument(platform: platform, values: values, words: words.sorted(), skipped: skipped)
    }

    public func apply(to settings: AppSettings, selected: Set<ProfilePart>) {
        var danmaku = settings.danmaku
        var chat = settings.chatAppearance
        var danmakuDirty = false
        var chatDirty = false

        for (key, value) in values {
            guard let part = Self.part(for: key), selected.contains(part) else { continue }
            switch (key, value) {
            case ("ThemeMode", .int(let v)): settings.themeMode = ThemeMode(rawValue: v) ?? .system
            case ("kStyleColor", .int64(let v)): settings.accentHex = v
            case ("SiteSort", .string(let s)): settings.siteOrder = s.split(separator: ",").map(String.init)
            case ("HomeSort", .string(let s)): settings.homeOrder = s.split(separator: ",").map(String.init)
            case ("AutoUpdateFollowEnable", .bool(let b)): settings.autoUpdateFollowEnable = b
            case ("AutoUpdateFollowDuration", .int(let v)): settings.autoUpdateFollowDuration = v
            case ("UpdateFollowThreadCount", .int(let v)): settings.updateFollowThreadCount = v
            case ("DanmuBlockRoomEmoji", .bool(let b)): danmaku.blockEmotes = b; danmakuDirty = true
            case ("DanmuEnable", .bool(let b)): settings.danmakuEnabled = b
            case ("DanmuSize", .int(let v)): danmaku.size = v; danmakuDirty = true
            case ("DanmuFontWeight", .int(let v)): danmaku.fontWeight = v; danmakuDirty = true
            case ("DanmuArea", .int(let v)): danmaku.area = v; danmakuDirty = true
            case ("DanmuOpacity", .int(let v)): danmaku.opacity = v; danmakuDirty = true
            case ("DanmuTopMargin", .int(let v)): danmaku.topMargin = v; danmakuDirty = true
            case ("DanmuBottomMargin", .int(let v)): danmaku.bottomMargin = v; danmakuDirty = true
            case ("ChatTextSize", .int(let v)): chat.size = v; chatDirty = true
            case ("ChatTextGap", .int(let v)): chat.gap = v; chatDirty = true
            case ("ChatBubbleStyle", .bool(let b)): chat.bubbles = b; chatDirty = true
            case ("PlayerShowSuperChat", .bool(let b)): settings.showPlayerSc = b
            case ("AutoExitEnable", .bool(let b)): settings.autoTimer = b
            case ("AutoExitDuration", .int(let v)): settings.timerMinutes = v
            case ("RoomAutoExitDuration", .int(let v)): settings.roomTimerMinutes = v
            case ("AutoFullScreen", .bool(let b)): settings.autoFullscreen = b
            case ("PIPHideDanmu", .bool(let b)): settings.hidePipDanmaku = b
            case ("ScaleMode", .int(let v)): settings.videoScale = VideoScale.from(index: v)
            case ("QualityLevel", .int(let v)): settings.defaultQuality = StartingQuality.from(index: v)
            case ("QualityLevelCellular", .int(let v)): settings.cellularQuality = StartingQuality.from(index: v)
            case ("ios.buffer", .string(let s)): if let b = BufferProfile(rawValue: s) { settings.bufferProfile = b }
            case ("ios.doubleTapPause", .bool(let b)): settings.doubleTapPause = b
            case ("ios.adaptiveDanmaku", .bool(let b)): danmaku.adaptive = b; danmakuDirty = true
            case ("ios.messages", .bool(let b)): danmaku.messages = b; danmakuDirty = true
            case ("ios.superChats", .bool(let b)): danmaku.superChats = b; danmakuDirty = true
            case ("ios.color", .bool(let b)): danmaku.color = b; danmakuDirty = true
            case ("ios.fps", .int(let v)): danmaku.fps = v; danmakuDirty = true
            case ("ios.speed", .int(let v)): danmaku.speed = v; danmakuDirty = true
            default: break
            }
        }
        if danmakuDirty { settings.danmaku = danmaku }
        if chatDirty { settings.chatAppearance = chat }
    }

    public static func looksLikePattern(_ text: String) -> Bool {
        text.count >= 2 && text.hasPrefix("/") && text.hasSuffix("/")
    }

    public static func validOverlayFps(_ fps: Int) -> Bool {
        fps == DanmakuSettings.fpsAuto || fps == 20 || fps == 30 || fps >= 60
    }

    private static func isBool(_ number: NSNumber) -> Bool {
        CFGetTypeID(number) == CFBooleanGetTypeID()
    }

    private static func hasControl(_ text: String) -> Bool {
        text.unicodeScalars.contains { $0.value < 0x20 || $0.value == 0x7f || ($0.value >= 0x80 && $0.value <= 0x9f) }
    }

    public enum ProfileError: Error {
        case invalidSize
        case malformed
    }
}
