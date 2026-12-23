import SwiftUI

private enum LanSyncAction: String, Identifiable {
    case follow
    case history
    case keywords

    var id: String { rawValue }
    var label: String {
        switch self {
        case .follow: return "关注列表"
        case .history: return "观看记录"
        case .keywords: return "弹幕屏蔽词"
        }
    }
}

public struct SyncDeviceView: View {
    @Bindable var app: AppContainer
    let peer: LanPeer

    @State private var busy = false
    @State private var requestSlot = RequestSlot()
    @State private var pendingAction: LanSyncAction?
    @State private var confirmAccount: PlatformInfo?

    public var body: some View {
        let info = peer.info()
        List {
            Section("已连接设备") {
                HStack(spacing: 12) {
                    Image(systemName: info.platform == "tv" ? "tv" : (info.platform == "android" || info.platform == "ios" ? "iphone" : "desktopcomputer"))
                        .font(.title2)
                        .foregroundStyle(Color.accentColor)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(info.name).font(.headline)
                        let ver = info.version.isEmpty ? "" : "  v\(info.version)"
                        Text("\(info.platform.uppercased())  \(info.address)\(ver)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
            }

            if busy {
                Section { HStack { Spacer(); ProgressView(); Spacer() } }
            }

            Section("同步至对方设备") {
                Button { pendingAction = .follow } label: {
                    Label("同步关注列表", systemImage: "heart")
                        .foregroundStyle(.primary)
                }
                .disabled(busy)

                Button { pendingAction = .history } label: {
                    Label("同步观看记录", systemImage: "clock")
                        .foregroundStyle(.primary)
                }
                .disabled(busy)

                Button { pendingAction = .keywords } label: {
                    Label("同步弹幕屏蔽词", systemImage: "nosign")
                        .foregroundStyle(.primary)
                }
                .disabled(busy)

                ForEach(PlatformInfo.all) { info in
                    Button {
                        if app.accounts.snapshot(for: info.id).state == .authenticated {
                            confirmAccount = info
                        } else {
                            app.notice("未登录\(info.name)")
                        }
                    } label: {
                        Label("同步\(info.name)账号", systemImage: "person.crop.circle")
                            .foregroundStyle(.primary)
                    }
                    .disabled(busy)
                }
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("同步")
        .navigationBarTitleDisplayMode(.inline)
        .onDisappear { requestSlot.cancel() }
        .alert("数据覆盖", isPresented: Binding(
            get: { pendingAction != nil },
            set: { if !$0 { pendingAction = nil } }
        )) {
            Button("取消", role: .cancel) { pendingAction = nil }
            Button("不覆盖") {
                if let action = pendingAction { sendList(action, overlay: false) }
            }
            Button("覆盖", role: .destructive) {
                if let action = pendingAction { sendList(action, overlay: true) }
            }
        } message: {
            if pendingAction == .follow && info.platform == "tv" {
                Text("是否覆盖远端数据？（电视端不含独立标签）")
            } else {
                Text("是否覆盖远端数据？")
            }
        }
        .alert(
            "同步\(confirmAccount?.name ?? "")账号",
            isPresented: Binding(
                get: { confirmAccount != nil },
                set: { if !$0 { confirmAccount = nil } }
            ),
            presenting: confirmAccount
        ) { target in
            Button("取消", role: .cancel) {}
            Button("确认发送", role: .destructive) { sendAccount(target) }
        } message: { _ in
            Text("将以明文 HTTP 发送当前登录账号至 \(info.address)。仅在可信局域网中使用，是否继续？")
        }
    }

    private func sendList(_ action: LanSyncAction, overlay: Bool) {
        pendingAction = nil
        guard !busy else { return }
        busy = true
        Task {
            do {
                try await app.library.withLibrary { db in
                    let req = SiteRequest()
                    switch action {
                    case .follow:
                        try req.sendFollowAndTags(peer: peer, library: db, overlay: overlay)
                    case .history:
                        try req.sendListWithOverlay(peer: peer, library: db, collection: .history, overlay: overlay)
                    case .keywords:
                        try req.sendListWithOverlay(peer: peer, library: db, collection: .keywords, overlay: overlay)
                    }
                }
                app.notice("已发送\(action.label)，请在对方设备核对结果")
            } catch let error as LiveError {
                switch error {
                case .InvalidInput: app.notice("本机列表为空，未发送")
                case .Expired: app.notice("设备已变化，请返回重连")
                default: app.notice("同步失败，请检查对方接收状态")
                }
            } catch {
                app.notice("同步失败，请检查对方接收状态")
            }
            busy = false
        }
    }

    private func sendAccount(_ target: PlatformInfo) {
        guard !busy else { return }
        busy = true
        Task {
            do {
                try await requestSlot.run { req in
                    try req.sendSiteAccount(peer: peer, site: target.id)
                }
                app.notice("已发送\(target.name)账号，请在对方设备确认")
            } catch let error as LiveError {
                switch error {
                case .NotFound: app.notice("未登录\(target.name)")
                case .Expired: app.notice("设备已变化，请返回重连")
                default: app.notice("同步失败，请检查对方接收状态")
                }
            } catch {
                app.notice("同步失败，请检查对方接收状态")
            }
            busy = false
        }
    }
}
