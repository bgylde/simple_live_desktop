import SwiftUI
import UniformTypeIdentifiers

public struct OtherSettingsView: View {
    @Bindable var app: AppContainer

    @State private var showResetConfirm = false
    @State private var showExportProfile = false
    @State private var profileDoc: JsonDocumentFile?
    @State private var showImportProfile = false
    @State private var pendingProfile: ProfileDocument?
    @State private var selectedParts: Set<ProfilePart> = []
    @State private var includeWords = true

    @State private var logLines: [String] = []
    @State private var showLogViewer = false
    @State private var showLogExport = false
    @State private var logDoc: PlainTextDocument?
    @State private var showClearLogConfirm = false

    public var body: some View {
        Form {
            Section {
                Button { exportProfile() } label: {
                    Label("导出配置", systemImage: "square.and.arrow.up")
                        .foregroundStyle(.primary)
                }
                Button { showImportProfile = true } label: {
                    Label("导入配置", systemImage: "square.and.arrow.down")
                        .foregroundStyle(.primary)
                }
                Button(role: .destructive) { showResetConfirm = true } label: {
                    Label("重置配置", systemImage: "arrow.counterclockwise")
                }
            } header: {
                Text("配置管理")
            } footer: {
                Text("配置包含外观、导航、直播、关注及弹幕偏好和普通屏蔽词。账号、连接信息、正则、日志和后台听直播开关不参与导入导出。")
            }

            Section {
                Toggle("开启日志记录", isOn: Binding(
                    get: { app.settings.diagnosticsEnabled },
                    set: { app.diagnostics.setEnabled($0) }
                ))
                Button("查看日志（\(logLines.count) 条）") {
                    Task {
                        logLines = (await app.diagnostics.readLines()) ?? []
                        showLogViewer = true
                    }
                }
                .disabled(logLines.isEmpty)
                Button("导出日志") {
                    let content = logLines.joined(separator: "\n")
                    logDoc = PlainTextDocument(text: content)
                    showLogExport = true
                }
                .disabled(logLines.isEmpty)
                Button("清空日志", role: .destructive) {
                    showClearLogConfirm = true
                }
                .disabled(logLines.isEmpty)
            } header: {
                Text("日志记录")
            } footer: {
                Text("仅在本机记录时间、版本、播放状态、重试次数及解码和故障分类，最多保留两份 64 KiB 日志。")
            }

            #if SIMPLE_LIVE_DEBUG_DEMO
            Section("离线播放测试（Debug）") {
                Button { app.openDemo("demo.flv") } label: {
                    Label("本地播放测试 · FLV", systemImage: "play.circle")
                }
                Button { app.openDemo("demo.ts") } label: {
                    Label("本地播放测试 · MPEG-TS", systemImage: "play.circle")
                }
            }
            #endif
        }
        .navigationTitle("其他设置")
        .navigationBarTitleDisplayMode(.inline)
        .task {
            logLines = (await app.diagnostics.readLines()) ?? []
        }
        .fileExporter(
            isPresented: $showExportProfile,
            document: profileDoc,
            contentType: .json,
            defaultFilename: "simple_live_config"
        ) { result in
            profileDoc = nil
            if case .success = result { app.notice("已导出配置") }
        }
        .fileImporter(isPresented: $showImportProfile, allowedContentTypes: [.json, .plainText]) { result in
            guard case .success(let url) = result else { return }
            let accessed = url.startAccessingSecurityScopedResource()
            defer { if accessed { url.stopAccessingSecurityScopedResource() } }
            do {
                let data = try Data(contentsOf: url)
                let doc = try ProfileDocument.read(data: data)
                pendingProfile = doc
                selectedParts = Set(doc.parts.keys)
                includeWords = !doc.words.isEmpty
            } catch {
                app.notice("请选择不超过 256 KiB 的 Simple Live v1 JSON 配置")
            }
        }
        .sheet(isPresented: Binding(
            get: { pendingProfile != nil },
            set: { if !$0 { pendingProfile = nil } }
        )) {
            if let doc = pendingProfile {
                NavigationStack {
                    List {
                        Section {
                            if doc.platform != "ios" {
                                Text("配置来自 \(doc.platform)，与本机平台不同。")
                                    .font(.caption)
                                    .foregroundStyle(.orange)
                            }
                            Text("识别 \(doc.count) 项兼容设置，跳过 \(doc.skipped) 项。请选择要导入的内容。")
                                .font(.footnote)
                        }
                        Section("设置模块") {
                            ForEach(ProfilePart.allCases) { part in
                                if let count = doc.parts[part] {
                                    Toggle("\(part.title)（\(count) 项）", isOn: Binding(
                                        get: { selectedParts.contains(part) },
                                        set: { enabled in
                                            if enabled { selectedParts.insert(part) } else { selectedParts.remove(part) }
                                        }
                                    ))
                                }
                            }
                            if !doc.words.isEmpty {
                                Toggle("合并普通屏蔽词（\(doc.words.count) 项）", isOn: $includeWords)
                            }
                        }
                    }
                    .navigationTitle("配置导入预览")
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .cancellationAction) {
                            Button("取消") { pendingProfile = nil }
                        }
                        ToolbarItem(placement: .confirmationAction) {
                            Button("确认导入") {
                                applyProfile(doc)
                            }
                            .disabled(selectedParts.isEmpty && !includeWords)
                        }
                    }
                }
            }
        }
        .sheet(isPresented: $showLogViewer) {
            NavigationStack {
                List(Array(logLines.reversed().enumerated()), id: \.offset) { _, line in
                    Text(line)
                        .font(.system(.caption2, design: .monospaced))
                }
                .navigationTitle("播放日志")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("关闭") { showLogViewer = false }
                    }
                }
            }
        }
        .fileExporter(
            isPresented: $showLogExport,
            document: logDoc,
            contentType: .plainText,
            defaultFilename: "SimpleLive-\(Int(Date().timeIntervalSince1970)).log"
        ) { result in
            logDoc = nil
            if case .success = result { app.notice("已导出播放日志") }
        }
        .alert("重置配置？", isPresented: $showResetConfirm) {
            Button("取消", role: .cancel) {}
            Button("重置", role: .destructive) {
                app.settings.resetProfile()
                app.notice("已恢复默认配置")
            }
        } message: {
            Text("将恢复默认外观、导航、直播、弹幕和关注设置，关闭自动后台听直播和日志记录。保留账号、关注、历史和屏蔽规则。")
        }
        .alert("清空日志？", isPresented: $showClearLogConfirm) {
            Button("取消", role: .cancel) {}
            Button("清空", role: .destructive) {
                Task {
                    let ok = await app.diagnostics.clear()
                    logLines = (await app.diagnostics.readLines()) ?? []
                    app.notice(ok ? "日志已清空" : "未能清空全部日志")
                }
            }
        } message: {
            Text("将删除本机保存的全部播放日志。")
        }
    }

    private func exportProfile() {
        Task {
            do {
                let words = try await app.library.keywords()
                let data = try ProfileDocument.export(settings: app.settings, words: words)
                profileDoc = JsonDocumentFile(data: data)
                showExportProfile = true
            } catch {
                app.notice("导出配置失败")
            }
        }
    }

    private func applyProfile(_ doc: ProfileDocument) {
        let parts = selectedParts
        let mergeWords = includeWords && !doc.words.isEmpty
        pendingProfile = nil
        Task {
            do {
                if mergeWords {
                    let payload = try JSONSerialization.data(withJSONObject: doc.words)
                    try await app.library.withLibrary { db in
                        let summary = try db.preview(collection: .keywords, data: payload)
                        if summary.canMerge && summary.hasMergeChanges {
                            _ = try db.merge(plan: summary.plan)
                        }
                    }
                }
                doc.apply(to: app.settings, selected: parts)
                app.notice("已导入配置")
            } catch {
                app.notice("导入失败，请重新预览")
            }
        }
    }
}

private struct JsonDocumentFile: FileDocument {
    static var readableContentTypes: [UTType] { [.json] }
    var data: Data
    init(data: Data) { self.data = data }
    init(configuration: ReadConfiguration) throws { data = configuration.file.regularFileContents ?? Data() }
    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper { FileWrapper(regularFileWithContents: data) }
}

private struct PlainTextDocument: FileDocument {
    static var readableContentTypes: [UTType] { [.plainText] }
    var text: String
    init(text: String) { self.text = text }
    init(configuration: ReadConfiguration) throws {
        text = String(data: configuration.file.regularFileContents ?? Data(), encoding: .utf8) ?? ""
    }
    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: Data(text.utf8))
    }
}
