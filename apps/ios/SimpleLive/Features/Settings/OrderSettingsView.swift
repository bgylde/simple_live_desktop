import SwiftUI

public struct OrderSettingsView: View {
    @Bindable var settings: AppSettings
    @State private var editMode: EditMode = .active

    public var body: some View {
        List {
            Section {
                Text("拖动右侧手柄调整顺序。下次启动时默认打开首项。")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }

            Section("主页排序") {
                ForEach(settings.homeOrder, id: \.self) { id in
                    if let page = HomePageId(rawValue: id) {
                        Label(page.title, systemImage: page.systemImage)
                    }
                }
                .onMove { source, destination in
                    var next = settings.homeOrder
                    next.move(fromOffsets: source, toOffset: destination)
                    settings.homeOrder = next
                }
            }

            Section("平台排序") {
                ForEach(settings.siteOrder, id: \.self) { id in
                    if let site = PlatformInfo.info(for: id) {
                        HStack(spacing: 12) {
                            Image(site.assetName)
                                .resizable()
                                .scaledToFit()
                                .frame(width: 24, height: 24)
                            Text(site.name)
                        }
                    }
                }
                .onMove { source, destination in
                    var next = settings.siteOrder
                    next.move(fromOffsets: source, toOffset: destination)
                    settings.siteOrder = next
                }
            }

            Section {
                Button("恢复默认顺序") {
                    settings.homeOrder = HomePageId.defaultOrder
                    settings.siteOrder = PlatformInfo.defaultOrder
                }
            }
        }
        .environment(\.editMode, $editMode)
        .navigationTitle("主页设置")
        .navigationBarTitleDisplayMode(.inline)
    }
}
