import SwiftUI

private struct WebLoginSession: Identifiable {
    let id = UUID()
    let site: String
    let siteName: String
    let config: WebLoginConfig
    let qrMode: Bool
}

private struct CookieSheetSession: Identifiable {
    let id = UUID()
    let site: String
    let siteName: String
}

public struct AccountsView: View {
    @Bindable var app: AppContainer

    @State private var busy = false
    @State private var statusText = ""
    @State private var limited = false
    @State private var requestSlot = RequestSlot()

    @State private var optionsSite: PlatformInfo?
    @State private var webSession: WebLoginSession?
    @State private var cookieSession: CookieSheetSession?
    @State private var qrSite: PlatformInfo?
    @State private var qrData: QrCodeData?
    @State private var pollTask: Task<Void, Never>?
    @State private var logoutSite: PlatformInfo?

    public var body: some View {
        List {
            if busy || !statusText.isEmpty {
                Section {
                    HStack(spacing: 10) {
                        if busy { ProgressView() }
                        if !statusText.isEmpty {
                            Text(statusText)
                                .font(.subheadline)
                                .foregroundStyle(Color.accentColor)
                        }
                    }
                }
            }

            Section {
                Text("全部平台支持网页登录、扫码登录与 Cookie 登录。登录后自动加密保存到本机钥匙串，每次启动自动完成验证。")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }

            Section("站点账号") {
                ForEach(PlatformInfo.all) { info in
                    let snap = app.accounts.snapshot(for: info.id)
                    VStack(alignment: .leading, spacing: 10) {
                        HStack(spacing: 12) {
                            Image(info.assetName)
                                .resizable()
                                .scaledToFit()
                                .frame(width: 36, height: 36)
                                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                            VStack(alignment: .leading, spacing: 2) {
                                Text(info.name)
                                    .font(.body.weight(.medium))
                                Text(snapshotLabel(snap))
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                        }
                        HStack(spacing: 8) {
                            switch snap.state {
                            case .authenticated:
                                Button("刷新验证") { verify(site: info) }
                                    .buttonStyle(.bordered)
                                    .disabled(busy)
                                Button("退出登录", role: .destructive) { logoutSite = info }
                                    .buttonStyle(.bordered)
                                    .disabled(busy)
                            case .pendingRetry, .storageUnavailable:
                                Button("重新验证") { verify(site: info) }
                                    .buttonStyle(.borderedProminent)
                                    .disabled(busy)
                                Button("重新登录") { optionsSite = info }
                                    .buttonStyle(.bordered)
                                    .disabled(busy || limited)
                                Button("退出登录", role: .destructive) { logoutSite = info }
                                    .buttonStyle(.borderless)
                                    .font(.caption)
                                    .disabled(busy)
                            default:
                                Button("登录") { optionsSite = info }
                                    .buttonStyle(.borderedProminent)
                                    .disabled(busy || limited)
                            }
                        }
                    }
                    .padding(.vertical, 4)
                }
            }

            Section {
                Text("登录凭据仅保存在本机钥匙串（AfterFirstUnlockThisDeviceOnly，不同步 iCloud），不会随备份或列表导出。")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("账号管理")
        .navigationBarTitleDisplayMode(.inline)
        .onAppear {
            app.accounts.retryPending()
        }
        .onDisappear {
            cancelQrLogin()
            requestSlot.cancel()
        }
        .confirmationDialog(
            "登录\(optionsSite?.name ?? "")",
            isPresented: Binding(
                get: { optionsSite != nil },
                set: { if !$0 { optionsSite = nil } }
            ),
            presenting: optionsSite
        ) { info in
            Button("网页登录") { openWeb(info: info, qrMode: false) }
            Button("扫码登录") { beginQr(info: info) }
            Button("Cookie 登录") {
                cookieSession = CookieSheetSession(site: info.id, siteName: info.name)
            }
            Button("取消", role: .cancel) {}
        }
        .sheet(item: $webSession) { session in
            PlatformWebLoginView(
                config: session.config,
                siteName: session.siteName,
                qrMode: session.qrMode,
                busy: busy,
                limited: limited,
                statusText: statusText,
                onVerifyCookie: { data in
                    loginWithCookie(site: session.site, siteName: session.siteName, data: data)
                },
                onSwitchToQr: session.config.nativeQr ? {
                    webSession = nil
                    if let info = PlatformInfo.info(for: session.site) {
                        beginQr(info: info)
                    }
                } : nil
            )
        }
        .sheet(item: $cookieSession) { session in
            CredentialInputSheet(
                title: "\(session.siteName) Cookie 登录",
                message: cookieHint(for: session.site),
                fieldLabel: "Cookie",
                buttonTitle: "验证并登录",
                limit: 16384
            ) { data in
                cookieSession = nil
                loginWithCookie(site: session.site, siteName: session.siteName, data: data)
            }
        }
        .sheet(isPresented: Binding(
            get: { qrData != nil },
            set: { if !$0 { cancelQrLogin() } }
        )) {
            if let qr = qrData {
                NavigationStack {
                    VStack(spacing: 16) {
                        QrMatrixView(side: Int(qr.side), modules: Array(qr.modules))
                            .frame(width: 240, height: 240)
                        Text(statusText.isEmpty ? "请使用\(qrSite?.name ?? "")客户端扫码" : statusText)
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                    }
                    .padding(24)
                    .navigationTitle("\(qrSite?.name ?? "")扫码登录")
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .cancellationAction) {
                            Button("取消") { cancelQrLogin() }
                        }
                    }
                }
            }
        }
        .alert(
            "退出\(logoutSite?.name ?? "")账号？",
            isPresented: Binding(
                get: { logoutSite != nil },
                set: { if !$0 { logoutSite = nil } }
            ),
            presenting: logoutSite
        ) { info in
            Button("取消", role: .cancel) {}
            Button("退出登录", role: .destructive) { signOut(info: info) }
        } message: { info in
            Text("将退出当前账号并清除本机钥匙串保存的\(info.name)凭据。")
        }
    }

    private func snapshotLabel(_ snap: AccountSnapshot) -> String {
        switch snap.state {
        case .loggedOut: return "未登录"
        case .verifying: return snap.displayName.map { "\($0) · 正在验证…" } ?? "正在验证…"
        case .authenticated:
            if snap.visitorOnly { return snap.displayName ?? "自定义访客 ttwid" }
            return "\(snap.displayName ?? "已登录") · 已登录"
        case .pendingRetry: return snap.displayName.map { "\($0) · 网络异常，待重试" } ?? "网络异常，待重试"
        case .expired: return snap.displayName.map { "\($0) · 登录已失效，请重新登录" } ?? "登录已失效，请重新登录"
        case .storageUnavailable: return "无法访问本机钥匙串"
        }
    }

    private func cookieHint(for site: String) -> String {
        switch site {
        case "bilibili": return "请输入本人哔哩哔哩账号的 Cookie（需包含 SESSDATA）。验证后自动加密保存。"
        case "douyu": return "请输入本人斗鱼账号的完整 Cookie。支持移动网页（m_uid 和 acf_jwt_token）及电脑网页（acf_uid 和 acf_auth）。验证后自动加密保存。"
        case "huya": return "请输入本人虎牙账号的 Cookie（需包含 yyuid 与 udb_passdata 或 udb_biztoken）。验证后自动加密保存。"
        case "douyin": return "请输入本人抖音账号的完整 Cookie（需包含 sessionid），或单个访客 ttwid。验证后自动加密保存。"
        default: return "请输入本人账号的 Cookie。"
        }
    }

    private func openWeb(info: PlatformInfo, qrMode: Bool) {
        guard let config = try? accountWebConfig(site: info.id) else {
            statusText = "暂时无法加载登录配置"
            return
        }
        statusText = ""
        webSession = WebLoginSession(site: info.id, siteName: info.name, config: config, qrMode: qrMode)
    }

    private func beginQr(info: PlatformInfo) {
        guard !busy, !limited else { return }
        guard let config = try? accountWebConfig(site: info.id), config.nativeQr else {
            openWeb(info: info, qrMode: true)
            return
        }
        busy = true
        statusText = "正在获取二维码…"
        Task {
            do {
                let code = try await app.accounts.beginQr(site: info.id, slot: requestSlot)
                qrSite = info
                qrData = code
                busy = false
                statusText = "请使用\(info.name)客户端扫码"
                startPolling(code, info: info)
            } catch {
                handleError(error)
            }
        }
    }

    private func startPolling(_ code: QrCodeData, info: PlatformInfo) {
        pollTask?.cancel()
        pollTask = Task {
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 3_000_000_000)
                guard !Task.isCancelled else { return }
                do {
                    let state = try await app.accounts.pollQr(session: code.session, site: info.id, slot: requestSlot)
                    switch state {
                    case .waiting:
                        continue
                    case .scanned:
                        statusText = "已扫码，请在手机上确认登录"
                    case .expired:
                        qrData = nil
                        qrSite = nil
                        statusText = "二维码已过期，请重新扫码"
                        return
                    case .confirmed:
                        qrData = nil
                        qrSite = nil
                        webSession = nil
                        let snap = app.accounts.snapshot(for: info.id)
                        statusText = "已登录并自动保存：\(snap.displayName ?? info.name)"
                        return
                    }
                } catch {
                    handleError(error)
                    return
                }
            }
        }
    }

    private func cancelQrLogin() {
        pollTask?.cancel()
        pollTask = nil
        requestSlot.cancel()
        qrData = nil
        qrSite = nil
        busy = false
    }

    private func loginWithCookie(site: String, siteName: String, data: Data) {
        guard !busy, !limited else { return }
        busy = true
        statusText = "正在核验\(siteName)账号…"
        Task {
            do {
                let snap = try await app.accounts.loginCookie(site: site, cookie: data, slot: requestSlot)
                webSession = nil
                busy = false
                statusText = "已登录并自动保存：\(snap.displayName ?? siteName)"
            } catch {
                handleError(error)
            }
        }
    }

    private func verify(site info: PlatformInfo) {
        guard !busy else { return }
        busy = true
        statusText = "正在刷新验证\(info.name)账号…"
        Task {
            do {
                let snap = try await app.accounts.verify(site: info.id, slot: requestSlot)
                busy = false
                statusText = snap.state == .authenticated
                    ? "验证通过：\(snap.displayName ?? info.name)"
                    : snapshotLabel(snap)
            } catch {
                handleError(error)
            }
        }
    }

    private func signOut(info: PlatformInfo) {
        busy = true
        statusText = "正在退出\(info.name)账号…"
        Task {
            do {
                try await app.accounts.signOut(site: info.id)
                busy = false
                statusText = "已退出并清除本机保存的\(info.name)凭据"
            } catch {
                handleError(error)
            }
        }
    }

    private func handleError(_ error: Error) {
        pollTask?.cancel()
        pollTask = nil
        qrData = nil
        qrSite = nil
        busy = false
        if let live = error as? LiveError {
            if live == .RateLimited { limited = true }
            switch live {
            case .Expired: statusText = "登录已失效，请重新登录"
            case .InvalidInput: statusText = "Cookie 缺少必需字段或格式有误"
            case .Malformed: statusText = "无法核验账号，请检查登录信息"
            case .Storage: statusText = "无法访问本机钥匙串"
            case .Unsupported: statusText = "当前平台暂不支持此登录方式"
            case .Cancelled: statusText = ""
            default: statusText = live.publicMessage
            }
        } else {
            statusText = error.userFacingMessage
        }
    }
}

private struct CredentialInputSheet: View {
    let title: String
    let message: String
    let fieldLabel: String
    let buttonTitle: String
    let limit: Int
    let onSubmit: (Data) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var input = ""
    @State private var error: String?

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Text(message)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
                Section {
                    SecureField(fieldLabel, text: $input)
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.never)
                        .onChange(of: input) { _, next in
                            if next.count > limit || next.contains(where: { $0.isNewline }) {
                                input = String(next.prefix(limit).filter { !$0.isNewline })
                                error = "内容过长或含换行字符"
                            } else {
                                error = nil
                            }
                        }
                    if let error {
                        Text(error).font(.caption).foregroundStyle(.red)
                    }
                } footer: {
                    Text("不要向他人发送这些信息。账号配置不会随备份或列表同步。")
                }
            }
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("取消") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(buttonTitle) {
                        let trimmed = input.trimmingCharacters(in: .whitespacesAndNewlines)
                        let bytes = Data(trimmed.utf8)
                        input = ""
                        onSubmit(bytes)
                    }
                    .disabled(input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
        }
    }
}
