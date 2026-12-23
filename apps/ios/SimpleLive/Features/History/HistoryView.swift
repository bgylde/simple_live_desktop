import SwiftUI

public struct HistoryView: View {
    @Bindable var app: AppContainer
    @State private var records: [WatchInfo] = []
    @State private var query = ""
    @State private var loading = false
    @State private var errorMessage: String?
    @State private var removingRoom: RoomInfo?
    @State private var confirmClear = false

    public var body: some View {
        let today = FormattingHelpers.todayIsoDate()
        let filtered = records.filter {
            FormattingHelpers.matchesSearch(
                site: $0.room.site, id: $0.room.id, title: $0.room.title, anchor: $0.room.anchor, query: query
            )
        }

        Group {
            if filtered.isEmpty && !loading {
                EmptyStateView(
                    systemImage: "clock",
                    message: errorMessage ?? (records.isEmpty ? "还没有观看记录" : "没有符合条件的观看记录"),
                    actionTitle: "刷新",
                    action: load
                )
            } else {
                List {
                    ForEach(filtered, id: \.room.roomKey) { record in
                        let room = record.room
                        let info = PlatformInfo.info(for: room.site)
                        let asset = info?.assetName ?? "Logo"
                        Button {
                            app.openRoom(room)
                        } label: {
                            HStack(spacing: 12) {
                                AvatarImageView(urlString: room.avatar, fallbackAsset: asset, size: AppMetrics.avatarSize)
                                VStack(alignment: .leading, spacing: 5) {
                                    Text(room.displayName)
                                        .font(.subheadline.weight(.medium))
                                        .foregroundStyle(.primary)
                                        .lineLimit(1)
                                    HStack(spacing: 6) {
                                        Image(asset)
                                            .resizable()
                                            .scaledToFit()
                                            .frame(width: AppMetrics.platformBadgeSize, height: AppMetrics.platformBadgeSize)
                                            .clipShape(RoundedRectangle(cornerRadius: 4, style: .continuous))
                                        Text(info?.name ?? room.site)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                        Spacer(minLength: 8)
                                        Text(FormattingHelpers.historyLabel(watchedAt: record.watchedAt, today: today))
                                            .font(.caption.monospacedDigit())
                                            .foregroundStyle(.secondary)
                                    }
                                }
                            }
                            .padding(.vertical, 2)
                        }
                        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                            Button(role: .destructive) {
                                removingRoom = room
                            } label: {
                                Label("删除", systemImage: "trash")
                            }
                        }
                    }
                }
                .listStyle(.insetGrouped)
                .refreshable { load() }
            }
        }
        .navigationTitle("观看记录")
        .navigationBarTitleDisplayMode(.inline)
        .searchable(text: $query, prompt: "主播、平台或房间号")
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button("清空", role: .destructive) { confirmClear = true }
                    .disabled(records.isEmpty || loading)
            }
        }
        .alert("删除记录", isPresented: Binding(
            get: { removingRoom != nil },
            set: { if !$0 { removingRoom = nil } }
        )) {
            Button("取消", role: .cancel) {}
            Button("删除", role: .destructive) {
                if let room = removingRoom {
                    Task {
                        try? await app.library.removeHistory(site: room.site, id: room.id)
                        load()
                    }
                }
            }
        } message: {
            Text("确定要删除「\(removingRoom?.displayName ?? "")」的观看记录吗？")
        }
        .alert("清空观看记录", isPresented: $confirmClear) {
            Button("取消", role: .cancel) {}
            Button("清空", role: .destructive) {
                Task {
                    try? await app.library.clearHistory()
                    load()
                }
            }
        } message: {
            Text("确定要清空全部 \(records.count) 条观看记录吗？")
        }
        .onAppear { load() }
    }

    private func load() {
        loading = true
        errorMessage = nil
        Task {
            do {
                records = try await app.library.watchHistory()
            } catch {
                errorMessage = error.userFacingMessage
            }
            loading = false
        }
    }
}
