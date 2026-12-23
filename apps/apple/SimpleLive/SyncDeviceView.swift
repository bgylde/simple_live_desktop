import SwiftUI

@MainActor
struct SyncDeviceView: View {
    private enum ListAction: Identifiable {
        case follows
        case history
        case keywords

        var id: Self { self }

        var title: String {
            switch self {
            case .follows: return "关注与标签"
            case .history: return "观看历史"
            case .keywords: return "屏蔽词"
            }
        }
    }

    let peer: LanPeer
    @State private var overlayTarget: ListAction?
    @State private var confirmAccount = false
    @State private var busy = false
    @State private var note: String?

    private var info: LanDeviceInfo { peer.info() }

    var body: some View {
        Form {
            Section {
                HStack(spacing: 12) {
                    Image(systemName: LanSyncSupport.platformSymbol(info.platform))
                        .font(.title2)
                        .frame(width: 36)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(info.name).font(.headline)
                        Text("\(LanSyncSupport.platformTitle(info.platform)) · \(info.address) · v\(info.version)")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
            if let note {
                Section { Text(note).foregroundStyle(.secondary) }
            }
            Section("发送数据") {
                Button {
                    overlayTarget = .follows
                } label: {
                    Label(info.platform == "tv" ? "同步关注列表（电视端不含标签）" : "同步关注列表与标签", systemImage: "heart")
                }.disabled(busy)
                Button {
                    overlayTarget = .history
                } label: {
                    Label("同步观看历史", systemImage: "clock")
                }.disabled(busy)
                Button {
                    overlayTarget = .keywords
                } label: {
                    Label("同步屏蔽词", systemImage: "nosign")
                }.disabled(busy)
                Button {
                    if !biliSignedIn() {
                        note = "当前未登录哔哩哔哩账号"
                    } else {
                        confirmAccount = true
                    }
                } label: {
                    Label("同步哔哩哔哩账号", systemImage: "person.crop.circle")
                }.disabled(busy)
            }
            Section {
                Text("局域网传输使用明文 HTTP。覆盖可能清空对方原列表，部分客户端收到后会立即执行。")
                    .font(.footnote).foregroundStyle(.secondary)
            }
        }
        .navigationTitle("已连接设备")
        .navigationBarTitleDisplayMode(.inline)
        .confirmationDialog(
            overlayTarget.map { "向 \(info.name) 发送\($0.title)" } ?? "",
            isPresented: Binding(get: { overlayTarget != nil }, set: { if !$0 { overlayTarget = nil } }),
            presenting: overlayTarget
        ) { action in
            Button("合并到对方") { sendList(action, overlay: false) }
            Button("覆盖对方列表", role: .destructive) { sendList(action, overlay: true) }
            Button("取消", role: .cancel) {}
        } message: { _ in
            Text("合并会保留对方的其他记录；覆盖会请求替换对方列表。")
        }
        .alert("确认明文发送账号？", isPresented: $confirmAccount) {
            Button("确认发送", role: .destructive) { sendBiliAccount() }
            Button("取消", role: .cancel) {}
        } message: {
            Text("将通过局域网明文 HTTP 向 \(info.name)（\(info.address)）发送当前哔哩哔哩账号。请确认处于可信局域网。")
        }
    }

    private func sendList(_ action: ListAction, overlay: Bool) {
        busy = true
        note = "正在发送\(action.title)…"
        let target = peer
        Task {
            do {
                let db = try await RoomStore.shared.database()
                try await withSiteRequest { request in
                    switch action {
                    case .follows:
                        try request.sendFollowAndTags(peer: target, library: db, overlay: overlay)
                    case .history:
                        try request.sendListWithOverlay(peer: target, library: db, collection: .history, overlay: overlay)
                    case .keywords:
                        try request.sendListWithOverlay(peer: target, library: db, collection: .keywords, overlay: overlay)
                    }
                }
                note = "对方已接收，请在对方设备上核对结果"
            } catch LiveError.InvalidInput {
                note = "本地列表为空，未发送数据"
            } catch {
                note = "发送失败：\(liveMessage(error))"
            }
            busy = false
        }
    }

    private func sendBiliAccount() {
        busy = true
        note = "正在发送哔哩哔哩账号…"
        let target = peer
        Task {
            do {
                try await withSiteRequest { try $0.sendBiliAccount(peer: target) }
                note = "哔哩哔哩账号已发送，请在对方设备上确认切换"
            } catch LiveError.NotFound {
                note = "当前未登录哔哩哔哩账号"
            } catch {
                note = "发送失败：\(liveMessage(error))"
            }
            busy = false
        }
    }
}
