import SwiftUI
import UniformTypeIdentifiers

private extension LibraryFile {
    var type: UTType { self == .archive ? .zip : .json }
}

/// 只用于导出。导入不走 FileDocument，以便在分配完整文件之前检查大小。
private struct ExportDocument: FileDocument {
    static let readableContentTypes: [UTType] = [.json, .zip]
    let bytes: Data

    init(bytes: Data) { self.bytes = bytes }
    init(configuration: ReadConfiguration) throws { throw LibraryFile.Problem.unreadable }
    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: bytes)
    }
}

private struct ImportReviewRows: View {
    let rows: [Int32]
    @State private var number = 1

    var body: some View {
        let page = ImportReviewPage(rows, page: number)
        DisclosureGroup("待核对的来源序号（\(rows.count) 条）") {
            Text("序号从 1 开始。请核对来源列表中对应记录的站点和房号后再导入。")
            if page.total > 1 {
                HStack {
                    Button("上一页") { number = page.number - 1 }.disabled(page.number == 1)
                    Spacer()
                    Text("第 \(page.number) / \(page.total) 页")
                    Spacer()
                    Button("下一页") { number = page.number + 1 }.disabled(page.number == page.total)
                }
                .buttonStyle(.borderless)
                if page.total > 8 {
                    Slider(value: Binding(get: { Double(page.number) }, set: { number = Int($0.rounded()) }),
                           in: 1...Double(page.total), step: 1)
                        .accessibilityLabel("跳转到指定页")
                        .accessibilityValue("第 \(page.number) 页")
                }
            }
            Text(verbatim: page.rows.map { String($0) }.joined(separator: "、"))
                .monospacedDigit()
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

@MainActor
struct LibraryFilesView: View {
    private enum Stage {
        case ready
        case reading(String)
        case lists(ZipImport, [Collection])
        case review(ImportSummary)
        case writing
    }

    private enum ResultStep {
        case lists(ZipImport, [Collection])
        case review(ImportSummary)
        case export(Data)
        case undo(UInt64)
        case finished(String)
    }

    private struct Confirmation: Identifiable {
        let id: UUID
        let change: RoomStore.Change
        let title: String
        let message: String
        let action: String
    }

    @Environment(\.scenePhase) private var phase
    @State private var format = LibraryFile.archive
    @State private var stage = Stage.ready
    @State private var job: Task<Void, Never>?
    @State private var generation = UUID()
    @State private var picking = false
    @State private var output: ExportDocument?
    @State private var confirmation: Confirmation?
    @State private var message: String?

    private var writing: Bool {
        if case .writing = stage { return true }
        return false
    }

    var body: some View {
        let token = generation
        let selection = format
        Form {
            switch stage {
            case .ready: actions
            case let .reading(text):
                ProgressView(text)
                cancelButton
            case let .lists(zip, lists):
                Section("选择要预览的列表") {
                    ForEach(lists, id: \.self) { list in
                        Button(list.listName) {
                            guard token == generation else { return }
                            run("正在预览…") {
                                .review(try await RoomStore.shared.preview(list, archive: zip))
                            }
                        }
                    }
                }
                Text("每次只导入一张表。账号、设置及其他文件都会跳过。")
                cancelButton
            case let .review(summary): review(summary, token: token)
            case .writing: ProgressView("正在更新本机列表…")
            }
        }
        .navigationTitle("导入与导出")
        .navigationBarBackButtonHidden(writing)
        .fileImporter(isPresented: $picking, allowedContentTypes: [selection.type]) { result in
            guard generation == token, phase != .background, case .ready = stage else { return }
            switch result {
            case let .success(url): load(url, as: selection)
            case .failure: message = "未读取文件，请检查文件权限后重试。"
            }
        }
        .fileExporter(isPresented: Binding(get: { output != nil }, set: { presented in
            if !presented && generation == token { output = nil }
        }), document: output, contentType: selection.type, defaultFilename: selection.filename) { result in
            guard generation == token, phase != .background else { return }
            output = nil
            switch result {
            case .success: message = "已导出\(selection.title)。"
            case .failure: message = "未能保存文件，请检查目标位置和可用空间。"
            }
        }
        .alert(item: $confirmation) { item in
            Alert(title: Text(item.title), message: Text(item.message),
                primaryButton: .destructive(Text(item.action)) { commit(item) },
                secondaryButton: .cancel(Text("取消")))
        }
        .onDisappear { discard() }
        .onChange(of: phase) { value in
            if value == .background && !writing { discard() }
        }
    }

    @ViewBuilder private var actions: some View {
        if let message { Section { Text(message) } }
        Section("文件格式") {
            Picker("列表", selection: $format) {
                ForEach(LibraryFile.choices, id: \.self) { item in Text(item.title).tag(item) }
            }
            if format == .archive {
                Text("ZIP 最多 32 MiB。导入时从备份中选一张表，导出时包含关注、分组、历史和普通屏蔽词。")
            } else if format == .json(.keywords) {
                Text("普通屏蔽词使用 UTF-8 字符串数组，最多 64 KiB、256 个词，每个词最多 64 个 UTF-16 单元。导入后用于直播聊天与屏幕弹幕。")
            } else {
                Text("请选择对应列表的 UTF-8 JSON 数组。单表最多 8 MiB。")
            }
        }
        Section {
            Button { generation = UUID(); message = nil; picking = true } label: {
                Label("选择文件并预览", systemImage: "square.and.arrow.down")
            }
            Button {
                let selected = format
                run("正在准备导出…") { .export(try await selected.export()) }
            } label: {
                Label("导出\(format.title)", systemImage: "square.and.arrow.up")
            }
        } footer: {
            Text("跳过账号、设置和正则规则。导出的文件包含个人列表，请保存在可信位置。")
        }
        Section {
            Button("撤销最近一次导入或词表保存…", role: .destructive) {
                run("正在检查撤销记录…") { .undo(await RoomStore.shared.exchangeRevision) }
            }
        } footer: {
            Text("导入和普通屏蔽词保存共用一个撤销记录。之后单独编辑过的条目会保留。")
        }
    }

    private var cancelButton: some View {
        Button("取消", role: .cancel) { discard() }
    }

    private func replacementImpact(_ summary: ImportSummary, count: Int32) -> String {
        switch summary.collection {
        case .tags:
            return "覆盖将移除 \(count) 个分组，只统计整组。来源未列出的成员关系会移除，不会取消关注。"
        case .favorites where (summary.tagCount ?? 0) > 0:
            return "覆盖预计移除 \(count) 项（关注与整组合计，不含成员关系）。" +
                "来源关注表未列出的关注会取消。分组表优先，未列出的关注沿用自带分组，其余未列出的成员关系会移除。"
        case .favorites:
            return "覆盖会取消来源未列出的 \(count) 项关注，并采用来源的添加时间和随附分组。"
        default:
            return "整表覆盖会移除 \(count) 项本机记录，可能替换较新的数据。"
        }
    }

    @ViewBuilder private func review(_ summary: ImportSummary, token: UUID) -> some View {
        let name = summary.collection == .favorites && summary.tagCount != nil ? "关注与分组" : summary.collection.listName
        Section("\(name) · 导入预览") {
            LabeledContent("新增", value: "\(summary.added)")
            LabeledContent(summary.collection == .keywords ? "仅本机有" : "冲突", value: "\(summary.conflicts)")
            if summary.conflicts > 0 && summary.collection != .keywords {
                LabeledContent("合并会更新的冲突项", value: "\(summary.mergeUpdates)")
            }
            LabeledContent("跳过", value: "\(summary.skipped)")
            if let count = summary.tagCount { LabeledContent("来源分组数", value: "\(count)") }
        }
        if summary.skipped > 0 || summary.duplicates > 0 {
            Section("跳过详情") {
                if summary.duplicates > 0 { LabeledContent("来源重复", value: "\(summary.duplicates)") }
                if summary.unchanged > 0 { LabeledContent("内容相同", value: "\(summary.unchanged)") }
                if summary.invalid > 0 { LabeledContent("记录无效", value: "\(summary.invalid)") }
                if summary.unsupported > 0 { LabeledContent("暂不支持", value: "\(summary.unsupported)") }
                if !summary.reviewRows.isEmpty {
                    ImportReviewRows(rows: summary.reviewRows).id(token)
                }
            }
        }
        Section {
            if summary.normalized > 0 {
                Text("已离线识别 \(summary.normalized) 条站点别名或分享链接。")
            }
            switch summary.collection {
            case .favorites:
                Text("合并可更新昵称和随关注附带的分组，保留本机关注时间。")
                if summary.tagCount == nil { Text("独立分组表需另行导入。") }
            case .history:
                Text("合并时保留较新的观看记录。")
                if summary.localTimes > 0 {
                    Text("\(summary.localTimes) 条记录未注明时区，按本地时间比较，保留原值。")
                }
            case .keywords:
                Text("仅包含普通屏蔽词，合并后保留本机已有词。不会导入正则。")
            case .tags:
                Text("合并只调整来源列出的成员，其他成员保留原分组。导入分组不会新增关注。")
            }
            if !summary.canMerge { Text("合并后超过 256 个普通屏蔽词，请先整理。") }
            else if !summary.hasMergeChanges { Text("没有可合并的更改。") }
            else {
                Button("合并到本机…") {
                    guard generation == token else { return }
                    confirmation = Confirmation(id: token, change: .merge(summary.plan),
                        title: "确认合并\(name)？", message: "保留来源未涉及的本机记录。写入后将替换上次的撤销记录。",
                        action: "确认合并")
                }
            }
        }
        if let count = summary.overlayRemovals {
            if summary.hasOverlayChanges {
                let impact = replacementImpact(summary, count: count)
                Section {
                    Button("整表覆盖…", role: .destructive) {
                        guard generation == token else { return }
                        confirmation = Confirmation(id: token, change: .replace(summary.plan),
                            title: "确认覆盖\(name)？",
                            message: impact + "只可撤销最近一次写入。",
                            action: "确认覆盖")
                    }
                } footer: { Text(impact) }
            }
        } else { Text("来源为空或不完整，无法整表覆盖。") }
        cancelButton
    }

    private func load(_ url: URL, as selection: LibraryFile) {
        run("正在读取\(selection.title)…") {
            switch try await selection.load(url) {
            case let .archive(zip, lists): return .lists(zip, lists)
            case let .json(list, data): return .review(try await RoomStore.shared.preview(list, data: data))
            }
        }
    }

    private func commit(_ item: Confirmation) {
        guard generation == item.id, phase != .background else { return }
        run(nil) {
            let count = try await RoomStore.shared.apply(item.change)
            if case .undo = item.change {
                return .finished(count == 0 ? "没有可恢复的记录。" : "已还原 \(count) 项。")
            }
            return .finished(count == 0 ? "没有需要更新的记录。" : "已更新 \(count) 项。")
        }
    }

    private func run(_ activity: String?, operation: @escaping @MainActor () async throws -> ResultStep) {
        guard job == nil, phase != .background else { return }
        let token = UUID()
        generation = token
        message = nil
        stage = activity.map(Stage.reading) ?? .writing
        job = Task { @MainActor in
            do {
                try Task.checkCancellation()
                let next = try await operation()
                guard generation == token, !Task.isCancelled else { return }
                job = nil
                stage = .ready
                switch next {
                case let .lists(zip, lists): stage = .lists(zip, lists)
                case let .review(summary): stage = .review(summary)
                case let .export(bytes): output = ExportDocument(bytes: bytes)
                case let .finished(text): message = text
                case let .undo(revision):
                    confirmation = Confirmation(id: token, change: .undo(revision),
                        title: "撤销最近一次导入或词表保存？", message: "将还原最近一次确认写入的更改。之后单独编辑的记录会保留。",
                        action: "确认撤销")
                }
            } catch {
                guard generation == token, !Task.isCancelled else { return }
                job = nil
                stage = .ready
                if activity == nil { message = "写入失败或本机数据已改变，请检查可用空间并重新预览。" }
                else if case LibraryFile.Problem.tooLarge = error { message = "文件超过当前格式的大小限制。" }
                else if case LibraryFile.Problem.empty = error { message = "文件为空，请重新选择。" }
                else if case LibraryFile.Problem.changed = error { message = "读取期间文件已改变，请重新选择。" }
                else { message = "无法处理文件，请检查文件权限、列表类型、格式及大小。" }
            }
        }
    }

    private func discard() {
        generation = UUID()
        if !writing { job?.cancel() }
        job = nil
        picking = false
        confirmation = nil
        output = nil
        stage = .ready
        message = nil
    }
}
