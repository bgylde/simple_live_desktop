import AVFoundation
import SwiftUI
import UIKit

enum LanSyncSupport {
    static func platformTitle(_ platform: String) -> String {
        switch platform.lowercased() {
        case "tv": return "TV"
        case "android": return "Android"
        case "ios": return "iOS"
        case "windows": return "Windows"
        case "macos": return "macOS"
        case "linux": return "Linux"
        default: return platform.isEmpty ? "未知设备" : platform
        }
    }

    static func platformSymbol(_ platform: String) -> String {
        switch platform.lowercased() {
        case "tv": return "tv"
        case "android", "ios": return "iphone"
        case "windows", "macos", "linux": return "desktopcomputer"
        default: return "wifi"
        }
    }

    static func parseLanAddress(_ raw: String) -> String? {
        var text = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.isEmpty { return nil }
        if text.lowercased().hasPrefix("http://") {
            text = String(text.dropFirst(7))
        } else if text.contains("://") {
            return nil
        }
        while text.hasSuffix("/") { text.removeLast() }
        if text.isEmpty || text.contains("/") || text.contains("?") || text.contains("#") {
            return nil
        }
        let host: String
        if let colon = text.lastIndex(of: ":") {
            let port = text[text.index(after: colon)...]
            guard port == "23234" else { return nil }
            host = String(text[..<colon])
        } else {
            host = text
        }
        let parts = host.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 4 else { return nil }
        var octets: [Int] = []
        for part in parts {
            guard !part.isEmpty, part.allSatisfy(\.isNumber), let value = Int(part), (0...255).contains(value) else {
                return nil
            }
            if part.count > 1 && part.hasPrefix("0") { return nil }
            octets.append(value)
        }
        let isPrivate = octets[0] == 10
            || (octets[0] == 172 && (16...31).contains(octets[1]))
            || (octets[0] == 192 && octets[1] == 168)
        return isPrivate ? host : nil
    }

    static func firstScannedAddress(_ raw: String) -> String? {
        for segment in raw.split(separator: ";") {
            if let ip = parseLanAddress(String(segment)) { return ip }
        }
        return nil
    }
}

private struct QrCodeCanvas: View {
    let matrix: QrMatrix

    var body: some View {
        Canvas { context, size in
            context.fill(Path(CGRect(origin: .zero, size: size)), with: .color(.white))
            let side = Int(matrix.side)
            guard side > 0, matrix.modules.count >= side * side else { return }
            let step = floor(min(size.width, size.height) / CGFloat(side))
            guard step >= 1 else { return }
            let total = step * CGFloat(side)
            let padX = (size.width - total) / 2
            let padY = (size.height - total) / 2
            let bytes = [UInt8](matrix.modules)
            var path = Path()
            for y in 0..<side {
                for x in 0..<side where bytes[y * side + x] != 0 {
                    path.addRect(CGRect(
                        x: padX + CGFloat(x) * step,
                        y: padY + CGFloat(y) * step,
                        width: step,
                        height: step
                    ))
                }
            }
            context.fill(path, with: .color(.black))
        }
        .aspectRatio(1, contentMode: .fit)
        .background(Color.white)
    }
}

private struct LanQrScannerSheet: View {
    @Environment(\.dismiss) private var dismiss
    let onAddress: (String) -> Void
    @State private var failure: String?

    var body: some View {
        NavigationStack {
            ZStack {
                if let failure {
                    VStack(spacing: 12) {
                        Image(systemName: "qrcode.viewfinder").font(.system(size: 40)).foregroundStyle(.secondary)
                        Text(failure).multilineTextAlignment(.center)
                    }.padding()
                } else {
                    QrScannerRepresentable(onCode: { payload in
                        if let address = LanSyncSupport.firstScannedAddress(payload) {
                            onAddress(address)
                            dismiss()
                            return true
                        }
                        return false
                    }, onError: { failure = $0 })
                    .ignoresSafeArea(edges: .bottom)
                }
            }
            .navigationTitle("扫描设备二维码")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("关闭") { dismiss() }
                }
            }
        }
    }
}

private struct QrScannerRepresentable: UIViewControllerRepresentable {
    let onCode: (String) -> Bool
    let onError: (String) -> Void

    func makeUIViewController(context: Context) -> QrScannerController {
        let controller = QrScannerController()
        controller.onCode = onCode
        controller.onError = onError
        return controller
    }

    func updateUIViewController(_ uiViewController: QrScannerController, context: Context) {}
}

private final class QrScannerController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    var onCode: ((String) -> Bool)?
    var onError: ((String) -> Void)?
    private let session = AVCaptureSession()
    private var previewLayer: AVCaptureVideoPreviewLayer?
    private var delivered = false

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized:
            configure()
        case .notDetermined:
            AVCaptureDevice.requestAccess(for: .video) { [weak self] granted in
                DispatchQueue.main.async {
                    if granted { self?.configure() }
                    else { self?.onError?("未授予相机权限，请改用手动输入地址") }
                }
            }
        default:
            onError?("未授予相机权限，请在系统设置中开启或手动输入地址")
        }
    }

    private func configure() {
        guard let device = AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: device),
              session.canAddInput(input) else {
            onError?("当前设备无法打开相机")
            return
        }
        session.addInput(input)
        let output = AVCaptureMetadataOutput()
        guard session.canAddOutput(output) else {
            onError?("当前设备不支持二维码识别")
            return
        }
        session.addOutput(output)
        output.setMetadataObjectsDelegate(self, queue: .main)
        output.metadataObjectTypes = [.qr]
        let layer = AVCaptureVideoPreviewLayer(session: session)
        layer.videoGravity = .resizeAspectFill
        layer.frame = view.bounds
        view.layer.addSublayer(layer)
        previewLayer = layer
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            self?.session.startRunning()
        }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        previewLayer?.frame = view.bounds
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            if self?.session.isRunning == true {
                self?.session.stopRunning()
            }
        }
    }

    func metadataOutput(
        _ output: AVCaptureMetadataOutput,
        didOutput metadataObjects: [AVMetadataObject],
        from connection: AVCaptureConnection
    ) {
        guard !delivered,
              let object = metadataObjects.first as? AVMetadataMachineReadableCodeObject,
              let value = object.stringValue else { return }
        if onCode?(value) == true {
            delivered = true
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                if self?.session.isRunning == true {
                    self?.session.stopRunning()
                }
            }
        }
    }
}

@MainActor
struct LocalSyncView: View {
    private struct DeviceTarget: Identifiable {
        let id = UUID()
        let peer: LanPeer
    }

    private struct PendingAccount: Identifiable {
        let id = UUID()
        let source: String
        let displayName: String
        let login: BiliLogin
    }

    private struct PendingConfirmation: Identifiable {
        let id = UUID()
        let summary: ImportSummary
        let title: String
        let message: String
        let replace: Bool
    }

    @Environment(\.scenePhase) private var phase
    @State private var receiver: LanReceiver?
    @State private var status: LanStatus?
    @State private var devices: [LanPeer] = []
    @State private var pending: LanPendingInfo?
    @State private var addressInput = ""
    @State private var showInfo = false
    @State private var showScanner = false
    @State private var busy = false
    @State private var note: String?
    @State private var activeDevice: DeviceTarget?
    @State private var reviewSummary: ImportSummary?
    @State private var listConfirmation: PendingConfirmation?
    @State private var accountConfirmation: PendingAccount?
    @State private var polling: Task<Void, Never>?
    @State private var visible = false
    @State private var sessionToken = UUID()

    private var appVersion: String {
        Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "1.0.0"
    }

    var body: some View {
        Form {
            if let note {
                Section { Text(note).foregroundStyle(.secondary) }
            }
            if let pending {
                Section("收到待确认数据") {
                    Text("来自 \(pending.sourceIp) · \(pending.kindLabel)")
                    if pending.overlay {
                        Text("发送方请求覆盖，本机不会自动写入，请预览后自行决定。")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                    HStack {
                        Button("查看并确认") { receivePending() }.disabled(busy)
                        Spacer()
                        Button("忽略", role: .destructive) { ignorePending() }.disabled(busy)
                    }
                }
            }
            Section("本机接收") {
                if let status {
                    if status.receiving && !status.addresses.isEmpty {
                        Text("地址：\(status.addresses.joined(separator: "、"))")
                            .font(.subheadline).monospacedDigit()
                        Text("端口：23234")
                            .font(.footnote).foregroundStyle(.secondary)
                        Button("显示本机二维码") { showInfo = true }
                    } else if status.receiving {
                        Text("已开启接收，但未检测到可用局域网 IPv4 地址。")
                            .foregroundStyle(.secondary)
                    } else {
                        Text("接收端口 23234 不可用，请关闭其他客户端后重试。仍可主动连接发送。")
                            .foregroundStyle(.secondary)
                    }
                } else {
                    Text("正在启动局域网接收与发现…").foregroundStyle(.secondary)
                }
            }
            Section("手动连接") {
                HStack {
                    TextField("局域网 IPv4，如 192.168.1.10", text: $addressInput)
                        .keyboardType(.numbersAndPunctuation)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .submitLabel(.go)
                        .onSubmit { connectManual() }
                    Button("扫码") { showScanner = true }
                }
                Button("连接地址") { connectManual() }
                    .disabled(busy || addressInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            Section {
                if devices.isEmpty {
                    Text(status?.discovering == false
                         ? "发现端口 23235 不可用，请使用手动连接。"
                         : "暂未发现设备。请确认对方已打开「局域网同步」。")
                        .foregroundStyle(.secondary)
                } else {
                    ForEach(Array(devices.enumerated()), id: \.offset) { _, peer in
                        let info = peer.info()
                        Button {
                            connectDiscovered(peer)
                        } label: {
                            HStack(spacing: 12) {
                                Image(systemName: LanSyncSupport.platformSymbol(info.platform))
                                    .frame(width: 24)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(info.name).foregroundStyle(.primary)
                                    Text("\(LanSyncSupport.platformTitle(info.platform)) · \(info.address)")
                                        .font(.caption).foregroundStyle(.secondary)
                                }
                                Spacer()
                                Image(systemName: "chevron.right")
                                    .font(.caption).foregroundStyle(.tertiary)
                            }
                        }
                        .disabled(busy)
                    }
                }
            } header: {
                HStack {
                    Text("已发现设备（\(devices.count)）")
                    Spacer()
                    Button("刷新") { refreshDevices() }.font(.caption)
                }
            } footer: {
                Text("局域网传输使用明文 HTTP，请仅在可信网络中使用。离开此页面或进入后台会立即停止监听。")
            }
            if let summary = reviewSummary {
                reviewSection(summary)
            }
        }
        .navigationTitle("局域网同步")
        .navigationBarTitleDisplayMode(.inline)
        .navigationDestination(isPresented: Binding(
            get: { activeDevice != nil },
            set: { if !$0 { activeDevice = nil } }
        )) {
            if let target = activeDevice {
                SyncDeviceView(peer: target.peer)
            }
        }
        .sheet(isPresented: $showInfo) {
            NavigationStack {
                VStack(spacing: 16) {
                    if let addresses = status?.addresses, !addresses.isEmpty,
                       let matrix = try? encodeQr(text: addresses.joined(separator: ";")) {
                        QrCodeCanvas(matrix: matrix)
                            .frame(maxWidth: 240, maxHeight: 240)
                            .padding()
                        Text(addresses.joined(separator: "\n"))
                            .font(.subheadline).monospacedDigit()
                            .multilineTextAlignment(.center)
                        Text("在同一局域网的 Simple Live 中扫码或输入上述地址即可连接。")
                            .font(.footnote).foregroundStyle(.secondary)
                            .multilineTextAlignment(.center)
                    } else {
                        Text("暂无可用局域网地址").foregroundStyle(.secondary)
                    }
                }
                .padding()
                .navigationTitle("本机信息")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("关闭") { showInfo = false }
                    }
                }
            }
        }
        .sheet(isPresented: $showScanner) {
            LanQrScannerSheet { address in
                addressInput = address
                connectManual()
            }
        }
        .alert(item: $listConfirmation) { item in
            Alert(
                title: Text(item.title),
                message: Text(item.message),
                primaryButton: .destructive(Text(item.replace ? "确认覆盖" : "确认合并")) {
                    applyList(item.summary, replace: item.replace)
                },
                secondaryButton: .cancel(Text("取消"))
            )
        }
        .alert(item: $accountConfirmation) { item in
            Alert(
                title: Text("切换哔哩哔哩账号？"),
                message: Text("收到来自 \(item.source) 的哔哩哔哩账号：\(item.displayName)。\n\n确认切换为当前登录账号？"),
                primaryButton: .default(Text("确认切换")) {
                    do {
                        try item.login.accept()
                        note = "已切换哔哩哔哩账号"
                    } catch {
                        note = liveMessage(error)
                    }
                },
                secondaryButton: .cancel(Text("取消"))
            )
        }
        .onAppear {
            visible = true
            startReceiver()
        }
        .onDisappear {
            if activeDevice == nil {
                visible = false
                stopReceiver()
            }
        }
        .onChange(of: phase) { value in
            if value == .background { stopReceiver() }
            else if value == .active && visible && receiver == nil { startReceiver() }
        }
    }

    @ViewBuilder private func reviewSection(_ summary: ImportSummary) -> some View {
        let name = summary.collection == .favorites && summary.tagCount != nil ? "关注与分组" : summary.collection.listName
        Section("预览 · \(name)") {
            LabeledContent("新增", value: "\(summary.added)")
            LabeledContent("冲突", value: "\(summary.conflicts)")
            LabeledContent("跳过", value: "\(summary.skipped)")
            if summary.requestedOverlay {
                Text("发送方请求覆盖，你可以改为合并以保留本机数据。")
                    .font(.footnote).foregroundStyle(.secondary)
            }
            if summary.canMerge && summary.hasMergeChanges {
                Button("合并到本机") {
                    listConfirmation = PendingConfirmation(
                        summary: summary,
                        title: "确认合并\(name)？",
                        message: "将保留来源未涉及的本机记录。",
                        replace: false
                    )
                }
            }
            if let removals = summary.overlayRemovals {
                Button("覆盖本机列表（移除 \(removals) 项）", role: .destructive) {
                    listConfirmation = PendingConfirmation(
                        summary: summary,
                        title: "确认覆盖\(name)？",
                        message: "覆盖将移除 \(removals) 项本机记录。",
                        replace: true
                    )
                }
            }
            Button("关闭预览", role: .cancel) { reviewSummary = nil }
        }
    }

    private func startReceiver() {
        guard receiver == nil, visible, phase != .background else { return }
        let token = UUID()
        sessionToken = token
        let model = UIDevice.current.model
        let version = appVersion
        Task {
            do {
                let started = try await bridgeWork {
                    try startLanReceiver(name: model, platform: "ios", version: version)
                }
                guard visible, phase != .background, sessionToken == token else {
                    started.stop()
                    return
                }
                receiver = started
                note = nil
                poll(started)
                polling?.cancel()
                polling = Task { @MainActor in
                    while !Task.isCancelled, let current = receiver {
                        try? await Task.sleep(nanoseconds: 500_000_000)
                        guard !Task.isCancelled else { break }
                        poll(current)
                    }
                }
            } catch {
                if visible && sessionToken == token {
                    note = "无法启动局域网接收与发现：\(liveMessage(error))"
                }
            }
        }
    }

    private func stopReceiver() {
        sessionToken = UUID()
        polling?.cancel()
        polling = nil
        receiver?.stop()
        receiver = nil
        status = nil
        devices = []
        pending = nil
        reviewSummary = nil
        activeDevice = nil
        showInfo = false
        showScanner = false
    }

    private func poll(_ current: LanReceiver) {
        if let nextStatus = try? current.status() { status = nextStatus }
        if let nextDevices = try? current.devices() { devices = nextDevices }
        pending = (try? current.peekPending()) ?? nil
    }

    private func refreshDevices() {
        guard let receiver else { return }
        try? receiver.refresh()
        devices = []
        note = "正在重新发现设备…"
    }

    private func connectManual() {
        guard let address = LanSyncSupport.parseLanAddress(addressInput) else {
            note = "请输入有效的局域网 IPv4 地址（可选端口 23234）"
            return
        }
        busy = true
        note = "正在连接 \(address)…"
        Task {
            do {
                let peer = try await withSiteRequest { try $0.peer(address: address) }
                note = nil
                activeDevice = DeviceTarget(peer: peer)
            } catch {
                note = "连接失败：\(liveMessage(error))"
            }
            busy = false
        }
    }

    private func connectDiscovered(_ discovered: LanPeer) {
        busy = true
        note = "正在核验设备…"
        Task {
            do {
                let verified = try await withSiteRequest { try $0.verifyPeer(peer: discovered) }
                note = nil
                activeDevice = DeviceTarget(peer: verified)
            } catch {
                note = "连接失败：\(liveMessage(error))"
            }
            busy = false
        }
    }

    private func ignorePending() {
        guard let receiver else { return }
        _ = try? receiver.ignoreNext()
        pending = (try? receiver.peekPending()) ?? nil
        note = "已忽略收到的数据"
    }

    private func receivePending() {
        guard let receiver else { return }
        busy = true
        Task {
            do {
                let db = try await RoomStore.shared.database()
                let item = try await bridgeWork { try receiver.receiveNext(library: db) }
                pending = (try? receiver.peekPending()) ?? nil
                guard let item else {
                    busy = false
                    return
                }
                switch item {
                case let .list(summary):
                    reviewSummary = summary
                    note = nil
                case let .biliAccount(account):
                    let source = account.sourceIp()
                    note = "正在核验来自 \(source) 的哔哩哔哩账号…"
                    let login = try await withSiteRequest { try $0.verifyLanBiliAccount(account: account) }
                    let display = login.displayName() ?? "哔哩哔哩用户"
                    accountConfirmation = PendingAccount(source: source, displayName: display, login: login)
                    note = nil
                }
            } catch {
                note = "无法读取收到的数据：\(liveMessage(error))"
            }
            busy = false
        }
    }

    private func applyList(_ summary: ImportSummary, replace: Bool) {
        busy = true
        Task {
            do {
                let count = try await RoomStore.shared.apply(replace ? .replace(summary.plan) : .merge(summary.plan))
                reviewSummary = nil
                note = "已更新 \(count) 条记录，可在「导入与导出」撤销最近一次更改"
            } catch {
                note = "写入失败：\(liveMessage(error))"
            }
            busy = false
        }
    }
}
