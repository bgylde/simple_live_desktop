import SwiftUI

public struct PlaybackSettingsView: View {
    @Bindable var settings: AppSettings

    public var body: some View {
        Form {
            Section {
                Picker("缓冲档位", selection: $settings.bufferProfile) {
                    ForEach(BufferProfile.allCases) { profile in
                        Text(profile.label).tag(profile)
                    }
                }
                Picker("画面尺寸", selection: $settings.videoScale) {
                    ForEach(VideoScale.allCases) { scale in
                        Text(scale.label).tag(scale)
                    }
                }
                Toggle("进入后台自动暂停", isOn: Binding(
                    get: { !settings.autoListen },
                    set: { settings.autoListen = !$0 }
                ))
            } header: {
                Text("播放器")
            } footer: {
                Text("使用 Apple 原生硬解与音频管线。关闭「进入后台自动暂停」后将自动开启后台听直播。")
            }

            Section("直播间") {
                Picker("默认观看方式", selection: $settings.defaultWatchMode) {
                    ForEach(DefaultWatchMode.allCases, id: \.self) { Text($0.label).tag($0) }
                }
                Toggle("进入直播间自动全屏", isOn: $settings.autoFullscreen)
                Picker("全屏方向", selection: $settings.fullscreenDirection) {
                    ForEach(FullscreenDirection.allCases, id: \.self) { Text($0.label).tag($0) }
                }
                Picker("竖屏全屏消息样式", selection: $settings.portraitMessages) {
                    ForEach(PortraitMessages.allCases, id: \.self) { Text($0.label).tag($0) }
                }
                Picker("竖屏全屏画面比例", selection: $settings.portraitScale) {
                    ForEach([VideoScale.fill, .fit]) { Text($0.label).tag($0) }
                }
                Toggle("下播后自动换台", isOn: $settings.autoSwitchOnOffline)
                Picker("定时自动换台", selection: $settings.autoSwitchInterval) {
                    ForEach(AutoSwitchInterval.allCases, id: \.self) { Text($0.label).tag($0) }
                }
                Toggle("双击暂停或继续", isOn: $settings.doubleTapPause)
                Toggle("进入小窗隐藏弹幕", isOn: $settings.hidePipDanmaku)
            }

            Section {
                Picker("默认清晰度", selection: $settings.defaultQuality) {
                    ForEach(StartingQuality.allCases) { q in
                        Text(q.label).tag(q)
                    }
                }
                Picker("数据网络清晰度", selection: $settings.cellularQuality) {
                    ForEach(StartingQuality.allCases) { q in
                        Text(q.label).tag(q)
                    }
                }
            } header: {
                Text("清晰度")
            } footer: {
                Text("仅从站点提供的清晰度中选择。无法判断高低时沿用站点默认档，可在直播间手动切换。")
            }

            Section("聊天区") {
                Stepper("文字大小：\(settings.chatAppearance.size)", value: Binding(
                    get: { settings.chatAppearance.size },
                    set: { settings.chatAppearance.size = $0 }
                ), in: 8...36)
                Stepper("上下间隔：\(settings.chatAppearance.gap)", value: Binding(
                    get: { settings.chatAppearance.gap },
                    set: { settings.chatAppearance.gap = $0 }
                ), in: 0...12)
                Toggle("气泡样式", isOn: Binding(
                    get: { settings.chatAppearance.bubbles },
                    set: { settings.chatAppearance.bubbles = $0 }
                ))
                Toggle("全屏显示 SC", isOn: $settings.showPlayerSc)
            }
        }
        .navigationTitle("直播设置")
        .navigationBarTitleDisplayMode(.inline)
    }
}
