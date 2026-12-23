import SwiftUI

public struct LinkToolsView: View {
    @Bindable var app: AppContainer
    @State private var input = ""
    @State private var entry: RoomEntry?
    @State private var qualityIndex = 0
    @State private var busy = false
    @State private var errorMessage: String?
    @State private var requestSlot = RequestSlot()

    public var body: some View {
        Form {
            Section {
                TextField("粘贴哔哩哔哩、斗鱼、虎牙或抖音的分享内容", text: $input, axis: .vertical)
                    .lineLimit(3...6)
                    .autocorrectionDisabled()
                    .textInputAutocapitalization(.never)
                    .onChange(of: input) { _, next in
                        if next.count > 8192 { input = String(next.prefix(8192)) }
                        resetResult()
                    }
                HStack(spacing: 12) {
                    Button {
                        resolve(copyMode: false)
                    } label: {
                        Label("链接跳转", systemImage: "play.circle")
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(busy || trimmed.isEmpty)

                    Button {
                        resolve(copyMode: true)
                    } label: {
                        Label("获取直链", systemImage: "link")
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.bordered)
                    .disabled(busy || trimmed.isEmpty)
                }
                .padding(.vertical, 4)
                if busy { ProgressView() }
                if let errorMessage {
                    Text(errorMessage).font(.footnote).foregroundStyle(.red)
                }
            } footer: {
                Text("支持四个平台的直播间地址、斗鱼专题房间、哔哩哔哩和抖音短链接。每次只解析一条链接。")
            }

            if let entry, let ticket = entry.ticket {
                Section(entry.room.displayName) {
                    Picker("清晰度", selection: $qualityIndex) {
                        ForEach(Array(entry.qualities.enumerated()), id: \.offset) { idx, q in
                            Text(q.label).tag(idx)
                        }
                    }
                    .onChange(of: qualityIndex) { _, nextIdx in
                        guard entry.qualities.indices.contains(nextIdx) else { return }
                        let qid = entry.qualities[nextIdx].id
                        busy = true
                        Task {
                            do {
                                let updated = try await requestSlot.run { req in
                                    try req.selectQuality(ticket: ticket, qualityId: qid)
                                }
                                self.entry = updated
                            } catch {
                                errorMessage = error.userFacingMessage
                            }
                            busy = false
                        }
                    }
                }

                Section {
                    ForEach(Array(entry.sources.enumerated()), id: \.offset) { idx, source in
                        Button {
                            let ok = (try? ticket.copyLink(index: Int32(idx), clipboard: LinkToolClipboard())) ?? false
                            app.notice(ok ? "播放直链已复制，请勿公开转发" : "线路过期或复制失败，请重新获取")
                        } label: {
                            Label(source.label.isEmpty ? "线路 \(idx + 1)" : source.label, systemImage: "doc.on.doc")
                        }
                    }
                } header: {
                    Text("播放线路")
                } footer: {
                    Text("点击线路复制临时播放直链。直链可能含访问参数，请勿公开分享。")
                }
            }
        }
        .navigationTitle("链接解析")
        .navigationBarTitleDisplayMode(.inline)
        .onDisappear { resetResult() }
    }

    private var trimmed: String {
        input.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func resetResult() {
        requestSlot.cancel()
        entry = nil
        errorMessage = nil
        busy = false
    }

    private func resolve(copyMode: Bool) {
        resetResult()
        let text = trimmed
        busy = true
        Task {
            do {
                let room = try await requestSlot.run { req in
                    try req.resolveShare(text: text)
                }
                guard let room else {
                    errorMessage = "未识别到直播间链接"
                    busy = false
                    return
                }
                if !copyMode {
                    busy = false
                    app.openRoom(room)
                    return
                }
                let result = try await requestSlot.run { req in
                    try req.openRoom(site: room.site, id: room.id)
                }
                if result.ticket == nil {
                    errorMessage = "暂无可复制的线路，请在原站查看"
                } else {
                    qualityIndex = 0
                    entry = result
                }
                busy = false
            } catch {
                busy = false
                errorMessage = error.userFacingMessage
            }
        }
    }
}

private final class LinkToolClipboard: LinkClipboard, @unchecked Sendable {
    func writeLink(value: String) -> Bool {
        DispatchQueue.main.sync {
            FormattingHelpers.copySensitiveString(value, expireAfter: 120)
        }
        return true
    }
}
