import SwiftUI

struct RoomLine: Identifiable {
    let id: Int64
    let user: String
    let text: String
    let expires: Int64?
}

/// 单个读取器同时供应列表与屏幕弹幕。上游的退避重连由 Rust 管理。
@MainActor
final class RoomChat: ObservableObject {
    @Published private(set) var lines: [RoomLine] = []
    @Published private(set) var pin: RoomLine?
    @Published private(set) var notice: String?
    weak var canvas: DanmakuCanvas?
    private var pending: Task<Void, Never>?
    private var expiry: Task<Void, Never>?
    private var ticket: PlaybackTicket?
    private var reader: ChatReader?
    private var drawing = false
    private var filter = RoomChatFilter()
    private var sequence: Int64 = 0

    func update(ticket: PlaybackTicket?, list: Bool, overlay: Bool, blocked: [String]) {
        guard let ticket, list || overlay else { stop(); return }
        let switching = self.ticket !== ticket
        if switching { stop() }
        drawing = overlay
        if filter.update(list: list, blocked: blocked) {
            clearList()
            configure()
        }
        if !switching { return }
        self.ticket = ticket
        pending = Task { @MainActor [weak self] in
            do {
                guard !Task.isCancelled, self?.ticket === ticket else { return }
                // chat() 只创建 Rust 后台订阅。检查、创建和登记之间不能挂起，确保 stop 能取消新句柄。
                let reader = try ticket.chat()
                self?.reader = reader
                self?.configure()
                defer { reader.cancel() }
                while !Task.isCancelled {
                    let update = try await bridgeWork { try reader.nextUpdate() }
                    guard !Task.isCancelled, self?.reader === reader else { return }
                    self?.receive(update)
                }
            } catch {
                guard !Task.isCancelled, self?.ticket === ticket else { return }
                self?.notice = "互动暂不可用 · " + liveMessage(error)
                self?.reader = nil
            }
        }
    }

    private func configure() {
        reader?.configureList(config: filter.config)
    }

    private func receive(_ update: ChatUpdate) {
        let warning = update.reconnecting ? "正在恢复聊天连接…" : nil
        if notice != warning { notice = warning }
        guard update.revision == filter.config.revision else { return }
        if drawing { canvas?.enqueue(update.batch.items) }
        guard filter.config.messages else { return }
        var batch = [RoomLine]()
        for row in update.rows {
            sequence &+= 1
            switch row {
            case let .message(index, user):
                guard update.batch.items.indices.contains(Int(index)) else { continue }
                batch.append(RoomLine(id: sequence, user: user,
                    text: update.batch.items[Int(index)].text, expires: nil))
            case let .superChat(_, user, text, price, _, end, _, _):
                let now = Int64(Date().timeIntervalSince1970)
                guard end > now else { continue }
                pin = RoomLine(id: sequence, user: "\(user) · ¥\(price)", text: text, expires: end)
                expiry?.cancel()
                expiry = Task { [weak self] in
                    while !Task.isCancelled {
                        let seconds = end - Int64(Date().timeIntervalSince1970)
                        if seconds <= 0 { self?.pin = nil; return }
                        do { try await Task.sleep(nanoseconds: UInt64(min(seconds, 3600)) * 1_000_000_000) }
                        catch { return }
                    }
                }
            }
        }
        if !batch.isEmpty { lines = Array((lines + batch).suffix(180)) }
    }

    private func clearList() {
        expiry?.cancel()
        expiry = nil
        if pin != nil { pin = nil }
        if !lines.isEmpty { lines.removeAll() }
    }

    func stop() {
        pending?.cancel()
        pending = nil
        reader?.cancel()
        reader = nil
        ticket = nil
        filter = RoomChatFilter()
        clearList()
        if notice != nil { notice = nil }
    }

    deinit {
        pending?.cancel()
        reader?.cancel()
        expiry?.cancel()
    }
}

@MainActor
struct RoomOverlay: UIViewRepresentable {
    let chat: RoomChat
    let blocked: [String]
    let fps: Int
    let monitor: ReplayMonitor

    func makeUIView(context: Context) -> DanmakuCanvas { DanmakuCanvas(frame: .zero) }
    func updateUIView(_ view: DanmakuCanvas, context: Context) {
        var options = ReplayOptions()
        options.style.live = true
        options.style.liveBlocked = blocked
        options.style.schedule = ReplaySchedule(rate: 0, seconds: 0)
        options.style.maxVisible = fps <= 20 ? 40 : fps <= 30 ? 100 : 200
        options.fps = fps
        options.diagnostics = false
        chat.canvas = view
        view.configure(options, monitor: monitor)
    }
    static func dismantleUIView(_ view: DanmakuCanvas, coordinator: ()) { view.stop() }
}

@MainActor
struct ChatPanel: View {
    @ObservedObject var chat: RoomChat
    @State private var follow = true

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let notice = chat.notice { Text(notice).foregroundStyle(.secondary) }
            if let pin = chat.pin {
                Text("\(pin.user)   \(pin.text)").lineLimit(3)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(10)
                    .background(.orange.opacity(0.16), in: RoundedRectangle(cornerRadius: 10))
            }
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        if chat.lines.isEmpty && chat.notice == nil {
                            Text("等待聊天消息…").foregroundStyle(.secondary)
                        }
                        ForEach(chat.lines) { line in
                            (Text(line.user + "  ").foregroundColor(.secondary) + Text(line.text))
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                }
                .simultaneousGesture(DragGesture().onChanged { _ in follow = false })
                .onChange(of: chat.lines.last?.id) { id in
                    if follow, let id { proxy.scrollTo(id, anchor: .bottom) }
                }
                .overlay(alignment: .bottom) {
                    if !follow, let last = chat.lines.last {
                        Button("回到最新") {
                            proxy.scrollTo(last.id, anchor: .bottom)
                            follow = true
                        }.buttonStyle(.borderedProminent)
                    }
                }
            }
        }.font(.subheadline)
    }
}
