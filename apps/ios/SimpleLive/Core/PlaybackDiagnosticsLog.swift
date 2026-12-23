import Foundation

/// Serial, bounded rotating diagnostic log. Records only timestamps, version, enums, and counters.
public final class PlaybackDiagnosticsLog: @unchecked Sendable {
    private static let sizeLimit = 64 * 1024
    private let settings: AppSettings
    private let queue = DispatchQueue(label: "com.simplelive.diagnostics")
    private let activeUrl: URL
    private let previousUrl: URL
    private var lastEvent: String?
    private let version: String
    private let formatter = ISO8601DateFormatter()

    public convenience init(settings: AppSettings) {
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
        let dir = support.appendingPathComponent("SimpleLive", isDirectory: true)
        self.init(settings: settings, directory: dir)
    }

    public init(settings: AppSettings, directory: URL) {
        self.settings = settings
        self.version = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "1.0.0"
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        self.activeUrl = directory.appendingPathComponent("playback.log")
        self.previousUrl = directory.appendingPathComponent("playback.previous.log")
    }

    public var isEnabled: Bool {
        settings.diagnosticsEnabled
    }

    public func setEnabled(_ enabled: Bool) {
        settings.diagnosticsEnabled = enabled
        queue.async { [weak self] in
            self?.lastEvent = nil
        }
    }

    public func recordStart(bufferProfile: BufferProfile) {
        append("START buffer=\(bufferProfile.rawValue)")
    }

    public func recordLoadFailed() {
        append("LOAD_FAILED")
    }

    public func recordStop() {
        append("STOP")
    }

    public func recordState(
        phase: String,
        attempt: Int,
        retries: Int,
        switches: Int,
        downgrades: Int,
        audioOnly: Bool,
        container: String?,
        codec: String?,
        failure: String?
    ) {
        var parts = [phase, "attempt=\(attempt)", "retries=\(retries)", "switches=\(switches)", "downgrades=\(downgrades)"]
        if audioOnly { parts.append("AUDIO_ONLY") }
        if let container { parts.append("container=\(container)") }
        if let codec { parts.append("codec=\(codec)") }
        if let failure { parts.append("failure=\(failure)") }
        append(parts.joined(separator: " "))
    }

    private func append(_ event: String) {
        guard settings.diagnosticsEnabled else { return }
        let now = Date()
        let ver = version
        queue.async { [weak self] in
            guard let self, self.settings.diagnosticsEnabled, event != self.lastEvent else { return }
            self.lastEvent = event
            let stamp = self.formatter.string(from: now)
            guard let data = "\(stamp) v\(ver) \(event)\n".data(using: .utf8), data.count <= Self.sizeLimit else { return }
            do {
                let currentSize = (try? FileManager.default.attributesOfItem(atPath: self.activeUrl.path)[.size] as? Int) ?? 0
                if currentSize + data.count > Self.sizeLimit {
                    try? FileManager.default.removeItem(at: self.previousUrl)
                    if FileManager.default.fileExists(atPath: self.activeUrl.path) {
                        try FileManager.default.moveItem(at: self.activeUrl, to: self.previousUrl)
                    }
                }
                if FileManager.default.fileExists(atPath: self.activeUrl.path) {
                    let handle = try FileHandle(forWritingTo: self.activeUrl)
                    defer { try? handle.close() }
                    try handle.seekToEnd()
                    try handle.write(contentsOf: data)
                } else {
                    try data.write(to: self.activeUrl, options: .atomic)
                }
            } catch {
                DispatchQueue.main.async { [weak self] in
                    self?.settings.diagnosticsEnabled = false
                }
            }
        }
    }

    public func readLines() async -> [String]? {
        await withCheckedContinuation { continuation in
            queue.async { [weak self] in
                guard let self else {
                    continuation.resume(returning: nil)
                    return
                }
                var lines: [String] = []
                for url in [self.previousUrl, self.activeUrl] {
                    guard FileManager.default.fileExists(atPath: url.path) else { continue }
                    let size = (try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? Int) ?? 0
                    guard size <= Self.sizeLimit,
                          let text = try? String(contentsOf: url, encoding: .utf8) else {
                        continuation.resume(returning: nil)
                        return
                    }
                    lines.append(contentsOf: text.split(separator: "\n").map(String.init))
                }
                continuation.resume(returning: lines)
            }
        }
    }

    public func clear() async -> Bool {
        await withCheckedContinuation { continuation in
            queue.async { [weak self] in
                guard let self else {
                    continuation.resume(returning: false)
                    return
                }
                self.lastEvent = nil
                var ok = true
                for url in [self.previousUrl, self.activeUrl] {
                    if FileManager.default.fileExists(atPath: url.path) {
                        do {
                            try FileManager.default.removeItem(at: url)
                        } catch {
                            ok = false
                        }
                    }
                }
                continuation.resume(returning: ok)
            }
        }
    }
}
