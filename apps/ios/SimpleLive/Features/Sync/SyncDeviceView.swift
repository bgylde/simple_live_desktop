import SwiftUI
import UIKit

public struct SyncDeviceView: View {
    @Bindable var app: AppContainer
    let peer: LanPeer

    @State private var busy = false
    @State private var syncFavorites = true
    @State private var syncHistory = true
    @State private var syncKeywords = true
    @State private var showMore = false
    @State private var confirmOverlay = false
    @State private var confirmDavPush = false
    @State private var confirmAccount: PlatformInfo?
    @State private var lastResult: (text: String, canUndo: Bool)?
    @State private var requestSlot = RequestSlot()

    public var body: some View {
        let info = peer.info()
        let supportsV2 = peer.supportsV2()
        List {
            Section("已连接设备") {
                HStack(spacing: 12) {
                    Image(systemName: info.platform == "tv" ? "tv" : (info.platform == "android" || info.platform == "ios" ? "iphone" : "desktopcomputer"))
                        .font(.title2)
                        .foregroundStyle(Color.accentColor)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(info.name).font(.headline)
                        let ver = info.version.isEmpty ? "" : "  v\(info.version)"
                        let modeTag = supportsV2 ? " · 支持双向同步" : " · 旧版兼容"
                        Text("\(info.platform.uppercased())  \(info.address)\(ver)\(modeTag)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
            }

            if let result = lastResult {
                Section("同步结果") {
                    HStack {
                        Text(result.text)
                            .font(.subheadline)
                        Spacer()
                        if result.canUndo {
                            Button("撤销") {
                                Task {
                                    do {
                                        let count = try await app.library.undo()
                                        lastResult = nil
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

            Section("同步内容") {
                Toggle("关注与分组", isOn: $syncFavorites)
                Toggle("观看历史", isOn: $syncHistory)
                Toggle("弹幕屏蔽词", isOn: $syncKeywords)
                Button {
                    runSync(mode: .bidirectional)
                } label: {
                    HStack {
                        Spacer()
                        if busy { ProgressView().padding(.trailing, 4) }
                        Text(supportsV2 ? "一键双向同步" : "同步至旧版设备")
                            .fontWeight(.semibold)
                        Spacer()
                    }
                }
                .disabled(busy || (!syncFavorites && !syncHistory && !syncKeywords))
            }

            Section {
                DisclosureGroup("更多操作（覆盖 / 配置 / 账号）", isExpanded: $showMore) {
                    Button(role: .destructive) {
                        confirmOverlay = true
                    } label: {
                        Label("用本机覆盖对方", systemImage: "arrow.up.doc")
                    }
                    .disabled(busy || (!syncFavorites && !syncHistory && !syncKeywords))

                    if app.settings.davConfigured {
                        Button {
                            confirmDavPush = true
                        } label: {
                            Label {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("推送本机 WebDAV 配置")
                                        .foregroundStyle(.primary)
                                    Text(app.settings.davUrl)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                            } icon: {
                                Image(systemName: "icloud.and.arrow.up")
                            }
                        }
                        .disabled(busy)
                    }

                    ForEach(PlatformInfo.all) { target in
                        HStack {
                            Button {
                                if app.accounts.snapshot(for: target.id).state == .authenticated {
                                    confirmAccount = target
                                } else {
                                    app.notice("未登录\(target.name)")
                                }
                            } label: {
                                Label("推送\(target.name)账号", systemImage: "person.crop.circle")
                                    .foregroundStyle(.primary)
                            }
                            .disabled(busy)
                            Spacer()
                            Button("拉取") {
                                pullAccount(target)
                            }
                            .buttonStyle(.borderless)
                            .disabled(busy)
                        }
                    }
                }
            }
        }
        .listStyle(.insetGrouped)
        .navigationTitle("同步")
        .navigationBarTitleDisplayMode(.inline)
        .onDisappear { requestSlot.cancel() }
        .alert("用本机覆盖对方？", isPresented: $confirmOverlay) {
            Button("取消", role: .cancel) {}
            Button("确认覆盖", role: .destructive) {
                runSync(mode: .pushOverlay)
            }
        } message: {
            Text("将用本机勾选的数据覆盖 \(info.name) 上的对应列表。")
        }
        .alert("推送 WebDAV 配置？", isPresented: $confirmDavPush) {
            Button("取消", role: .cancel) {}
            Button("确认推送", role: .destructive) {
                pushDavConfig()
            }
        } message: {
            Text("将以明文 HTTP 把本机 WebDAV 地址与凭据发送至 \(info.address)，对方确认后将加密保存。")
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

    private func runSync(mode: LanSyncModeFfi) {
        guard syncFavorites || syncHistory || syncKeywords else {
            app.notice("请至少选择一项数据")
            return
        }
        guard !busy else { return }
        busy = true
        let scope = SyncScopeFfi(favorites: syncFavorites, history: syncHistory, keywords: syncKeywords)
        let deviceName = UIDevice.current.name.isEmpty ? "Simple Live iOS" : UIDevice.current.name
        let version = app.updates.versionName
        Task {
            defer { busy = false }
            do {
                let db = try await app.library.dbHandle()
                let report = try await requestSlot.run { req in
                    try req.lanSyncV2(
                        peer: peer,
                        library: db,
                        scope: scope,
                        mode: mode,
                        localName: deviceName,
                        localPlatform: "ios",
                        localVersion: version
                    )
                }
                if report.localChanged {
                    app.markFollowChanged()
                }
                lastResult = (report.summary, report.localChanged)
                app.notice(report.summary)
            } catch let error as LiveError {
                switch error {
                case .InvalidInput: app.notice("没有可同步的数据")
                case .Expired: app.notice("设备已变化，请返回重连")
                default: app.notice("同步失败，请检查对方接收状态")
                }
            } catch {
                app.notice("同步失败，请检查对方接收状态")
            }
        }
    }

    private func pushDavConfig() {
        guard app.settings.davConfigured && !busy else { return }
        let url = app.settings.davUrl
        let user = app.settings.davUsername
        let hasPassword = app.settings.davHasPassword
        busy = true
        Task {
            defer { busy = false }
            do {
                try await requestSlot.run { req in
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
                    try req.sendWebdavConfig(peer: peer, url: url, username: user, password: secret)
                }
                app.notice("已推送 WebDAV 配置，请在对方设备确认保存")
            } catch {
                app.notice("推送 WebDAV 配置失败")
            }
        }
    }

    private func pullAccount(_ target: PlatformInfo) {
        guard !busy else { return }
        busy = true
        let model = UIDevice.current.name
        Task {
            defer { busy = false }
            do {
                let account = try await requestSlot.run { req in
                    try req.pullSiteAccount(peer: peer, site: target.id, localName: model)
                }
                let pending = try await requestSlot.run { req in
                    try req.verifyLanAccount(account: account)
                }
                try pending.confirm()
                await app.accounts.refreshAll()
                app.notice("已拉取并登录\(target.name)账号")
            } catch let error as LiveError {
                switch error {
                case .Timeout: app.notice("等待对方确认超时")
                case .Expired: app.notice("设备已变化，请返回重连")
                default: app.notice("对方未登录或拒绝了\(target.name)账号")
                }
            } catch {
                app.notice("拉取\(target.name)账号失败")
            }
        }
    }

    private func sendAccount(_ target: PlatformInfo) {
        guard !busy else { return }
        busy = true
        Task {
            defer { busy = false }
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
        }
    }
}
