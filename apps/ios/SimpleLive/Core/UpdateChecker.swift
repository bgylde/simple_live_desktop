import Foundation
import Observation

public struct UpdateUiState: Equatable, Sendable {
    public var checking: Bool = false
    public var status: String? = nil
    public var availableVersion: String? = nil
    public var notes: String? = nil
    public var releasePage: URL? = nil
}

@MainActor
@Observable
public final class UpdateChecker {
    private let settings: AppSettings
    public private(set) var state = UpdateUiState()
    public var presentAvailableAlert = false

    public var versionName: String {
        Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "1.0.4"
    }

    public var buildNumber: UInt64 {
        UInt64(Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? "1") ?? 1
    }

    public init(settings: AppSettings) {
        self.settings = settings
    }

    public func checkIfEnabled() {
        #if ENABLE_GITHUB_UPDATE_CHECK
        guard settings.autoCheckUpdate else { return }
        check(manual: false)
        #endif
    }

    public func check(manual: Bool) {
        #if ENABLE_GITHUB_UPDATE_CHECK
        guard !state.checking else { return }
        state.checking = true
        if manual {
            state.status = "正在检查更新…"
            state.releasePage = nil
        }
        let code = buildNumber
        Task {
            let result = try? await FFIWork.run {
                checkIosUpdate(versionCode: code)
            }
            state.checking = false
            switch result {
            case .upToDate:
                state.availableVersion = nil
                state.notes = nil
                state.releasePage = nil
                if manual { state.status = "当前已是最新正式版" }
            case .available(let version, _, let notes, let page):
                state.availableVersion = version
                state.notes = notes
                state.releasePage = URL(string: page)
                state.status = "发现新版本 \(version)"
                presentAvailableAlert = true
            case .manual(let page):
                state.availableVersion = nil
                state.notes = nil
                state.releasePage = URL(string: page)
                if manual { state.status = "请前往发布页手动核对版本" }
            case .unavailable, .none:
                if manual { state.status = "暂时无法检查更新，请稍后再试" }
            }
        }
        #else
        if manual {
            state.status = "当前构建未启用更新检查"
        }
        #endif
    }
}
