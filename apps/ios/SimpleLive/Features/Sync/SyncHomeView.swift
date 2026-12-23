import SwiftUI
import UniformTypeIdentifiers

public struct SyncHomeView: View {
    @Bindable var app: AppContainer

    @State private var showScanner = false
    @State private var scannedAddress: String?
    @State private var showLocalSync = false
    @State private var showWebDAV = false
    @State private var showUndoConfirm = false
    @State private var davBusy = false
    @State private var legacyConfirmNote: String?
    @State private var lastSyncBanner: (text: String, canUndo: Bool)?
    @State private var davSlot = RequestSlot()

    @State private var showZipExporter = false
    @State private var exportDocument: ZipExportDocument?
    @State private var showZipImporter = false
    @State private var showJsonTypePicker = false
    @State private var showJsonImporter = false
    @State private var pendingJsonCollection: SyncCollection = .favorites

    @State private var zipImportHandle: ZipImport?
    @State private var zipChoices: [SyncCollection] = []
    @State private var showZipChoiceSheet = false

    @State private var previewSummary: ImportSummary?
    @State private var previewFromZip = false

    public var body: some View {
        List {
            if let banner = lastSyncBanner {
                Section("同步结果") {
                    HStack {
                        Text(banner.text)
                            .font(.subheadline)
                        Spacer()
                        if banner.canUndo {
                            Button("撤销") {
                                Task { await undoLastChange() }
                            }
                            .buttonStyle(.bordered)
                        }
                    }
                }
            }

            Section("局域网同步") {
                NavigationLink {
                    LocalSyncView(app: app, initialAddress: scannedAddress)
                } label: {
                    Label {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("局域网双向同步")
                            Text("一键双向同步关注、分组、历史、屏蔽词、WebDAV 配置与四平台账号")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    } icon: {
                        Image(systemName: "network")
                    }
                }
            }

            Section("WebDAV 云同步") {
                if !app.settings.davConfigured {
                    Button {
                        showWebDAV = true
                    } label: {
                        Label {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("配置 WebDAV")
                                    .foregroundStyle(.primary)
                                Text("支持 HTTPS 或内网 HTTP（如 http://192.168.1.10:5244），凭据保存在钥匙串")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        } icon: {
                            Image(systemName: "icloud")
                        }
                    }
                } else {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(app.settings.davUrl)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                        if app.settings.davIsPlainHttp {
                            Text("内网 HTTP 明文传输，仅建议在可信局域网内使用")
                                .font(.caption2)
                                .foregroundStyle(.orange)
                        }
                        Text("上次同步：\(formatLastSync())")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        HStack(spacing: 10) {
                            Button {
                                runWebDavSync(allowLegacyExtras: false)
                            } label: {
                                HStack(spacing: 6) {
                                    if davBusy { ProgressView().controlSize(.small) }
                                    Text("立即双向同步")
                                }
                            }
                            .buttonStyle(.borderedProminent)
                            .disabled(davBusy)

                            Button("配置与更多") {
                                showWebDAV = true
                            }
                            .buttonStyle(.bordered)
                            .disabled(davBusy)
                        }
                        .padding(.top, 2)
                    }
                    .padding(.vertical, 4)

                    Toggle("启动时自动同步", isOn: Binding(
                        get: { app.settings.davAutoOnStart },
                        set: { app.settings.davAutoOnStart = $0 }
                    ))
                    Toggle("变更后自动同步", isOn: Binding(
                        get: { app.settings.davAutoOnChange },
                        set: { app.settings.davAutoOnChange = $0 }
                    ))
                }
            }

            Section("本机文件") {
                Button { prepareZipExport() } label: {
                    Label("导出列表备份（ZIP）", systemImage: "archivebox")
                        .foregroundStyle(.primary)
                }
                Button { showZipImporter = true } label: {
                    Label("导入 ZIP 备份（一键合并）", systemImage: "doc.zipper")
                        .foregroundStyle(.primary)
                }
                Button { showJsonTypePicker = true } label: {
                    Label("从 JSON 导入单个列表", systemImage: "doc.text")
                        .foregroundStyle(.primary)
                }
                Button { showUndoConfirm = true } label: {
                    Label("撤销上次同步或导入", systemImage: "arrow.uturn.backward")
                        .foregroundStyle(.primary)
                }
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("数据同步")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button { showScanner = true } label: {
                    Label("扫一扫", systemImage: "qrcode.viewfinder")
                }
            }
        }
        .navigationDestination(isPresented: $showLocalSync) {
            LocalSyncView(app: app, initialAddress: scannedAddress)
        }
        .sheet(isPresented: $showScanner) {
            QRScannerSheet { code in
                showScanner = false
                if let ip = FormattingHelpers.parseLanAddress(code) {
                    scannedAddress = ip
                    showLocalSync = true
                } else {
                    app.notice("未识别到有效的局域网同步地址")
                }
            }
        }
        .sheet(isPresented: $showWebDAV) {
            WebDAVSheet(app: app) { summary in
                previewFromZip = false
                previewSummary = summary
            }
        }
        .fileExporter(
            isPresented: $showZipExporter,
            document: exportDocument,
            contentType: .zip,
            defaultFilename: "simple_live_backup"
        ) { result in
            exportDocument = nil
            switch result {
            case .success: app.notice("已导出列表备份")
            case .failure: app.notice("导出失败，请检查存储空间")
            }
        }
        .fileImporter(isPresented: $showZipImporter, allowedContentTypes: [.zip]) { result in
            handleZipImport(result)
        }
        .fileImporter(isPresented: $showJsonImporter, allowedContentTypes: [.json, .plainText]) { result in
            handleJsonImport(result, collection: pendingJsonCollection)
        }
        .confirmationDialog("选择要导入的列表类型", isPresented: $showJsonTypePicker) {
            ForEach(SyncCollection.allCases, id: \.self) { kind in
                Button(kind.displayTitle) {
                    pendingJsonCollection = kind
                    showJsonImporter = true
                }
            }
            Button("取消", role: .cancel) {}
        }
        .confirmationDialog("ZIP 备份 · 跳过账号和设置", isPresented: $showZipChoiceSheet) {
            Button("一键合并全部（推荐，可一次撤销）") {
                applyZipAll()
            }
            ForEach(zipChoices, id: \.self) { kind in
                Button("仅预览\(kind.displayTitle)") {
                    previewZipList(kind)
                }
            }
            Button("取消", role: .cancel) { zipImportHandle = nil }
        }
        .sheet(item: Binding(
            get: { previewSummary.map { SummaryWrapper(summary: $0) } },
            set: { if $0 == nil { previewSummary = nil } }
        )) { wrapper in
            ImportPreviewSheet(app: app, summary: wrapper.summary, fromZip: previewFromZip) {
                previewSummary = nil
            }
        }
        .alert("旧版备份含额外文件", isPresented: Binding(
            get: { legacyConfirmNote != nil },
            set: { if !$0 { legacyConfirmNote = nil } }
        )) {
            Button("取消", role: .cancel) { legacyConfirmNote = nil }
            Button("继续并升级", role: .destructive) {
                legacyConfirmNote = nil
                runWebDavSync(allowLegacyExtras: true)
            }
        } message: {
            Text(legacyConfirmNote ?? "")
        }
        .alert("撤销上次同步或导入？", isPresented: $showUndoConfirm) {
            Button("取消", role: .cancel) {}
            Button("撤销") {
                Task { await undoLastChange() }
            }
        } message: {
            Text("恢复最近一次同步或列表导入前的本机状态。")
        }
        .onDisappear { davSlot.cancel() }
    }

    private func formatLastSync() -> String {
        guard app.settings.davLastSyncAt > 0 else { return "暂无" }
        let formatter = DateFormatter()
        formatter.dateStyle = .short
        formatter.timeStyle = .short
        let time = formatter.string(from: Date(timeIntervalSince1970: app.settings.davLastSyncAt))
        let summary = app.settings.davLastSyncSummary
        return summary.isEmpty ? time : "\(time) · \(summary)"
    }

    private func undoLastChange() async {
        do {
            let count = try await app.library.undo()
            lastSyncBanner = nil
            if count > 0 { app.markFollowChanged() }
            app.notice(count == 0 ? "没有可恢复的记录" : "已还原 \(count) 项")
        } catch {
            app.notice(error.userFacingMessage)
        }
    }

    private func runWebDavSync(allowLegacyExtras: Bool) {
        guard app.settings.davConfigured && !davBusy else { return }
        let url = app.settings.davUrl
        let user = app.settings.davUsername
        let hasPassword = app.settings.davHasPassword
        davBusy = true
        Task {
            defer { davBusy = false }
            do {
                let db = try await app.library.dbHandle()
                let result = try await davSlot.run { req -> DavSyncResultFfi in
                    var secret: Data
                    if hasPassword {
                        guard let loaded = WebDavCredentialStore.loadPassword() else {
                            throw LiveError.Storage
                        }
                        secret = loaded
                    } else {
                        secret = Data()
                    }
                    defer {
                        if !secret.isEmpty {
                            secret.resetBytes(in: 0..<secret.count)
                        }
                    }
                    return try req.davSync(
                        library: db,
                        address: url,
                        user: user,
                        password: secret,
                        mode: .bidirectional,
                        allowReplaceLegacyExtras: allowLegacyExtras,
                        singleCollection: nil
                    )
                }
                switch result {
                case .synced(let report):
                    app.settings.recordDavSync(
                        summary: report.summary,
                        remoteChanged: report.remoteChanged,
                        localChanged: report.localChanged
                    )
                    if report.localChanged { app.markFollowChanged() }
                    lastSyncBanner = (report.summary, report.localChanged)
                    app.notice(report.summary)
                case .needsLegacyExtraConfirm(let note):
                    legacyConfirmNote = note
                }
            } catch let error as LiveError {
                app.notice(mapDavSyncError(error))
            } catch {
                app.notice("同步未完成，请检查网络和凭据")
            }
        }
    }

    private func mapDavSyncError(_ error: LiveError) -> String {
        switch error {
        case .InvalidInput: return "请检查 HTTPS 或内网 HTTP 地址配置"
        case .Forbidden: return "服务拒绝访问或要求重定向，请核对地址与凭据"
        case .Expired: return "远端版本冲突，请重试"
        case .Malformed: return "备份格式不兼容或超过大小限制"
        case .Storage: return "无法读取钥匙串密码，请重新配置 WebDAV"
        default: return "同步未完成，请检查网络和凭据"
        }
    }

    private func prepareZipExport() {
        Task {
            do {
                let data = try await app.library.withLibrary { db in
                    let backup = try db.listBackup()
                    var out = Data()
                    while true {
                        let chunk = try backup.readChunk()
                        if chunk.isEmpty { break }
                        out.append(chunk)
                    }
                    return out
                }
                exportDocument = ZipExportDocument(data: data)
                showZipExporter = true
            } catch {
                app.notice("无法打包列表备份")
            }
        }
    }

    private func handleZipImport(_ result: Result<URL, Error>) {
        guard case .success(let url) = result else { return }
        Task {
            let accessed = url.startAccessingSecurityScopedResource()
            defer { if accessed { url.stopAccessingSecurityScopedResource() } }
            do {
                let data = try Data(contentsOf: url)
                let (archive, choices) = try await FFIWork.run {
                    let imp = ZipImport()
                    var offset = 0
                    let step = 64 * 1024
                    while offset < data.count {
                        let end = min(offset + step, data.count)
                        try imp.append(chunk: data.subdata(in: offset..<end))
                        offset = end
                    }
                    return (imp, try imp.finish())
                }
                if choices.isEmpty {
                    app.notice("备份中没有可识别的列表")
                    return
                }
                zipImportHandle = archive
                zipChoices = choices
                showZipChoiceSheet = true
            } catch {
                app.notice("无法读取 ZIP，请检查备份格式和大小（上限 32 MiB）")
            }
        }
    }

    private func applyZipAll() {
        guard let archive = zipImportHandle else { return }
        zipImportHandle = nil
        Task {
            do {
                let report = try await app.library.withLibrary { db in
                    try archive.applyAll(library: db, overlay: false)
                }
                if report.localChanged { app.markFollowChanged() }
                lastSyncBanner = (report.summary, report.localChanged)
                app.notice(report.summary)
            } catch {
                app.notice("ZIP 合并失败，未写入")
            }
        }
    }

    private func previewZipList(_ collection: SyncCollection) {
        guard let archive = zipImportHandle else { return }
        zipImportHandle = nil
        Task {
            do {
                let summary = try await app.library.withLibrary { db in
                    try archive.preview(library: db, collection: collection)
                }
                previewFromZip = true
                previewSummary = summary
            } catch {
                app.notice("所选列表格式无效，未写入")
            }
        }
    }

    private func handleJsonImport(_ result: Result<URL, Error>, collection: SyncCollection) {
        guard case .success(let url) = result else { return }
        Task {
            let accessed = url.startAccessingSecurityScopedResource()
            defer { if accessed { url.stopAccessingSecurityScopedResource() } }
            do {
                let data = try Data(contentsOf: url)
                guard data.count <= 8 * 1024 * 1024 else {
                    app.notice("JSON 列表超过 8 MiB")
                    return
                }
                let summary = try await app.library.withLibrary { db in
                    try db.preview(collection: collection, data: data)
                }
                previewFromZip = false
                previewSummary = summary
            } catch {
                app.notice("无法读取列表，请检查 JSON 格式和大小")
            }
        }
    }
}

public struct ZipExportDocument: FileDocument {
    public static var readableContentTypes: [UTType] { [.zip] }
    public var data: Data

    public init(data: Data) { self.data = data }

    public init(configuration: ReadConfiguration) throws {
        self.data = configuration.file.regularFileContents ?? Data()
    }

    public func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: data)
    }
}

public typealias SyncCollection = SimpleLive.Collection

extension SyncCollection: CaseIterable {
    public static var allCases: [SyncCollection] { [.favorites, .history, .keywords, .tags] }

    public var displayTitle: String {
        switch self {
        case .favorites: return "关注列表"
        case .history: return "观看记录"
        case .keywords: return "弹幕屏蔽词"
        case .tags: return "关注分组"
        }
    }
}

struct SummaryWrapper: Identifiable {
    let id = UUID()
    let summary: ImportSummary
}
