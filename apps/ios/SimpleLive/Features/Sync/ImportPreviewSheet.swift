import SwiftUI

public struct ImportPreviewSheet: View {
    @Bindable var app: AppContainer
    let summary: ImportSummary
    let fromZip: Bool
    let onFinish: () -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var confirmReplace = false
    @State private var busy = false

    public var body: some View {
        let title = (summary.collection == .favorites && summary.tagCount != nil)
            ? "关注与分组"
            : summary.collection.displayTitle

        NavigationStack {
            List {
                Section("来源") {
                    if let sourceIp = summary.sourceIp {
                        Text("来自 \(sourceIp)，请核对发送设备。")
                    } else {
                        Text("来自本机选择的 \(fromZip ? "ZIP 备份" : "JSON 文件")。")
                    }
                    if fromZip && summary.collection == .favorites && summary.tagCount == nil {
                        Text("保留关注自带分组，不附带独立分组表。")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    if summary.requestedOverlay {
                        Text("对方建议覆盖原列表，未自动写入。")
                            .font(.caption)
                            .foregroundStyle(.orange)
                    }
                }

                Section("变更预览") {
                    LabeledContent("新增记录", value: "\(summary.added)")
                    LabeledContent("冲突记录", value: "\(summary.conflicts)")
                    if summary.mergeUpdates > 0 {
                        LabeledContent("合并将更新", value: "\(summary.mergeUpdates)")
                    }
                    if summary.unchanged > 0 {
                        LabeledContent("无变化", value: "\(summary.unchanged)")
                    }
                    if summary.duplicates > 0 {
                        LabeledContent("重复项", value: "\(summary.duplicates)")
                    }
                    if summary.skipped > 0 {
                        LabeledContent("已跳过", value: "\(summary.skipped)")
                    }
                    if summary.invalid > 0 {
                        LabeledContent("无效行", value: "\(summary.invalid)")
                    }
                    if summary.unsupported > 0 {
                        LabeledContent("不支持平台", value: "\(summary.unsupported)")
                    }
                    if let tagCount = summary.tagCount {
                        LabeledContent("分组数", value: "\(tagCount)")
                    }
                    if let removals = summary.overlayRemovals {
                        LabeledContent("覆盖将移除", value: "\(removals)")
                    }
                }

                if !summary.reviewRows.isEmpty {
                    Section("需人工核对的来源行号") {
                        Text(summary.reviewRows.prefix(40).map(String.init).joined(separator: "、"))
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                }

                Section {
                    if summary.canMerge {
                        Button {
                            applyMerge()
                        } label: {
                            HStack {
                                Spacer()
                                if busy { ProgressView() }
                                Text("确认合并")
                                Spacer()
                            }
                        }
                        .disabled(busy || !summary.hasMergeChanges)
                    }
                    if summary.overlayRemovals != nil && summary.hasOverlayChanges {
                        Button("整表覆盖…", role: .destructive) {
                            confirmReplace = true
                        }
                        .disabled(busy)
                    }
                }
            }
            .navigationTitle("\(title) · 导入预览")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("取消") {
                        dismiss()
                        onFinish()
                    }
                }
            }
            .alert("确认覆盖\(title)？", isPresented: $confirmReplace) {
                Button("取消", role: .cancel) {}
                Button("确认覆盖", role: .destructive) {
                    applyReplace()
                }
            } message: {
                Text("将移除本机 \(summary.overlayRemovals ?? 0) 项现有记录并替换为导入内容，可在同步页面撤销最近一次更改。")
            }
        }
    }

    private func applyMerge() {
        busy = true
        let plan = summary.plan
        Task {
            do {
                let updated = try await app.library.withLibrary { db in
                    try db.merge(plan: plan)
                }
                if updated > 0 {
                    app.markFollowChanged()
                    app.settings.recordDavTransfer(upload: false)
                }
                app.notice(updated == 0 ? "没有需要更改的记录" : "已合并更新 \(updated) 项")
                dismiss()
                onFinish()
            } catch {
                app.notice("写入失败或本机数据已改变，请重新预览")
            }
            busy = false
        }
    }

    private func applyReplace() {
        busy = true
        let plan = summary.plan
        Task {
            do {
                let replacement = try plan.prepareReplacement()
                let updated = try await app.library.withLibrary { db in
                    try db.replace(plan: replacement)
                }
                app.markFollowChanged()
                app.settings.recordDavTransfer(upload: false)
                app.notice("已覆盖更新 \(updated) 项")
                dismiss()
                onFinish()
            } catch {
                app.notice("覆盖失败或本机数据已改变，请重新预览")
            }
            busy = false
        }
    }
}
