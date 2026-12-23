import SwiftUI

public struct AppearanceSettingsView: View {
    @Bindable var settings: AppSettings

    public var body: some View {
        Form {
            Section("显示主题") {
                Picker("主题模式", selection: $settings.themeMode) {
                    ForEach(ThemeMode.allCases) { mode in
                        Text(mode.label).tag(mode)
                    }
                }
                .pickerStyle(.inline)
                .labelsHidden()
            }

            Section("主题颜色") {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 56, maximum: 84), spacing: 12)], spacing: 12) {
                    ForEach(ColorSwatch.all) { swatch in
                        let selected = settings.accentHex == swatch.hex
                        Button {
                            settings.accentHex = swatch.hex
                        } label: {
                            ZStack {
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .fill(swatch.color)
                                    .frame(height: 44)
                                if selected {
                                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                                        .strokeBorder(swatch.hex == 0xfffff176 ? Color.black.opacity(0.65) : Color.primary.opacity(0.55), lineWidth: 2.5)
                                        .frame(height: 44)
                                    Image(systemName: "checkmark")
                                        .font(.headline.weight(.bold))
                                        .foregroundStyle(swatch.hex == 0xfffff176 ? .black : .white)
                                }
                            }
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(swatch.label)
                    }
                }
                .padding(.vertical, 6)
            }
        }
        .navigationTitle("外观设置")
        .navigationBarTitleDisplayMode(.inline)
    }
}
