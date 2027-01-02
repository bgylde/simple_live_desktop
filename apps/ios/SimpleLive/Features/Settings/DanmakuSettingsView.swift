import SwiftUI

public struct DanmakuSettingsView: View {
    @Bindable var app: AppContainer
    @State private var showKeywords = false

    public var body: some View {
        DanmakuSettingsForm(
            settings: Binding(
                get: { app.settings.danmaku },
                set: { app.settings.danmaku = $0 }
            ),
            danmakuEnabled: Binding(
                get: { app.settings.danmakuEnabled },
                set: { app.settings.danmakuEnabled = $0 }
            ),
            onOpenKeywords: { showKeywords = true }
        )
        .navigationTitle("弹幕设置")
        .navigationBarTitleDisplayMode(.inline)
        .sheet(isPresented: $showKeywords) {
            KeywordShieldSheet(app: app)
        }
    }
}

public struct DanmakuSettingsForm: View {
    @Binding var settings: DanmakuSettings
    @Binding var danmakuEnabled: Bool
    var onOpenKeywords: (() -> Void)? = nil

    private let speedChoices = [50, 75, 100, 125, 150, 200]
    private let fpsChoices = [0, 20, 30, 60, 120]
    private let weightLabels = ["极细", "很细", "细", "正常", "稍粗", "偏粗", "粗", "很粗", "极粗"]

    public var body: some View {
        Form {
            if let onOpenKeywords {
                Section("弹幕屏蔽") {
                    Button {
                        onOpenKeywords()
                    } label: {
                        Label("关键词屏蔽", systemImage: "nosign")
                            .foregroundStyle(.primary)
                    }
                }
            }

            Section("显示") {
                Toggle("默认开启弹幕", isOn: $danmakuEnabled)

                Picker("弹幕刷新率", selection: $settings.fps) {
                    ForEach(fpsChoices, id: \.self) { fps in
                        Text(fps == 0 ? "自动" : "\(fps) FPS").tag(fps)
                    }
                }

                sliderRow("显示区域", value: $settings.area, range: 10...100, suffix: "%")
                sliderRow("不透明度", value: $settings.opacity, range: 10...100, suffix: "%")
                sliderRow("字体大小", value: $settings.size, range: 10...40, suffix: " pt")
                Picker("字体粗细", selection: $settings.fontWeight) {
                    ForEach(1...9, id: \.self) { w in
                        Text(weightLabels[w - 1]).tag(w)
                    }
                }
                Picker("滚动速度", selection: $settings.speed) {
                    ForEach(speedChoices, id: \.self) { s in
                        Text("\(s)%").tag(s)
                    }
                }
                sliderRow("顶部边距", value: $settings.topMargin, range: 0...48, suffix: " pt")
                sliderRow("底部边距", value: $settings.bottomMargin, range: 0...48, suffix: " pt")
                Toggle("屏蔽图片表情", isOn: $settings.blockEmotes)
                Toggle("彩色弹幕", isOn: $settings.color)
            }

            Section {
                Toggle("弹幕自适应节能", isOn: $settings.adaptive)
            } footer: {
                Text("低电量或发热时减少弹幕特效、密度和刷新率，保持视频画质。")
            }

            Section("聊天区内容") {
                Toggle("普通聊天", isOn: $settings.messages)
                Toggle("置顶付费留言", isOn: $settings.superChats)
            }
        }
    }

    private func sliderRow(_ title: String, value: Binding<Int>, range: ClosedRange<Int>, suffix: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(title)
                Spacer()
                Text("\(value.wrappedValue)\(suffix)")
                    .foregroundStyle(Color.accentColor)
                    .monospacedDigit()
            }
            Slider(
                value: Binding(
                    get: { Double(value.wrappedValue) },
                    set: { value.wrappedValue = Int($0.rounded()) }
                ),
                in: Double(range.lowerBound)...Double(range.upperBound),
                step: 1
            )
        }
    }
}

/// Compact dark-glass danmaku settings panel tailored for the landscape fullscreen right-side drawer.
public struct DanmakuDrawerSettingsView: View {
    @Binding var settings: DanmakuSettings
    @Binding var danmakuEnabled: Bool
    let trailingSafeInset: CGFloat
    let bottomSafeInset: CGFloat

    private let speedChoices = [50, 75, 100, 125, 150, 200]
    private let fpsChoices = [0, 20, 30, 60, 120]
    private let weightLabels = ["极细", "很细", "细", "正常", "稍粗", "偏粗", "粗", "很粗", "极粗"]

    public init(
        settings: Binding<DanmakuSettings>,
        danmakuEnabled: Binding<Bool>,
        trailingSafeInset: CGFloat = 0,
        bottomSafeInset: CGFloat = 0
    ) {
        self._settings = settings
        self._danmakuEnabled = danmakuEnabled
        self.trailingSafeInset = trailingSafeInset
        self.bottomSafeInset = bottomSafeInset
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                drawerCard {
                    compactToggle("开启弹幕", isOn: $danmakuEnabled)
                    drawerDivider
                    compactToggle("屏蔽图片表情", isOn: $settings.blockEmotes)
                    compactToggle("彩色弹幕", isOn: $settings.color)
                    drawerDivider
                    compactToggle("自适应节能", isOn: $settings.adaptive)
                }

                sectionTitle("显示调节")
                drawerCard {
                    compactSlider("显示区域", value: $settings.area, range: 10...100, suffix: "%")
                    drawerDivider
                    compactSlider("不透明度", value: $settings.opacity, range: 10...100, suffix: "%")
                    drawerDivider
                    compactSlider("字体大小", value: $settings.size, range: 10...40, suffix: " pt")
                    drawerDivider
                    compactSlider("顶部边距", value: $settings.topMargin, range: 0...48, suffix: " pt")
                    drawerDivider
                    compactSlider("底部边距", value: $settings.bottomMargin, range: 0...48, suffix: " pt")
                }

                sectionTitle("刷新率")
                chipRow(items: fpsChoices, selected: settings.fps, label: { $0 == 0 ? "自动" : "\($0)" }) {
                    settings.fps = $0
                }

                sectionTitle("滚动速度")
                chipRow(items: speedChoices, selected: settings.speed, label: { "\($0)%" }) {
                    settings.speed = $0
                }

                sectionTitle("字体粗细")
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(1...9, id: \.self) { w in
                            drawerChip(title: weightLabels[w - 1], active: settings.fontWeight == w) {
                                settings.fontWeight = w
                            }
                        }
                    }
                }

                sectionTitle("聊天区")
                drawerCard {
                    compactToggle("普通聊天", isOn: $settings.messages)
                    drawerDivider
                    compactToggle("置顶付费留言", isOn: $settings.superChats)
                }
            }
            .padding(.leading, 16)
            .padding(.trailing, max(16, trailingSafeInset))
            .padding(.top, 12)
            .padding(.bottom, max(20, bottomSafeInset))
        }
        .scrollIndicators(.hidden)
    }

    private func sectionTitle(_ title: String) -> some View {
        Text(title)
            .font(.caption.weight(.medium))
            .foregroundStyle(.white.opacity(0.62))
            .padding(.horizontal, 4)
            .padding(.top, 2)
    }

    private var drawerDivider: some View {
        Rectangle()
            .fill(Color.white.opacity(0.10))
            .frame(height: 0.5)
    }

    private func drawerCard<Content: View>(@ViewBuilder content: () -> Content) -> some View {
        VStack(spacing: 0) {
            content()
        }
        .padding(.horizontal, 12)
        .background(Color.white.opacity(0.09), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(Color.white.opacity(0.10), lineWidth: 0.5)
        )
    }

    private func compactToggle(_ title: String, isOn: Binding<Bool>) -> some View {
        Toggle(title, isOn: isOn)
            .font(.subheadline)
            .foregroundStyle(.white)
            .tint(Color.accentColor)
            .frame(minHeight: 40)
    }

    private func compactSlider(_ title: String, value: Binding<Int>, range: ClosedRange<Int>, suffix: String) -> some View {
        VStack(spacing: 2) {
            HStack {
                Text(title)
                    .font(.subheadline)
                    .foregroundStyle(.white)
                Spacer()
                Text("\(value.wrappedValue)\(suffix)")
                    .font(.caption.weight(.semibold).monospacedDigit())
                    .foregroundStyle(.white.opacity(0.88))
            }
            Slider(
                value: Binding(
                    get: { Double(value.wrappedValue) },
                    set: { value.wrappedValue = Int($0.rounded()) }
                ),
                in: Double(range.lowerBound)...Double(range.upperBound),
                step: 1
            )
            .tint(Color.accentColor)
        }
        .padding(.vertical, 6)
    }

    private func chipRow(items: [Int], selected: Int, label: @escaping (Int) -> String, onSelect: @escaping (Int) -> Void) -> some View {
        HStack(spacing: 6) {
            ForEach(items, id: \.self) { item in
                let text = label(item)
                drawerChip(title: text, active: selected == item) {
                    onSelect(item)
                }
                .frame(maxWidth: .infinity)
            }
        }
    }

    private func drawerChip(title: String, active: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.caption.weight(active ? .semibold : .regular))
                .foregroundStyle(active ? .white : .white.opacity(0.8))
                .lineLimit(1)
                .minimumScaleFactor(0.8)
                .padding(.horizontal, 4)
                .frame(minWidth: 0, maxWidth: .infinity, minHeight: 32)
                .background(
                    active ? Color.accentColor.opacity(0.32) : Color.white.opacity(0.08),
                    in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(active ? Color.accentColor.opacity(0.85) : Color.white.opacity(0.10), lineWidth: active ? 1 : 0.5)
                )
        }
        .buttonStyle(.plain)
    }
}
