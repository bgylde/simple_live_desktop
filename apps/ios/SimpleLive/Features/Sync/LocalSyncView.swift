import SwiftUI
import UIKit

public struct LocalSyncView: View {
    @Bindable var app: AppContainer
    let initialAddress: String?

    @Environment(\.scenePhase) private var scenePhase
    @State private var receiver: LanReceiver?
    @State private var status: LanStatus?
    @State private var startError: String?
    @State private var devices: [LanPeer] = []
    @State private var pending: LanPendingInfo?
    @State private var approval: LanApprovalInfoFfi?
    @State private var accountPull: LanAccountPullInfoFfi?
    @State private var manualPaused = false
    @State private var syncedBanner: (text: String, canUndo: Bool)?
    @State private var addressInput = ""
    @State private var connecting = false
    @State private var pollTask: Task<Void, Never>?
    @State private var connectSlot = RequestSlot()
    @State private var connectedPeer: LanPeer?
    @State private var showInfoSheet = false
    @State private var showScanner = false
    @State private var previewSummary: ImportSummary?
    @State private var pendingAccount: PendingLanAccount?
    @State private var pendingWebDav: LanWebDavConfig?
    @State private var autoConnected = false

    public init(app: AppContainer, initialAddress: String? = nil) {
        self.app = app
        self.initialAddress = initialAddress
        _addressInput = State(initialValue: initialAddress ?? "")
    }

    public var body: some View {
        List {
            Section("本机局域网服务") {
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        let running = status?.receiving == true
                        let addr = status?.addresses.first
                        Text(manualPaused ? "服务已暂停" : (running ? "服务已开启" : (startError != nil ? "服务启动失败" : "正在启动服务…")))
                            .font(.subheadline.weight(.medium))
                        Text(manualPaused
                             ? "开启后可被其他设备发现与连接"
                             : (running && addr != nil ? "\(addr!):23234（仅在本页面期间监听）" : (startError ?? "正在绑定局域网端口 23234…")))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Toggle("", isOn: Binding(
                        get: { !manualPaused },
                        set: { enabled in
                            manualPaused = !enabled
                            if enabled { startReceiver() } else { stopReceiver() }
                        }
                    ))
                    .labelsHidden()
                }
            }

            if let pull = accountPull {
                Section("账号同步请求") {
                    VStack(alignment: .leading, spacing: 8) {
                        let siteName = PlatformInfo.info(for: pull.site)?.name ?? pull.site
                        Text("\(pull.deviceName)（\(pull.sourceIp)）请求同步你的\(siteName)账号，是否允许？")
                            .font(.subheadline.weight(.medium))
                        HStack(spacing: 10) {
                            Button("允许回传") { respondAccountPull(allow: true) }
                                .buttonStyle(.borderedProminent)
                            Button("拒绝") { respondAccountPull(allow: false) }
                                .buttonStyle(.bordered)
                        }
                    }
                    .padding(.vertical, 4)
                }
            }

            if let banner = syncedBanner {
                Section("同步结果") {
                    HStack {
                        Text(banner.text)
                            .font(.subheadline)
                        Spacer()
                        if banner.canUndo {
                            Button("撤销") {
                                Task {
                                    do {
                                        let count = try await app.library.undo()
                                        syncedBanner = nil
                                        if count > 0 { app.markFollowChanged() }
                                        app.notice(count > 0 ? "已还原 \(count) 项" : "没有可撤销的更改")
                                    } catch {
                                        app.notice(error.userFacingMessage)
                                    }
                                }
                            }
                            .buttonStyle(.bordered)
                        }
                    }
                }
            }

            if let approval {
                Section("同步请求") {
                    VStack(alignment: .leading, spacing: 8) {
                        let desc = approval.mode == .pushOverlay
                            ? "请求用其数据覆盖本机对应列表"
                            : "请求与本机双向同步"
                        Text("来自 \(approval.deviceName)（\(approval.sourceIp)）\(desc)")
                            .font(.subheadline.weight(.medium))
                        HStack(spacing: 10) {
                            Button("允许并同步") { respondApproval(allow: true) }
                                .buttonStyle(.borderedProminent)
                            Button("拒绝") { respondApproval(allow: false) }
                                .buttonStyle(.bordered)
                        }
                    }
                    .padding(.vertical, 4)
                }
            }

            if let pending {
                Section("待确认数据") {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("来自 \(pending.sourceIp) 的\(pending.kindLabel)（共 \(pending.count) 份待处理）")
                            .font(.subheadline.weight(.medium))
                        if pending.overlay {
                            Text("对方建议覆盖原列表，请在预览中确认合并或覆盖。")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        HStack(spacing: 10) {
                            Button("查看并确认") { receiveNext() }
                                .buttonStyle(.borderedProminent)
                            Button("忽略") { ignoreNext() }
                                .buttonStyle(.bordered)
                        }
                    }
                    .padding(.vertical, 4)
                }
            }

            Section("接收设置") {
                Toggle(isOn: Binding(
                    get: { app.settings.lanAskBeforeWrite },
                    set: { newValue in
                        app.settings.lanAskBeforeWrite = newValue
                        try? receiver?.setAskBeforeWrite(ask: newValue)
                    }
                )) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("写入前先询问")
                        Text("关闭时，双向无损同步将自动生效并支持撤销")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
            }

            Section("连接设备") {
                HStack {
                    TextField("请输入局域网 IPv4 地址", text: $addressInput)
                        .keyboardType(.numbersAndPunctuation)
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.never)
                        .onSubmit { connect(address: addressInput) }
                    Button { showScanner = true } label: {
                        Image(systemName: "qrcode.viewfinder")
                    }
                }
                Button {
                    connect(address: addressInput)
                } label: {
                    HStack {
                        Spacer()
                        if connecting { ProgressView() }
                        Text("连接")
                        Spacer()
                    }
                }
                .disabled(connecting || FormattingHelpers.parseLanAddress(addressInput) == nil)
            }

            Section {
                if devices.isEmpty {
                    Text(startError ?? (status?.discovering == false ? "自动发现端口不可用，请手动输入地址" : "暂未发现设备，请确认对方已开启局域网同步"))
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                } else {
                    ForEach(Array(devices.enumerated()), id: \.offset) { _, peer in
                        let info = peer.info()
                        Button {
                            connect(discovered: peer)
                        } label: {
                            HStack(spacing: 12) {
                                Image(systemName: platformSymbol(info.platform))
                                    .foregroundStyle(Color.accentColor)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(info.name).foregroundStyle(.primary)
                                    Text("\(info.platform.uppercased()) · \(info.address)")
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                            }
                        }
                        .disabled(connecting)
                    }
                }
            } header: {
                HStack {
                    Text("已发现设备（\(devices.count)）")
                    Spacer()
                    Button {
                        try? receiver?.refresh()
                        pollOnce()
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                }
            } footer: {
                Text("离开此页面自动停止监听。覆盖、账号与 WebDAV 配置仍需确认。")
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("局域网双向同步")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button { showInfoSheet = true } label: {
                    Label("信息", systemImage: "qrcode")
                }
            }
        }
        .navigationDestination(isPresented: Binding(
            get: { connectedPeer != nil },
            set: { if !$0 { connectedPeer = nil } }
        )) {
            if let peer = connectedPeer {
                SyncDeviceView(app: app, peer: peer)
            }
        }
        .sheet(isPresented: $showInfoSheet) {
            LocalInfoSheet(app: app, status: status, startError: startError)
        }
        .sheet(isPresented: $showScanner) {
            QRScannerSheet { code in
                showScanner = false
                if let ip = FormattingHelpers.parseLanAddress(code) {
                    addressInput = ip
                    connect(address: ip)
                } else {
                    app.notice("未识别到有效的局域网地址")
                }
            }
        }
        .sheet(item: Binding(
            get: { previewSummary.map { SummaryWrapper(summary: $0) } },
            set: { if $0 == nil { previewSummary = nil } }
        )) { wrapper in
            ImportPreviewSheet(app: app, summary: wrapper.summary, fromZip: false) {
                previewSummary = nil
            }
        }
        .alert(
            "切换\(pendingSiteName)账号？",
            isPresented: Binding(
                get: { pendingAccount != nil },
                set: { if !$0 { pendingAccount = nil } }
            )
        ) {
            Button("取消", role: .cancel) { pendingAccount = nil }
            Button("确认切换") {
                if let pending = pendingAccount {
                    pendingAccount = nil
                    let siteName = PlatformInfo.info(for: pending.site())?.name ?? pending.site()
                    Task {
                        do {
                            _ = try await app.accounts.acceptLanAccount(pending)
                            app.notice("已切换并保存\(siteName)账号")
                        } catch {
                            app.notice("切换或保存账号失败，请重试")
                        }
                    }
                }
            }
        } message: {
            Text("收到来自 \(pendingAccount?.sourceIp() ?? "") 的\(pendingSiteName)账号：\(pendingAccount?.displayName() ?? "用户")\n\n确认切换为当前登录账号并自动加密保存到本机钥匙串？")
        }
        .alert(
            "接收 WebDAV 配置？",
            isPresented: Binding(
                get: { pendingWebDav != nil },
                set: { if !$0 { pendingWebDav = nil } }
            )
        ) {
            Button("取消", role: .cancel) { pendingWebDav = nil }
            Button("确认并保存") {
                if let cfg = pendingWebDav {
                    pendingWebDav = nil
                    acceptWebDavConfig(cfg)
                }
            }
        } message: {
            if let cfg = pendingWebDav {
                let user = cfg.username().isEmpty ? "匿名" : cfg.username()
                let hint = cfg.isPlainHttp() ? "\n提示：内网 HTTP 明文传输，仅建议在可信局域网内使用。" : ""
                Text("来自 \(cfg.sourceIp()) 的 WebDAV 配置：\n地址：\(cfg.url())\n用户名：\(user)\(hint)\n\n确认保存并加密存储在当前设备？")
            } else {
                Text("")
            }
        }
        .onAppear {
            if !manualPaused { startReceiver() }
        }
        .onDisappear {
            // 进入 SyncDeviceView 期间保持监听，仅在真正离开局域网流程时停服。
            if connectedPeer == nil {
                stopReceiver()
            }
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .background {
                showInfoSheet = false
                stopReceiver()
            } else if phase == .active && !manualPaused {
                startReceiver()
            }
        }
    }

    private func platformSymbol(_ platform: String) -> String {
        switch platform.lowercased() {
        case "android", "ios": return "iphone"
        case "tv": return "tv"
        case "windows", "macos", "linux": return "desktopcomputer"
        default: return "network"
        }
    }

    private func startReceiver() {
        guard receiver == nil else { return }
        startError = nil
        let deviceName = UIDevice.current.name.isEmpty ? "Simple Live iOS" : UIDevice.current.name
        let version = app.updates.versionName
        let ask = app.settings.lanAskBeforeWrite
        Task {
            do {
                let db = try await app.library.dbHandle()
                let created = try await FFIWork.run {
                    try startLanReceiverV2(
                        library: db,
                        name: deviceName,
                        platform: "ios",
                        version: version,
                        askBeforeWrite: ask
                    )
                }
                receiver = created
                pollOnce()
                if !autoConnected, let initial = initialAddress, !initial.isEmpty {
                    autoConnected = true
                    connect(address: initial)
                }
                pollTask = Task {
                    while !Task.isCancelled {
                        try? await Task.sleep(nanoseconds: 450_000_000)
                        guard !Task.isCancelled else { return }
                        pollOnce()
                    }
                }
            } catch {
                startError = "无法启动 HTTP/UDP 服务，请检查本地网络权限和端口占用"
            }
        }
    }

    private func stopReceiver() {
        pollTask?.cancel()
        pollTask = nil
        connectSlot.cancel()
        receiver?.stop()
        receiver = nil
        devices.removeAll()
        pending = nil
        approval = nil
        accountPull = nil
        status = nil
        connecting = false
    }

    private func pollOnce() {
        guard let receiver else { return }
        status = try? receiver.status()
        devices = (try? receiver.devices()) ?? []
        pending = try? receiver.peekPending()
        approval = try? receiver.peekApproval()
        accountPull = try? receiver.peekAccountPull()
        if let events = try? receiver.pollSyncedEvents(), let last = events.last {
            if last.report.localChanged {
                app.markFollowChanged()
            }
            syncedBanner = ("已与 \(last.deviceName) 同步：\(last.report.summary)", last.report.localChanged)
        }
    }

    private func respondApproval(allow: Bool) {
        _ = try? receiver?.respondApproval(allow: allow)
        approval = nil
        app.notice(allow ? "已允许此次局域网同步" : "已拒绝此次同步")
    }

    private func respondAccountPull(allow: Bool) {
        let sent = (try? receiver?.respondAccountPull(allow: allow)) ?? false
        accountPull = nil
        app.notice(!allow ? "已拒绝账号同步请求" : (sent ? "已允许并将账号同步给对方" : "本机未登录该平台账号"))
    }

    private var pendingSiteName: String {
        guard let site = pendingAccount?.site() else { return "" }
        return PlatformInfo.info(for: site)?.name ?? site
    }

    private func acceptWebDavConfig(_ cfg: LanWebDavConfig) {
        do {
            var secret = try cfg.takePassword()
            defer {
                if !secret.isEmpty {
                    secret.resetBytes(in: 0..<secret.count)
                }
            }
            guard WebDavCredentialStore.savePassword(secret) else {
                app.notice("保存 WebDAV 凭据失败")
                return
            }
            app.settings.saveDavConfig(url: cfg.url(), username: cfg.username(), hasPassword: !secret.isEmpty)
            app.notice("已接收并加密保存 WebDAV 配置")
        } catch {
            app.notice("配置凭据已失效")
        }
    }

    private func receiveNext() {
        guard let receiver else { return }
        Task {
            do {
                let db = try await app.library.dbHandle()
                let incoming = try await FFIWork.run {
                    try receiver.receiveNextV3(library: db)
                }
                pollOnce()
                switch incoming {
                case .list(let summary):
                    previewSummary = summary
                case .account(let account):
                    let verified = try await connectSlot.run { req in
                        try req.verifyLanAccount(account: account)
                    }
                    pendingAccount = verified
                case .webDavConfig(let config):
                    pendingWebDav = config
                case .none:
                    break
                }
            } catch {
                app.notice("本份数据格式无法预览，已跳过")
                pollOnce()
            }
        }
    }

    private func ignoreNext() {
        if (try? receiver?.ignoreNext()) == true {
            app.notice("已忽略收到的数据")
        }
        pollOnce()
    }

    private func connect(address: String) {
        guard let ip = FormattingHelpers.parseLanAddress(address) else {
            app.notice("请输入有效的局域网 IPv4 地址")
            return
        }
        guard !connecting else { return }
        connecting = true
        Task {
            do {
                let peer = try await connectSlot.run { req in
                    try req.peer(address: ip)
                }
                connecting = false
                connectedPeer = peer
            } catch {
                connecting = false
                app.notice("连接失败，请确认对方已开启局域网同步")
            }
        }
    }

    private func connect(discovered: LanPeer) {
        guard !connecting else { return }
        connecting = true
        Task {
            do {
                let verified = try await connectSlot.run { req in
                    try req.verifyPeer(peer: discovered)
                }
                connecting = false
                connectedPeer = verified
            } catch {
                connecting = false
                app.notice("设备已变化，请刷新后重选")
            }
        }
    }
}

private struct LocalInfoSheet: View {
    let app: AppContainer
    let status: LanStatus?
    let startError: String?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let addresses = status?.addresses ?? []
        let active = status?.receiving == true && !addresses.isEmpty
        NavigationStack {
            VStack(spacing: 16) {
                if active {
                    let payload = addresses.joined(separator: ";")
                    if let matrix = try? encodeQr(text: payload) {
                        QrMatrixView(side: Int(matrix.side), modules: Array(matrix.modules))
                            .frame(width: 220, height: 220)
                    }
                    Text("服务已启动：\(addresses.map { "\($0):23234" }.joined(separator: "；"))")
                        .font(.subheadline)
                        .multilineTextAlignment(.center)
                    Text("其他设备扫码后可一键双向同步")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Button("复制地址") {
                        UIPasteboard.general.string = addresses.first
                        app.notice("已复制本机地址")
                    }
                    .buttonStyle(.bordered)
                } else {
                    Text(startError ?? "HTTP 服务未启动或未检测到局域网 IPv4 地址，请检查网络后重试")
                        .font(.subheadline)
                        .multilineTextAlignment(.center)
                        .foregroundStyle(.secondary)
                }
            }
            .padding(24)
            .navigationTitle("本机信息")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("关闭") { dismiss() }
                }
            }
        }
    }
}
