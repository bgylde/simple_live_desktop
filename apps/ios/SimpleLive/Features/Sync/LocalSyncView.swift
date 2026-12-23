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
    @State private var addressInput = ""
    @State private var connecting = false
    @State private var pollTask: Task<Void, Never>?
    @State private var connectSlot = RequestSlot()
    @State private var connectedPeer: LanPeer?
    @State private var showInfoSheet = false
    @State private var showScanner = false
    @State private var previewSummary: ImportSummary?
    @State private var pendingAccount: PendingLanAccount?
    @State private var autoConnected = false

    public init(app: AppContainer, initialAddress: String? = nil) {
        self.app = app
        self.initialAddress = initialAddress
        _addressInput = State(initialValue: initialAddress ?? "")
    }

    public var body: some View {
        List {
            if let pending {
                Section("收到同步数据") {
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
                Text("局域网传输使用明文 HTTP，仅在可信网络中使用。")
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("局域网数据同步")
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
        .onAppear {
            startReceiver()
        }
        .onDisappear {
            stopReceiver()
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .background {
                showInfoSheet = false
                stopReceiver()
            } else if phase == .active {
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
        Task {
            do {
                let created = try await FFIWork.run {
                    try startLanReceiver(name: deviceName, platform: "ios", version: version)
                }
                receiver = created
                pollOnce()
                if !autoConnected, let initial = initialAddress, !initial.isEmpty {
                    autoConnected = true
                    connect(address: initial)
                }
                pollTask = Task {
                    while !Task.isCancelled {
                        try? await Task.sleep(nanoseconds: 500_000_000)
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
        status = nil
        connecting = false
    }

    private func pollOnce() {
        guard let receiver else { return }
        status = try? receiver.status()
        devices = (try? receiver.devices()) ?? []
        pending = try? receiver.peekPending()
    }

    private var pendingSiteName: String {
        guard let site = pendingAccount?.site() else { return "" }
        return PlatformInfo.info(for: site)?.name ?? site
    }

    private func receiveNext() {
        guard let receiver else { return }
        Task {
            do {
                let incoming = try await app.library.withLibrary { db in
                    try receiver.receiveNextV2(library: db)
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
                    Text("请使用其他 Simple Live 客户端扫描上方二维码")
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
