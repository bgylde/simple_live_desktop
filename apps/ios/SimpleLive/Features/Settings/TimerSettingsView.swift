import SwiftUI

public struct TimerSettingsView: View {
    @Bindable var settings: AppSettings

    public var body: some View {
        Form {
            Section {
                Toggle("启用定时关闭", isOn: $settings.autoTimer)
                if settings.autoTimer {
                    Stepper(
                        "自动关闭时间：\(settings.timerMinutes / 60) 小时 \(settings.timerMinutes % 60) 分钟",
                        value: $settings.timerMinutes,
                        in: 1...1439
                    )
                }
            } header: {
                Text("从进入直播间开始倒计时")
            } footer: {
                Text("可设置 1 至 1439 分钟，倒计时结束前 10 秒可选择延长 10 分钟。")
            }
        }
        .navigationTitle("定时关闭")
        .navigationBarTitleDisplayMode(.inline)
    }
}
