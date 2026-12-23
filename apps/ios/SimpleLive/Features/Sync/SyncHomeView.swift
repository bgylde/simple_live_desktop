import SwiftUI
import UniformTypeIdentifiers

public struct SyncHomeView: View {
    @Bindable var app: AppContainer

    @State private var showScanner = false
    @State private var scannedAddress: String?
    @State private var showLocalSync = false
    @State private var showWebDAV = false
    @State private var showUndoConfirm = false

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
            Section("局域网同步") {
                NavigationLink {
                    LocalSyncView(app: app, initialAddress: scannedAddress)
                } label: {
                    Label {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("局域网同步")
                            Text("在局域网内同步关注、历史、屏蔽词与哔哩哔哩账号")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    } icon: {
                        Image(systemName: "network")
                    }
                }
            }

            Section("WebDAV") {
                Button {
                    showWebDAV = true
                } label: {
                    Label {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("连接并预览")
                                .foregroundStyle(.primary)
                            Text("上次上传　\(formatTime(app.settings.davLastSent))\n上次恢复　\(formatTime(app.settings.davLastRestored))")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    } icon: {
                        Image(systemName: "icloud")
                    }
                }
            }

            Section("本机文件") {
                Button { prepareZipExport() } label: {
                    Label("导出列表备份（ZIP）", systemImage: "archivebox")
                        .foregroundStyle(.primary)
                }
                Button { showZipImporter = true } label: {
                    Label("从 ZIP 恢复列表", systemImage: "doc.zipper")
                        .foregroundStyle(.primary)
                }
                Button { showJsonTypePicker = true } label: {
                    Label("从 JSON 导入单个列表", systemImage: "doc.text")
                        .foregroundStyle(.primary)
                }
                Button { showUndoConfirm = true } label: {
                    Label("撤销最近一次列表更改", systemImage: "arrow.uturn.backward")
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
        .confirmationDialog("选择要从 ZIP 预览的列表", isPresented: $showZipChoiceSheet) {
            ForEach(zipChoices, id: \.self) { kind in
                Button(kind.displayTitle) {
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
        .alert("撤销最近一次列表更改？", isPresented: $showUndoConfirm) {
            Button("取消", role: .cancel) {}
            Button("撤销") {
                Task {
                    do {
                        let count = try await app.library.undo()
                        if count > 0 { app.markFollowChanged() }
                        app.notice(count == 0 ? "没有可恢复的记录" : "已还原 \(count) 项")
                    } catch {
                        app.notice(error.userFacingMessage)
                    }
                }
            }
        } message: {
            Text("只撤销最近一次导入或屏蔽词保存。之后单独编辑过的记录会保留。")
        }
    }

    private func formatTime(_ timestamp: Double) -> String {
        guard timestamp > 0 else { return "暂无" }
        let formatter = DateFormatter()
        formatter.dateStyle = .short
        formatter.timeStyle = .short
        return formatter.string(from: Date(timeIntervalSince1970: timestamp))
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
