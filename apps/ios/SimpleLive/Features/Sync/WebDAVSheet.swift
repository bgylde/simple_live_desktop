import SwiftUI

public struct WebDAVSheet: View {
    @Bindable var app: AppContainer
    let onRestorePreview: (ImportSummary) -> Void
    @Environment(\.dismiss) private var dismiss

    @State private var address = ""
    @State private var username = ""
    @State private var password = ""
    @State private var busy = false
    @State private var errorMessage: String?
    @State private var confirmOverwritePush: Bool?
    @State private var confirmClear = false
    @State private var legacyConfirmNote: String?
    @State private var pendingLegacyMode: DavSyncModeFfi?
    @State private var showZipExporter = false
    @State private var exportDoc: ZipExportDocument?
    @State private var requestSlot = RequestSlot()

    public var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("HTTPS 地址或内网 HTTP（如 http://192.168.1.10:5244）", text: $address)
                        .keyboardType(.URL)
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.never)
                    TextField("用户名（匿名留空）", text: $username)
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.never)
                    SecureField("密码（加密保存在本机钥匙串）", text: $password)
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.never)
                } footer: {
                    Text("支持 HTTPS 地址或局域网内网 HTTP 地址（不含账号、查询参数或片段）。根目录默认读写 simple_live_app/backup.zip。")
                }

                Section {
                    Button {
                        testAndSave()
                    } label: {
                        HStack {
                            Spacer()
                            if busy { ProgressView() }
                            Text("测试并保存")
                            Spacer()
                        }
                    }
                    .disabled(busy || address.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }

                if app.settings.davConfigured {
                    Section("同步与高级操作") {
                        Button("立即双向同步") {
                            runSync(mode: .bidirectional, allowLegacyExtras: false)
                        }
                        .disabled(busy)

                        Button("用本机覆盖云端…", role: .destructive) {
                            confirmOverwritePush = true
                        }
                        .disabled(busy)

                        Button("用云端覆盖本机…", role: .destructive) {
                            confirmOverwritePush = false
                        }
                        .disabled(busy)

                        Button("另存远端列表 ZIP") {
                            downloadRemoteZip()
                        }
                        .disabled(busy)

                        Button("清除本机 WebDAV 配置…", role: .destructive) {
                            confirmClear = true
                        }
                        .disabled(busy)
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
            .navigationTitle("配置 WebDAV")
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
            .alert(
                confirmOverwritePush == true ? "用本机覆盖云端？" : "用云端覆盖本机？",
                isPresented: Binding(
                    get: { confirmOverwritePush != nil },
                    set: { if !$0 { confirmOverwritePush = nil } }
                )
            ) {
                Button("取消", role: .cancel) { confirmOverwritePush = nil }
                Button("确认覆盖", role: .destructive) {
                    let push = confirmOverwritePush == true
                    confirmOverwritePush = nil
                    runSync(mode: push ? .pushOverwrite : .pullOverwrite, allowLegacyExtras: true)
                }
            } message: {
                Text(confirmOverwritePush == true
                     ? "远端备份将被替换为本机当前数据。"
                     : "本机独有记录将被移除（完成后可撤销）。")
            }
            .alert("旧版备份含额外文件", isPresented: Binding(
                get: { legacyConfirmNote != nil },
                set: { if !$0 { legacyConfirmNote = nil; pendingLegacyMode = nil } }
            )) {
                Button("取消", role: .cancel) {
                    legacyConfirmNote = nil
                    pendingLegacyMode = nil
                }
                Button("继续并升级", role: .destructive) {
                    let mode = pendingLegacyMode ?? .bidirectional
                    legacyConfirmNote = nil
                    pendingLegacyMode = nil
                    runSync(mode: mode, allowLegacyExtras: true)
                }
            } message: {
                Text(legacyConfirmNote ?? "")
            }
            .alert("清除 WebDAV 配置？", isPresented: $confirmClear) {
                Button("取消", role: .cancel) {}
                Button("清除", role: .destructive) {
                    _ = WebDavCredentialStore.clearPassword()
                    app.settings.clearDavConfig()
                    address = ""
                    username = ""
                    password = ""
                    app.notice("已清除 WebDAV 配置")
                    dismiss()
                }
            } message: {
                Text("仅清除本机保存的地址与钥匙串凭据，远端备份不受影响。")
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
            .onAppear {
                if address.isEmpty { address = app.settings.davUrl }
                if username.isEmpty { username = app.settings.davUsername }
            }
            .onDisappear {
                password = ""
                requestSlot.cancel()
            }
        }
    }

    private func testAndSave() {
        let rawAddr = address.trimmingCharacters(in: .whitespacesAndNewlines)
        let user = username.trimmingCharacters(in: .whitespacesAndNewlines)
        if user.isEmpty && !password.isEmpty {
            errorMessage = "匿名访问请同时清空用户名和密码"
            return
        }
        if !user.isEmpty && password.isEmpty {
            errorMessage = "请输入密码"
            return
        }
        let secretInput = Data(password.utf8)
        guard secretInput.count <= 4096 else {
            errorMessage = "密码过长"
            return
        }
        password = ""
        busy = true
        errorMessage = nil

        Task {
            defer { busy = false }
            do {
                let tested = try await requestSlot.run { req -> DavAddressInfo in
                    var secret = secretInput
                    defer {
                        if !secret.isEmpty {
                            secret.resetBytes(in: 0..<secret.count)
                        }
                    }
                    let validated = try req.davValidateAddress(input: rawAddr)
                    let info = try req.davTestConnection(address: validated.normalizedUrl, user: user, password: secret)
                    guard WebDavCredentialStore.savePassword(secret) else {
                        throw LiveError.Storage
                    }
                    return info
                }
                app.settings.saveDavConfig(url: tested.normalizedUrl, username: user, hasPassword: !secretInput.isEmpty)
                address = tested.normalizedUrl
                app.notice(tested.isPlainHttp ? "已保存（内网明文 HTTP）" : "已连接并加密保存 WebDAV 配置")
                dismiss()
            } catch let error as LiveError {
                errorMessage = mapDavError(error)
            } catch {
                errorMessage = "连接失败，请检查地址与凭据"
            }
        }
    }

    private func runSync(mode: DavSyncModeFfi, allowLegacyExtras: Bool) {
        guard app.settings.davConfigured && !busy else { return }
        let url = app.settings.davUrl
        let user = app.settings.davUsername
        let hasPassword = app.settings.davHasPassword
        busy = true
        errorMessage = nil
        Task {
            defer { busy = false }
            do {
                let db = try await app.library.dbHandle()
                let result = try await requestSlot.run { req -> DavSyncResultFfi in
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
                        mode: mode,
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
                    app.notice(report.summary)
                    dismiss()
                case .needsLegacyExtraConfirm(let note):
                    pendingLegacyMode = mode
                    legacyConfirmNote = note
                }
            } catch let error as LiveError {
                errorMessage = mapDavError(error)
            } catch {
                errorMessage = "同步未完成，请检查网络和凭据"
            }
        }
    }

    private func downloadRemoteZip() {
        guard app.settings.davConfigured && !busy else { return }
        let url = app.settings.davUrl
        let user = app.settings.davUsername
        let hasPassword = app.settings.davHasPassword
        busy = true
        errorMessage = nil
        Task {
            defer { busy = false }
            do {
                let data = try await requestSlot.run { req -> Data in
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
                    let backup = try req.davDownloadZip(address: url, user: user, password: secret)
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
        }
    }

    private func mapDavError(_ error: LiveError) -> String {
        switch error {
        case .InvalidInput: return "请填写 HTTPS 地址或内网局域网 HTTP 地址（如 http://192.168.x.x），不含账号、查询参数或片段"
        case .Forbidden: return "服务拒绝访问或要求重定向，请核对最终地址与凭据"
        case .Expired: return "远端版本发生冲突，请重试"
        case .Malformed: return "文件格式不兼容或过大（列表上限 8 MiB，备份上限 32 MiB）"
        case .Storage: return "无法读取或保存钥匙串凭据"
        default: return "操作未完成，请检查连接和凭据"
        }
    }
}
