import SwiftUI

public struct TagManagerSheet: View {
    @Bindable var feed: FollowFeed
    @Environment(\.dismiss) private var dismiss

    @State private var editingTag: FollowTag?
    @State private var editName = ""
    @State private var deletingTag: FollowTag?
    @State private var editMode: EditMode = .active

    public var body: some View {
        NavigationStack {
            List {
                Section {
                    Button {
                        editingTag = FollowTag(id: UUID().uuidString, name: "")
                        editName = ""
                    } label: {
                        Label("添加标签", systemImage: "plus.circle")
                    }
                    .disabled(feed.saving)
                }

                Section {
                    ForEach(feed.tags) { tag in
                        HStack {
                            Text(tag.name)
                            Spacer()
                            Text("\(tag.members.count)")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        .contentShape(Rectangle())
                        .onTapGesture {
                            editingTag = tag
                            editName = tag.name
                        }
                    }
                    .onMove { source, destination in
                        var next = feed.tags
                        next.move(fromOffsets: source, toOffset: destination)
                        feed.saveTags(next)
                    }
                    .onDelete { offsets in
                        if let idx = offsets.first, feed.tags.indices.contains(idx) {
                            deletingTag = feed.tags[idx]
                        }
                    }
                } footer: {
                    Text("点击标签改名，拖动右侧手柄排序。在关注列表长按主播可设置标签。")
                }
            }
            .environment(\.editMode, $editMode)
            .navigationTitle("标签管理")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("完成") { dismiss() }
                }
            }
            .alert(editingTag?.name.isEmpty == true ? "添加标签" : "修改标签", isPresented: Binding(
                get: { editingTag != nil },
                set: { if !$0 { editingTag = nil } }
            )) {
                TextField("标签名称", text: $editName)
                Button("取消", role: .cancel) {}
                Button("保存") {
                    saveEditedTag()
                }
                .disabled(!isValidTagName)
            } message: {
                if isDuplicateName {
                    Text("已有同名标签或名称为系统保留词")
                }
            }
            .alert("删除标签", isPresented: Binding(
                get: { deletingTag != nil },
                set: { if !$0 { deletingTag = nil } }
            )) {
                Button("取消", role: .cancel) {}
                Button("删除", role: .destructive) {
                    if let target = deletingTag {
                        feed.saveTags(feed.tags.filter { $0.id != target.id })
                    }
                }
            } message: {
                Text("删除「\(deletingTag?.name ?? "")」后，组内主播会保留在全部关注中。")
            }
        }
    }

    private var trimmedName: String {
        editName.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private var isDuplicateName: Bool {
        guard let target = editingTag else { return false }
        let reserved = ["全部", "直播中", "未开播"]
        return reserved.contains(trimmedName) || feed.tags.contains { $0.id != target.id && $0.name == trimmedName }
    }

    private var isValidTagName: Bool {
        guard let target = editingTag else { return false }
        let bytes = trimmedName.utf8.count
        return !trimmedName.isEmpty && bytes <= 512 && !isDuplicateName && trimmedName != target.name && !feed.saving
    }

    private func saveEditedTag() {
        guard let target = editingTag, isValidTagName else { return }
        if target.name.isEmpty {
            feed.saveTags(feed.tags + [FollowTag(id: target.id, name: trimmedName)])
        } else {
            let next = feed.tags.map { $0.id == target.id ? FollowTag(id: $0.id, name: trimmedName, members: $0.members) : $0 }
            feed.saveTags(next)
        }
        editingTag = nil
    }
}

public struct AssignTagSheet: View {
    @Bindable var feed: FollowFeed
    let room: RoomInfo
    let onManage: () -> Void
    @Environment(\.dismiss) private var dismiss

    @State private var selectedTagId: String?

    public init(feed: FollowFeed, room: RoomInfo, onManage: @escaping () -> Void) {
        self.feed = feed
        self.room = room
        self.onManage = onManage
        _selectedTagId = State(initialValue: feed.tags.first(where: { $0.members.contains(room.memberId) })?.id)
    }

    public var body: some View {
        NavigationStack {
            List {
                Section(room.displayName) {
                    choiceRow(title: "全部（不分组）", selected: selectedTagId == nil) {
                        selectedTagId = nil
                    }
                    ForEach(feed.tags) { tag in
                        choiceRow(title: tag.name, selected: selectedTagId == tag.id) {
                            selectedTagId = tag.id
                        }
                    }
                }
                Section {
                    Button("标签管理") { onManage() }
                }
            }
            .navigationTitle("设置标签")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("取消") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("保存") {
                        let member = room.memberId
                        let next = feed.tags.map { tag in
                            var members = tag.members
                            if tag.id == selectedTagId { members.insert(member) } else { members.remove(member) }
                            return FollowTag(id: tag.id, name: tag.name, members: members)
                        }
                        feed.saveTags(next)
                        dismiss()
                    }
                    .disabled(feed.saving)
                }
            }
        }
    }

    private func choiceRow(title: String, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack {
                Text(title)
                    .foregroundStyle(.primary)
                Spacer()
                if selected {
                    Image(systemName: "checkmark")
                        .foregroundStyle(Color.accentColor)
                }
            }
        }
    }
}
