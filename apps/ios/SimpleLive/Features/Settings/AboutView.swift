import SwiftUI

public struct AboutView: View {
    @Bindable var app: AppContainer

    public var body: some View {
        List {
            Section {
                VStack(spacing: 10) {
                    Image("Logo")
                        .resizable()
                        .scaledToFit()
                        .frame(width: 84, height: 84)
                        .clipShape(RoundedRectangle(cornerRadius: 18))
                    Text("Simple Live")
                        .font(.title2.weight(.semibold))
                    Text("版本 \(app.updates.versionName) (\(app.updates.buildNumber))")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity)
                .padding(.vertical, 16)
            }

            #if ENABLE_GITHUB_UPDATE_CHECK
            Section("版本更新") {
                Button {
                    app.updates.check(manual: true)
                } label: {
                    HStack {
                        Label("检查更新", systemImage: "arrow.triangle.2.circlepath")
                            .foregroundStyle(.primary)
                        Spacer()
                        if app.updates.state.checking {
                            ProgressView()
                        } else if let status = app.updates.state.status {
                            Text(status)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                }
                .disabled(app.updates.state.checking)

                if let page = app.updates.state.releasePage {
                    Link(destination: page) {
                        Label("打开发布页", systemImage: "arrow.up.right.square")
                    }
                }

                Toggle("启动时自动检查更新", isOn: Binding(
                    get: { app.settings.autoCheckUpdate },
                    set: { app.settings.autoCheckUpdate = $0 }
                ))
            }
            #endif

            Section("开源信息") {
                NavigationLink {
                    LicensesView()
                } label: {
                    Label {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("开源许可")
                            Text("GPL-3.0-only 和第三方声明")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    } icon: {
                        Image(systemName: "doc.text")
                    }
                }

                if let url = URL(string: "https://github.com/xiaoyaocz/simple_live_desktop") {
                    Link(destination: url) {
                        Label("开源主页", systemImage: "chevron.left.forwardslash.chevron.right")
                    }
                }
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("关于")
        .navigationBarTitleDisplayMode(.inline)
    }
}

public struct LicensesView: View {
    @State private var noticesText = ""
    @State private var licenseText = ""

    public var body: some View {
        List {
            if !noticesText.isEmpty {
                NavigationLink("第三方声明") {
                    ScrollView {
                        Text(noticesText)
                            .font(.system(.caption, design: .monospaced))
                            .padding()
                    }
                    .navigationTitle("第三方声明")
                    .navigationBarTitleDisplayMode(.inline)
                }
            }
            if !licenseText.isEmpty {
                NavigationLink("GPL-3.0-only 正文") {
                    ScrollView {
                        Text(licenseText)
                            .font(.system(.caption, design: .monospaced))
                            .padding()
                    }
                    .navigationTitle("GPL-3.0-only")
                    .navigationBarTitleDisplayMode(.inline)
                }
            }
            if noticesText.isEmpty && licenseText.isEmpty {
                Text("随包许可文件暂未生成。")
                    .foregroundStyle(.secondary)
            }
        }
        .navigationTitle("开源许可")
        .navigationBarTitleDisplayMode(.inline)
        .onAppear {
            if let url = Bundle.main.url(forResource: "THIRD_PARTY_NOTICES", withExtension: "md", subdirectory: "licenses") {
                noticesText = (try? String(contentsOf: url, encoding: .utf8)) ?? ""
            }
            if let url = Bundle.main.url(forResource: "LICENSE", withExtension: nil, subdirectory: "licenses") {
                licenseText = (try? String(contentsOf: url, encoding: .utf8)) ?? ""
            }
        }
    }
}
