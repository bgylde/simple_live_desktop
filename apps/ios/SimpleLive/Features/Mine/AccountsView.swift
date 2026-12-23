import SwiftUI

public struct AccountsView: View {
    @Bindable var app: AppContainer

    @State private var displayName: String?
    @State private var signedIn = false
    @State private var douyinStatus: DouyinVisitorStore.Status = .defaultValue
    @State private var busy = false
    @State private var statusText = ""
    @State private var limited = false
    @State private var requestSlot = RequestSlot()

    @State private var showLoginOptions = false
    @State private var showWebLogin = false
    @State private var showCookieSheet = false
    @State private var showDouyinSheet = false
    @State private var qrCode: BiliCode?
    @State private var pollTask: Task<Void, Never>?
    @State private var confirmLogout = false
    @State private var confirmForget = false
    @State private var confirmClearDouyin = false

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
                Text("哔哩哔哩的部分高清线路需要登录。可选画质以直播间实际提供的线路为准。")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }

            Section("站点账号") {
                // Bilibili
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 12) {
                        Image("bilibili")
                            .resizable()
                            .scaledToFit()
                            .frame(width: 36, height: 36)
                            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                        VStack(alignment: .leading, spacing: 2) {
                            Text("哔哩哔哩")
                                .font(.body.weight(.medium))
                            Text(signedIn ? (displayName ?? "已登录") : "未登录")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                    }
                    HStack(spacing: 8) {
                        if signedIn {
                            Button("加密保存") { saveBili() }
                                .buttonStyle(.bordered)
                                .disabled(busy)
                            Button("退出登录") { confirmLogout = true }
                                .buttonStyle(.bordered)
                                .disabled(busy)
                        } else {
                            Button("登录") { showLoginOptions = true }
                                .buttonStyle(.borderedProminent)
                                .disabled(busy || limited)
                            Button("恢复登录") { restoreBili() }
                                .buttonStyle(.bordered)
                                .disabled(busy || limited)
                        }
                        Spacer()
                        Button("删除保存", role: .destructive) { confirmForget = true }
                            .buttonStyle(.borderless)
                            .font(.caption)
                            .disabled(busy)
                    }
                }
                .padding(.vertical, 4)

                // Douyin
                HStack(spacing: 12) {
                    Image("douyin")
                        .resizable()
                        .scaledToFit()
                        .frame(width: 36, height: 36)
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                    VStack(alignment: .leading, spacing: 2) {
                        Text("抖音")
                            .font(.body.weight(.medium))
                        Text(douyinSubtitle)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    if douyinStatus != .defaultValue {
                        Button(role: .destructive) { confirmClearDouyin = true } label: {
                            Image(systemName: "trash")
                                .frame(width: 32, height: 32)
                        }
                        .buttonStyle(.borderless)
                        .disabled(busy)
                    }
                    Button("配置") { showDouyinSheet = true }
                        .buttonStyle(.bordered)
                        .disabled(busy)
                }
                .padding(.vertical, 2)

                // Douyu & Huya
                ForEach(["douyu", "huya"], id: \.self) { id in
                    if let info = PlatformInfo.info(for: id) {
                        HStack(spacing: 12) {
                            Image(info.assetName)
                                .resizable()
                                .scaledToFit()
                                .frame(width: 36, height: 36)
                                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                            VStack(alignment: .leading, spacing: 2) {
                                Text(info.name)
                                    .font(.body.weight(.medium))
                                Text("无需登录")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        .padding(.vertical, 2)
                    }
                }
            }

            Section {
                Text("哔哩哔哩登录默认仅本次会话有效。选择加密保存后存入本机钥匙串（不同步 iCloud），可手动恢复。退出账号会保留保存项。")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("账号管理")
        .navigationBarTitleDisplayMode(.inline)
        .onAppear { reloadStatus() }
        .onDisappear {
            pollTask?.cancel()
            pollTask = nil
            requestSlot.cancel()
            qrCode = nil
        }
        .confirmationDialog("登录哔哩哔哩", isPresented: $showLoginOptions) {
            Button("网页登录") { showWebLogin = true }
            Button("扫码登录") { beginQrLogin() }
            Button("Cookie 登录") { showCookieSheet = true }
            Button("取消", role: .cancel) {}
        }
        .sheet(isPresented: $showWebLogin) {
            BiliWebLoginView(busy: busy, limited: limited, statusText: statusText) { cookieData in
                verifyCookie(cookieData)
            } onSwitchToQr: {
                showWebLogin = false
                beginQrLogin()
            }
        }
        .sheet(isPresented: $showCookieSheet) {
            CredentialInputSheet(
                title: "哔哩哔哩 Cookie 登录",
                message: "请输入本人哔哩哔哩账号的 Cookie，需包含 SESSDATA。仅用于向哔哩哔哩核验身份和获取播放线路。",
                fieldLabel: "Cookie",
                buttonTitle: "验证并登录",
                limit: 16384
            ) { data in
                showCookieSheet = false
                verifyCookie(data)
            }
        }
        .sheet(isPresented: $showDouyinSheet) {
            CredentialInputSheet(
                title: "配置抖音 ttwid",
                message: "只填写 ttwid 的值，或以 ttwid= 开头的单个字段。加密保存在本机钥匙串，启动时自动恢复。",
                fieldLabel: "ttwid",
                buttonTitle: "加密保存并使用",
                limit: 1030
            ) { data in
                showDouyinSheet = false
                configureDouyin(data)
            }
        }
        .sheet(isPresented: Binding(
            get: { qrCode != nil },
            set: { if !$0 { cancelQrLogin() } }
        )) {
            if let qr = qrCode {
                NavigationStack {
                    VStack(spacing: 16) {
                        QrMatrixView(side: Int(qr.side), modules: Array(qr.modules))
                            .frame(width: 240, height: 240)
                        Text(statusText.isEmpty ? "请使用哔哩哔哩客户端扫码" : statusText)
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                    }
                    .padding(24)
                    .navigationTitle("哔哩哔哩扫码登录")
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .cancellationAction) {
                            Button("取消") { cancelQrLogin() }
                        }
                    }
                }
            }
        }
        .alert("退出哔哩哔哩账号？", isPresented: $confirmLogout) {
            Button("取消", role: .cancel) {}
            Button("退出") { signOut() }
        } message: {
            Text("退出后使用访客模式，已加密保存的登录信息仍可手动恢复。")
        }
        .alert("删除保存的登录信息？", isPresented: $confirmForget) {
            Button("取消", role: .cancel) {}
            Button("删除", role: .destructive) { forgetBili() }
        } message: {
            Text("将删除本机保存的哔哩哔哩登录信息，并退出当前账号。")
        }
        .alert("清除自定义 ttwid？", isPresented: $confirmClearDouyin) {
            Button("取消", role: .cancel) {}
            Button("清除", role: .destructive) { clearDouyin() }
        } message: {
            Text("删除本机的抖音配置，后续进房使用默认访客。")
        }
    }

    private var douyinSubtitle: String {
        switch douyinStatus {
        case .custom: return "已自定义 ttwid"
        case .defaultValue: return "使用默认访客"
        case .unavailable: return "配置不可用，点击重新配置或清除"
        }
    }

    private func reloadStatus() {
        Task {
            let result = try? await FFIWork.run {
                (biliDisplayName(), DouyinVisitorStore.status())
            }
            if let result {
                displayName = result.0
                signedIn = result.0 != nil
                douyinStatus = result.1
            }
        }
    }

    private func beginQrLogin() {
        guard !busy, !limited else { return }
        busy = true
        statusText = "正在获取二维码…"
        Task {
            do {
                let code = try await requestSlot.run { req in
                    try req.biliBegin()
                }
                qrCode = code
                busy = false
                statusText = "请使用哔哩哔哩客户端扫码"
                startPolling(code)
            } catch {
                handleError(error)
            }
        }
    }

    private func startPolling(_ code: BiliCode) {
        pollTask?.cancel()
        pollTask = Task {
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 3_000_000_000)
                guard !Task.isCancelled else { return }
                do {
                    let state = try await requestSlot.run { req in
                        try req.biliPoll(login: code.login)
                    }
                    switch state {
                    case .waiting:
                        continue
                    case .scanned:
                        statusText = "已扫码，请在手机上确认登录"
                    case .expired:
                        qrCode = nil
                        statusText = "二维码已过期，请重新扫码"
                        return
                    case .confirmed:
                        try code.login.accept()
                        qrCode = nil
                        showWebLogin = false
                        reloadStatus()
                        statusText = "本次会话已登录"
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
        qrCode = nil
        busy = false
    }

    private func verifyCookie(_ data: Data) {
        guard !busy, !limited else { return }
        busy = true
        statusText = "正在核验哔哩哔哩账号…"
        Task {
            do {
                let pending = try await requestSlot.run { req in
                    try req.biliVerifyCookie(cookie: data)
                }
                try pending.accept()
                showWebLogin = false
                busy = false
                reloadStatus()
                statusText = "本次会话已登录"
            } catch {
                handleError(error)
            }
        }
    }

    private func saveBili() {
        busy = true
        statusText = "正在加密保存…"
        Task {
            do {
                try await requestSlot.run { req in
                    try req.biliSave(vault: IOSBiliVault())
                }
                busy = false
                statusText = "已加密保存到本机钥匙串"
            } catch {
                handleError(error)
            }
        }
    }

    private func restoreBili() {
        busy = true
        statusText = "正在核验保存的账号…"
        Task {
            do {
                let pending = try await requestSlot.run { req in
                    try req.biliRestore(vault: IOSBiliVault())
                }
                if let pending {
                    try pending.accept()
                    reloadStatus()
                    statusText = "已恢复登录"
                } else {
                    statusText = "本机未保存登录信息"
                }
                busy = false
            } catch {
                handleError(error)
            }
        }
    }

    private func signOut() {
        busy = true
        Task {
            try? biliSignOut()
            busy = false
            reloadStatus()
            statusText = "已退出账号，已保存的登录信息仍可手动恢复"
        }
    }

    private func forgetBili() {
        busy = true
        Task {
            do {
                try await requestSlot.run { req in
                    try req.biliForget(vault: IOSBiliVault())
                }
                busy = false
                reloadStatus()
                statusText = "已删除本机保存的登录信息"
            } catch {
                handleError(error)
            }
        }
    }

    private func configureDouyin(_ data: Data) {
        busy = true
        statusText = "正在更新抖音配置…"
        Task {
            do {
                try await FFIWork.run {
                    try DouyinVisitorStore.save(data)
                }
                busy = false
                reloadStatus()
                statusText = "已加密保存，下次进房时使用"
            } catch {
                busy = false
                statusText = (error as? LiveError) == .InvalidInput ? "请输入单个有效的 ttwid" : "无法更新本机加密配置，请稍后再试"
            }
        }
    }

    private func clearDouyin() {
        busy = true
        Task {
            do {
                try await FFIWork.run {
                    try DouyinVisitorStore.clear()
                }
                busy = false
                reloadStatus()
                statusText = "已恢复默认访客"
            } catch {
                busy = false
                statusText = "无法更新本机加密配置，请稍后再试"
            }
        }
    }

    private func handleError(_ error: Error) {
        pollTask?.cancel()
        pollTask = nil
        qrCode = nil
        busy = false
        if let live = error as? LiveError {
            if live == .RateLimited { limited = true }
            switch live {
            case .Expired: statusText = "登录已过期，请重新登录"
            case .Malformed: statusText = "无法核验账号，请检查登录信息"
            case .Storage: statusText = "无法访问本机钥匙串"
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
