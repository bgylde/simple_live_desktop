import SwiftUI

public struct KeywordShieldSheet: View {
    @Bindable var app: AppContainer
    var embeddedInDrawer: Bool = false
    var trailingSafeInset: CGFloat = 0
    var bottomSafeInset: CGFloat = 0
    var onSaved: (() -> Void)? = nil
    var onClose: (() -> Void)? = nil
    @Environment(\.dismiss) private var dismiss

    @State private var originalWords: [String] = []
    @State private var words: [String] = []
    @State private var originalPatterns: [String] = []
    @State private var patterns: [String] = []
    @State private var input = ""
    @State private var loading = true
    @State private var saving = false
    @State private var errorMessage: String?

    private func closeSelf() {
        if let onClose {
            onClose()
        } else {
            dismiss()
        }
    }

    public var body: some View {
        Group {
            if embeddedInDrawer {
                VStack(spacing: 0) {
                    HStack(spacing: 8) {
                        Button("取消") { closeSelf() }
                            .font(.subheadline)
                            .disabled(saving)
                        Spacer()
                        Text("关键词屏蔽")
                            .font(.subheadline.weight(.semibold))
                            .lineLimit(1)
                        Spacer()
                        Button("保存") { save() }
                            .font(.subheadline.weight(.semibold))
                            .disabled(saving || loading)
                            .accessibilityIdentifier("room.drawerCloseButton")
                    }
                    .padding(.leading, 16)
                    .padding(.trailing, max(16, trailingSafeInset))
                    .frame(height: 44)
                    Rectangle()
                        .fill(Color.white.opacity(0.14))
                        .frame(height: 0.5)
                    drawerKeywordContent
                }
            } else {
                NavigationStack {
                    keywordList
                        .navigationTitle("关键词屏蔽")
                        .navigationBarTitleDisplayMode(.inline)
                        .toolbar {
                            ToolbarItem(placement: .cancellationAction) {
                                Button("取消") { closeSelf() }
                                    .disabled(saving)
                            }
                            ToolbarItem(placement: .confirmationAction) {
                                Button("保存") { save() }
                                    .disabled(saving || loading)
                            }
                        }
                }
            }
        }
        .task {
            originalPatterns = app.settings.danmaku.patterns
            patterns = originalPatterns
            do {
                let loaded = try await app.library.keywords()
                originalWords = loaded
                words = loaded
            } catch {
                errorMessage = error.userFacingMessage
            }
            loading = false
        }
    }

    private var drawerKeywordContent: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) {
                        TextField("关键词或 /正则表达式/", text: $input)
                            .font(.subheadline)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                            .onSubmit { addInput() }
                            .padding(.horizontal, 10)
                            .frame(height: 34)
                            .background(Color.white.opacity(0.10), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        Button("添加") { addInput() }
                            .font(.subheadline.weight(.medium))
                            .disabled(input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                    if let errorMessage {
                        Text(errorMessage).font(.caption).foregroundStyle(.red)
                    }
                    Text("用 / 包住正则，如 /[0-9]+/，普通词与正则各最多 256 项。")
                        .font(.caption2)
                        .foregroundStyle(.white.opacity(0.55))
                }
                .padding(12)
                .background(Color.white.opacity(0.09), in: RoundedRectangle(cornerRadius: 12, style: .continuous))

                if loading {
                    HStack { Spacer(); ProgressView(); Spacer() }.padding(.vertical, 20)
                } else {
                    if !patterns.isEmpty {
                        Text("正则表达式（\(patterns.count)）")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.white.opacity(0.6))
                            .padding(.horizontal, 4)
                        VStack(spacing: 0) {
                            ForEach(Array(patterns.enumerated()), id: \.element) { idx, pat in
                                HStack {
                                    Text("/\(pat)/")
                                        .font(.system(.subheadline, design: .monospaced))
                                        .foregroundStyle(.white)
                                    Spacer()
                                    Button(role: .destructive) {
                                        patterns.removeAll { $0 == pat }
                                    } label: {
                                        Image(systemName: "xmark.circle.fill")
                                            .foregroundStyle(.white.opacity(0.55))
                                    }
                                    .buttonStyle(.plain)
                                }
                                .padding(.horizontal, 12)
                                .frame(minHeight: 40)
                                if idx < patterns.count - 1 {
                                    Rectangle().fill(Color.white.opacity(0.10)).frame(height: 0.5).padding(.leading, 12)
                                }
                            }
                        }
                        .background(Color.white.opacity(0.09), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }

                    Text("屏蔽关键词（\(words.count)）")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.white.opacity(0.6))
                        .padding(.horizontal, 4)
                    VStack(spacing: 0) {
                        if words.isEmpty {
                            Text("暂无屏蔽关键词")
                                .font(.subheadline)
                                .foregroundStyle(.white.opacity(0.55))
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(12)
                        } else {
                            ForEach(Array(words.enumerated()), id: \.element) { idx, word in
                                HStack {
                                    Text(word)
                                        .font(.subheadline)
                                        .foregroundStyle(.white)
                                    Spacer()
                                    Button(role: .destructive) {
                                        words.removeAll { $0 == word }
                                    } label: {
                                        Image(systemName: "xmark.circle.fill")
                                            .foregroundStyle(.white.opacity(0.55))
                                    }
                                    .buttonStyle(.plain)
                                }
                                .padding(.horizontal, 12)
                                .frame(minHeight: 40)
                                if idx < words.count - 1 {
                                    Rectangle().fill(Color.white.opacity(0.10)).frame(height: 0.5).padding(.leading, 12)
                                }
                            }
                        }
                    }
                    .background(Color.white.opacity(0.09), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
            }
            .padding(.leading, 16)
            .padding(.trailing, max(16, trailingSafeInset))
            .padding(.top, 12)
            .padding(.bottom, max(20, bottomSafeInset))
        }
        .scrollIndicators(.hidden)
    }

    private var keywordList: some View {
        List {
            Section {
                HStack {
                    TextField("关键词或 /正则表达式/", text: $input)
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.never)
                        .onSubmit { addInput() }
                    Button("添加") { addInput() }
                        .disabled(input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                if let errorMessage {
                    Text(errorMessage).font(.caption).foregroundStyle(.red)
                }
            } footer: {
                Text("用 / 包住正则表达式，如 /[0-9]+/。正则仅保存在本机，普通词与正则各最多 256 项。")
            }

            if loading {
                Section { HStack { Spacer(); ProgressView(); Spacer() } }
            } else {
                if !patterns.isEmpty {
                    Section("正则表达式（\(patterns.count)）") {
                        ForEach(patterns, id: \.self) { pat in
                            HStack {
                                Text("/\(pat)/")
                                    .font(.system(.body, design: .monospaced))
                                Spacer()
                                Button(role: .destructive) {
                                    patterns.removeAll { $0 == pat }
                                } label: { Image(systemName: "xmark.circle.fill") }
                                    .buttonStyle(.plain)
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                }

                Section("屏蔽关键词（\(words.count)）") {
                    if words.isEmpty {
                        Text("暂无屏蔽关键词").foregroundStyle(.secondary)
                    } else {
                        ForEach(words, id: \.self) { word in
                            HStack {
                                Text(word)
                                Spacer()
                                Button(role: .destructive) {
                                    words.removeAll { $0 == word }
                                } label: { Image(systemName: "xmark.circle.fill") }
                                    .buttonStyle(.plain)
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                }
            }
        }
    }

    @discardableResult
    private func addInput() -> Bool {
        let extras = input.split(whereSeparator: { $0.isNewline }).map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        guard !extras.isEmpty else { return true }

        var nextWords = words
        var nextPatterns = patterns
        for item in extras {
            if item.count >= 2 && item.hasPrefix("/") && item.hasSuffix("/") {
                let pat = String(item.dropFirst().dropLast())
                if pat.isEmpty || pat.count > 64 {
                    errorMessage = "正则表达式长度需在 1–64 个字符之间"
                    return false
                }
                if !nextPatterns.contains(pat) { nextPatterns.append(pat) }
            } else {
                if item.count > 64 {
                    errorMessage = "每项最多 64 个字符"
                    return false
                }
                if !nextWords.contains(item) { nextWords.append(item) }
            }
        }
        guard nextWords.count <= 256 && nextPatterns.count <= 256 else {
            errorMessage = "普通关键词和正则表达式各最多 256 项"
            return false
        }
        words = nextWords
        patterns = nextPatterns
        input = ""
        errorMessage = nil
        return true
    }

    private func save() {
        guard addInput() else { return }
        if words == originalWords && patterns == originalPatterns {
            closeSelf()
            return
        }
        saving = true
        let nextWords = words
        let nextPatterns = patterns
        Task {
            do {
                if nextPatterns != originalPatterns {
                    let ok = try await FFIWork.run { validOverlayPatterns(patterns: nextPatterns) }
                    guard ok else {
                        errorMessage = "请检查正则表达式格式及复杂度"
                        saving = false
                        return
                    }
                }
                if nextWords != originalWords {
                    try await app.library.saveKeywords(nextWords)
                }
                if nextPatterns != originalPatterns {
                    var next = app.settings.danmaku
                    next.patterns = nextPatterns
                    app.settings.danmaku = next
                }
                app.notice("已保存屏蔽词")
                onSaved?()
                closeSelf()
            } catch {
                errorMessage = error.userFacingMessage
            }
            saving = false
        }
    }
}
