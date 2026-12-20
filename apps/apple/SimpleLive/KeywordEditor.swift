import SwiftUI

/// 设置与直播间共用本机词表。原文和未确认的修改仅在当前页面保留。
@MainActor
struct KeywordEditor: View {
    private enum Confirmation: Identifiable {
        case save(KeywordEdit)
        case undo(UInt64)

        var id: UInt64 {
            switch self {
            case let .save(edit): return edit.original.revision
            case let .undo(revision): return revision
            }
        }
    }

    @Environment(\.scenePhase) private var phase
    @Environment(\.dismiss) private var dismiss
    @FocusState private var focused: Bool
    @State private var snapshot: KeywordSnapshot?
    @State private var text = ""
    @State private var message: String?
    @State private var generation = UUID()
    @State private var confirmation: Confirmation?
    @State private var canUndo = false
    @State private var reload = false
    @State private var writing = false
    private let sheet: Bool

    init(sheet: Bool = false) { self.sheet = sheet }

    var body: some View {
        Form {
            if let message { Section { Text(message) } }
            if reload {
                Button(snapshot == nil ? "重新读取" : "放弃草稿并重新读取") {
                    generation = UUID()
                }
            }
            if let snapshot {
                Section {
                    TextEditor(text: $text)
                        .frame(minHeight: 200)
                        .focused($focused)
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.never)
                        .accessibilityLabel("每行一个普通屏蔽词")
                        .privacySensitive()
                } header: {
                    Text("已保存 \(snapshot.words.count) / 256 个普通词")
                } footer: {
                    Text("每行一个词，留空可删除。忽略空行和首尾空白，自动去重。每个词最多 64 个 UTF-16 单元。仅按字面匹配，包括 .* 等符号。")
                }
                Section {
                    Button("核对更改…") { review(snapshot) }
                        .disabled(reload)
                    if canUndo && !reload && text.utf8.elementsEqual(snapshot.text.utf8) {
                        Button("撤销本次保存…", role: .destructive) { confirmation = .undo(snapshot.revision) }
                    }
                } footer: {
                    Text("用于直播聊天、付费留言和屏幕弹幕。正则规则不在此编辑。保存后也可以在“导入与导出”中撤销最近一次写入。")
                }
            } else if !reload {
                ProgressView("正在读取普通屏蔽词…")
            }
        }
        .disabled(writing)
        .navigationTitle("普通屏蔽词")
        .navigationBarBackButtonHidden(writing)
        .interactiveDismissDisabled(writing)
        .toolbar {
            if sheet {
                ToolbarItem(placement: .cancellationAction) {
                    Button("关闭") { dismiss() }.disabled(writing)
                }
            }
            ToolbarItem(placement: .confirmationAction) {
                if writing { ProgressView() }
                else if let snapshot {
                    Button("核对") { review(snapshot) }.disabled(reload)
                }
            }
        }
        .task(id: generation) { await load() }
        .alert(item: $confirmation) { action in
            let title: String
            let details: String
            let button: Alert.Button
            switch action {
            case let .save(edit):
                title = edit.words.isEmpty ? "清空全部普通屏蔽词？" : "保存 \(edit.words.count) 个普通屏蔽词？"
                details = "新增 \(edit.added) 个，移除 \(edit.removed) 个，忽略重复 \(edit.duplicates) 个。将替换上次导入或保存的撤销记录。"
                button = edit.removed > 0
                    ? .destructive(Text(edit.words.isEmpty ? "确认清空" : "确认保存")) { commit(action) }
                    : .default(Text("确认保存")) { commit(action) }
            case .undo:
                title = "撤销本次保存？"
                details = "将普通词恢复到本次保存前的内容。"
                button = .destructive(Text("确认撤销")) { commit(action) }
            }
            return Alert(title: Text(title), message: Text(details), primaryButton: button,
                         secondaryButton: .cancel(Text("取消")))
        }
        .onChange(of: phase) { if $0 == .background { confirmation = nil; focused = false } }
    }

    private func load() async {
        message = nil
        reload = false
        canUndo = false
        snapshot = nil
        text = ""
        do {
            let value = try await RoomStore.shared.keywordSnapshot()
            guard !Task.isCancelled else { return }
            snapshot = value
            text = value.text
        } catch {
            guard !Task.isCancelled else { return }
            message = "无法读取词表，请稍后重试。"
            reload = true
        }
    }

    private func review(_ snapshot: KeywordSnapshot) {
        focused = false
        message = nil
        do {
            let edit = try KeywordEdit(text, original: snapshot)
            guard edit.changed else {
                message = "没有新增或移除词。忽略重复 \(edit.duplicates) 个。"
                return
            }
            confirmation = .save(edit)
        } catch let error as KeywordEdit.Problem {
            switch error {
            case let .control(line): message = "第 \(line) 行有制表符或其他控制字符。"
            case let .tooLong(line): message = "第 \(line) 行超过 64 个 UTF-16 单元。"
            case .tooMany: message = "去重后仍超过 256 个普通词。"
            case .tooLarge: message = "输入或编码结果超过 64 KiB。"
            }
        } catch { message = "请检查词表内容。" }
    }

    private func commit(_ action: Confirmation) {
        guard !writing, !reload, phase == .active, snapshot?.revision == action.id else { return }
        writing = true
        Task { @MainActor in
            defer { writing = false }
            do {
                let value: KeywordSnapshot
                switch action {
                case let .save(edit):
                    value = try await RoomStore.shared.saveKeywords(edit)
                    canUndo = true
                    message = "已保存 \(value.words.count) 个普通屏蔽词。"
                case let .undo(revision):
                    let count = try await RoomStore.shared.apply(.undo(revision))
                    value = try await RoomStore.shared.keywordSnapshot()
                    canUndo = false
                    message = count == 0 ? "没有可恢复的内容。" : "已撤销本次保存。"
                }
                snapshot = value
                text = value.text
            } catch LiveError.Expired {
                message = "本机列表已更新，未覆盖其他更改。请重新读取后再编辑。"
                reload = true
            } catch {
                message = "操作未完成，请检查可用空间并重新核对本机词表。"
                reload = true
            }
        }
    }
}
