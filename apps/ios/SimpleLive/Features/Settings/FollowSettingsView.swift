import SwiftUI

public struct FollowSettingsView: View {
    @Bindable var app: AppContainer

    public var body: some View {
        let settings = app.settings
        Form {
            Section {
                Toggle("自动更新关注直播状态", isOn: Binding(
                    get: { settings.autoUpdateFollowEnable },
                    set: { settings.autoUpdateFollowEnable = $0 }
                ))
                if settings.autoUpdateFollowEnable {
                    Stepper(
                        "自动更新间隔：\(formatMinutes(settings.autoUpdateFollowDuration))",
                        value: Binding(
                            get: { settings.autoUpdateFollowDuration },
                            set: { settings.autoUpdateFollowDuration = $0 }
                        ),
                        in: 1...1439
                    )
                }
            } header: {
                Text("直播状态")
            } footer: {
                Text("仅在关注列表可见时更新。")
            }

            Section {
                Picker("更新并发数", selection: Binding(
                    get: { settings.updateFollowThreadCount },
                    set: { settings.updateFollowThreadCount = $0 }
                )) {
                    Text("自动（\(AppSettings.automaticFollowWorkers)）").tag(0)
                    ForEach([2, 4, 8, 12, 16, 20], id: \.self) { count in
                        Text("\(count)").tag(count)
                    }
                }
            } footer: {
                Text("设备 CPU 核心数 \(ProcessInfo.processInfo.processorCount)，自动模式推荐 \(AppSettings.automaticFollowWorkers) 个并发请求。")
            }
        }
        .navigationTitle("关注设置")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func formatMinutes(_ minutes: Int) -> String {
        if minutes >= 60 {
            let h = minutes / 60
            let m = minutes % 60
            return m == 0 ? "\(h)小时" : "\(h)小时\(m)分钟"
        }
        return "\(minutes)分钟"
    }
}
