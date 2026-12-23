import SwiftUI

public struct WebDAVSheet: View {
    @Bindable var app: AppContainer
    let onRestorePreview: (ImportSummary) -> Void
    @Environment(\.dismiss) private var dismiss

    @State private var address = ""
    @State private var username = ""
    @State private var password = ""
    @State private var singleList: SyncCollection = .favorites
    @State private var busy = false
    @State private var errorMessage: String?
    @State private var review: DavReview?
    @State private var confirmUpload = false
    @State private var showZipExporter = false
    @State private var exportDoc: ZipExportDocument?
    @State private var requestSlot = RequestSlot()

    public var body: some View {
        NavigationStack {
            Form {
                if let review {
                    Section("WebDAV 预览") {
                        Text(review.note)
                            .font(.subheadline)
                        if let confirm = review.confirmation {
                            Text(confirm)
                                .font(.caption)
                                .foregroundStyle(.orange)
                            Button("上传本机快照…") { confirmUpload = true }
                                .disabled(busy)
                        }
                    }

                    if !review.choices.isEmpty || review.canSave {
                        Section("下载与恢复") {
                            ForEach(review.choices, id: \.self) { kind in
                                Button("预览恢复\(kind.displayTitle)") {
                                    restoreList(plan: review.plan, collection: kind)
                                }
                                .disabled(busy)
                            }
                            if review.canSave {
                                Button("另存远端列表 ZIP（排除账号和设置）") {
                                    downloadZip(plan: review.plan)
                                }
                                .disabled(busy)
                            }
                        }
                    }

                    Section {
                        Button("重新填写连接信息") {
                            self.review = nil
                        }
                    }
                } else {
                    Section {
                        TextField("HTTPS 根目录、ZIP 或 JSON 地址", text: $address)
                            .keyboardType(.URL)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                        TextField("用户名（匿名留空）", text: $username)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                        SecureField("密码（仅本次使用）", text: $password)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                    } footer: {
                        Text("根目录默认读取 simple_live_app/backup.zip。仅保存操作时间，连接信息只用于本次操作。")
                    }

                    Section("单列表 JSON 类型（ZIP 忽略此项）") {
                        Picker("列表类型", selection: $singleList) {
                            Text("关注列表").tag(SyncCollection.favorites)
                            Text("观看记录").tag(SyncCollection.history)
                            Text("弹幕屏蔽词").tag(SyncCollection.keywords)
                        }
                        .pickerStyle(.segmented)
                    }

                    Section {
                        Button {
                            previewRemote()
                        } label: {
                            HStack {
                                Spacer()
                                if busy { ProgressView() }
                                Text("读取预览")
                                Spacer()
                            }
                        }
                        .disabled(busy || address.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                }

                if let errorMessage {
                    Section {
                        Text(errorMessage)
                            .font(.footnote)
                            .foregroundStyle(.red)
                    }
                }
            }
            .navigationTitle("WebDAV")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("关闭") {
                        password = ""
                        requestSlot.cancel()
                        dismiss()
                    }
                }
            }
            .alert("确认上传预览时的本机数据？", isPresented: $confirmUpload) {
                Button("取消", role: .cancel) {}
                Button("确认上传", role: .destructive) {
                    if let plan = review?.plan {
                        upload(plan: plan)
                    }
                }
            } message: {
                Text("\(review?.confirmation ?? "")\n上传无法在本机撤销，仅在远端版本仍匹配时写入。")
            }
            .fileExporter(
                isPresented: $showZipExporter,
                document: exportDoc,
                contentType: .zip,
                defaultFilename: "remote_backup"
            ) { result in
                exportDoc = nil
                if case .success = result { app.notice("已保存远端列表备份") }
            }
            .onDisappear {
                password = ""
                requestSlot.cancel()
            }
        }
    }

    private func previewRemote() {
        let addr = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard addr.lowercased().hasPrefix("https://") else {
            errorMessage = "请输入 HTTPS 地址，不要带账号、查询参数或片段"
            return
        }
        let user = username
        let secret = Data(password.utf8)
        let selected = singleList
        password = ""
        busy = true
        errorMessage = nil

        Task {
            do {
                let result = try await app.library.withLibrary { db in
                    let req = SiteRequest()
                    return try req.davPreview(
                        library: db,
                        address: addr,
                        user: user,
                        password: secret,
                        collection: selected
                    )
                }
                review = result
            } catch let error as LiveError {
                errorMessage = mapDavError(error)
            } catch {
                errorMessage = "操作未完成，请检查连接并重新预览"
            }
            busy = false
        }
    }

    private func upload(plan: DavPlan) {
        busy = true
        errorMessage = nil
        Task {
            do {
                try await requestSlot.run { req in
                    try req.davUpload(plan: plan)
                }
                app.settings.recordDavTransfer(upload: true)
                app.notice("服务器已确认上传")
                dismiss()
            } catch let error as LiveError {
                if error == .Expired {
                    review = nil
                    errorMessage = "远端已变化或预览已失效，请重新连接预览"
                } else {
                    errorMessage = mapDavError(error)
                }
            } catch {
                errorMessage = "上传未完成，请重新预览"
            }
            busy = false
        }
    }

    private func restoreList(plan: DavPlan, collection: SyncCollection) {
        busy = true
        errorMessage = nil
        Task {
            do {
                let summary = try await app.library.withLibrary { db in
                    try plan.restore(library: db, collection: collection)
                }
                dismiss()
                onRestorePreview(summary)
            } catch let error as LiveError {
                errorMessage = mapDavError(error)
            } catch {
                errorMessage = "无法读取远端列表"
            }
            busy = false
        }
    }

    private func downloadZip(plan: DavPlan) {
        busy = true
        errorMessage = nil
        Task {
            do {
                let data = try await FFIWork.run {
                    let backup = try plan.download()
                    var out = Data()
                    while true {
                        let chunk = try backup.readChunk()
                        if chunk.isEmpty { break }
                        out.append(chunk)
                    }
                    return out
                }
                exportDoc = ZipExportDocument(data: data)
                showZipExporter = true
            } catch let error as LiveError {
                errorMessage = mapDavError(error)
            } catch {
                errorMessage = "无法下载远端备份"
            }
            busy = false
        }
    }

    private func mapDavError(_ error: LiveError) -> String {
        switch error {
        case .InvalidInput: return "请检查 HTTPS 地址与账号。地址不要带账号、查询参数或片段。"
        case .Forbidden: return "服务拒绝访问或要求重定向，请核对最终地址与凭据"
        case .Expired: return "远端已变化或预览已失效，请重新预览"
        case .Malformed: return "文件格式不兼容或过大。列表上限 8 MiB，备份上限 32 MiB。"
        case .Storage: return "本机数据已变化或暂不可用，请重新预览"
        default: return "操作未完成，请检查连接并重新预览"
        }
    }
}
