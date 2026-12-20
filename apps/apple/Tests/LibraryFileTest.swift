import Foundation

/// Mac 宿主只在指定目录内创建独立的临时库。不给共享实例传入用户应用路径。
@main
struct LibraryFileTest {
    static func main() async throws {
        guard let base = CommandLine.arguments.dropFirst().first else { throw LiveError.InvalidInput }
        let folder = URL(fileURLWithPath: base, isDirectory: true)
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: folder) }
        checkReviewPages()
        try await check(folder)
        try await edits(folder)
        print("文件边界、取消、导入预览、ZIP 单表、普通词编辑、过期草稿、清空与撤销检查通过")
    }

    private static func checkReviewPages() {
        let empty = ImportReviewPage([], page: Int.max)
        precondition(empty.rows.isEmpty && empty.number == 1)
        let sparse: [Int32] = [2, 12, 13, 50000]
        let single = ImportReviewPage(sparse, page: 0)
        precondition(single.number == 1 && single.total == 1 && single.rows.elementsEqual(sparse))
        for count in [31, 32, 33, 64, 65, 50000] {
            let source = (1...count).map { Int32($0) }
            let last = ImportReviewPage(source, page: Int.max)
            precondition(last.number == last.total && last.rows.last == Int32(count))
            var position = 0
            for number in 1...last.total {
                let page = ImportReviewPage(source, page: number)
                precondition(page.number == number && page.rows.count <= 32 && !page.rows.isEmpty)
                precondition(page.rows.startIndex == position)
                position = page.rows.endIndex
            }
            precondition(position == count)
        }
    }

    private static func edits(_ folder: URL) async throws {
        let path = folder.appendingPathComponent("editing.sqlite3").path
        let store = try RoomStore(opened: LiveLibrary(path: path))
        let original = try await store.keywordSnapshot()
        let long = String(repeating: "🎤", count: 32)
        let expected = ["示例", ".*", "/a.+/", "é", "e\u{301}", long, "甲\u{2028}乙"]
        let text = " 示例　\r\n.*\n/a.+/\ré\ne\u{301}\n\n\(long)\n示例\n甲\u{2028}乙"
        let draft = try KeywordEdit(text, original: original)
        precondition(draft.duplicates == 1 && draft.removed == 0 && draft.added == expected.count)
        precondition(KeywordSnapshot.equal(draft.words, expected))
        let contents = try JSONDecoder().decode([String].self, from: draft.bytes)
        precondition(KeywordSnapshot.equal(contents, expected))
        var filter = RoomChatFilter()
        precondition(filter.update(list: true, blocked: ["é"]))
        precondition(filter.update(list: true, blocked: ["e\u{301}"]))
        precondition(filter.config.revision == 2 && filter.config.patterns.isEmpty)

        let all = (0..<256).map { String($0) }.joined(separator: "\n")
        let full = try KeywordEdit(all + "\n42", original: original)
        precondition(full.added == 256 && full.duplicates == 1)
        for invalid in [long + "x", "合成\t词", all + "\n256", String(repeating: " ", count: 65537)] {
            do {
                _ = try KeywordEdit(invalid, original: original)
                preconditionFailure("错误词表不应生成可提交的编辑")
            } catch is KeywordEdit.Problem {}
        }
        let before = try await store.keywords()
        precondition(before.isEmpty)
        let saved = try await store.saveKeywords(draft)
        let unchanged = try KeywordEdit(expected.reversed().joined(separator: "\n"), original: saved)
        precondition(!unchanged.changed)
        let same = try await store.saveKeywords(unchanged)
        precondition(same.revision == saved.revision && KeywordSnapshot.equal(same.words, expected))
        let stale = try KeywordEdit("旧草稿", original: original)
        do {
            _ = try await store.saveKeywords(stale)
            preconditionFailure("旧草稿不能覆盖新词表")
        } catch LiveError.Expired {}
        let undoSave = try await store.apply(.undo(saved.revision))
        precondition(undoSave == Int32(expected.count))
        let next = try await store.keywordSnapshot()
        let single = try await store.saveKeywords(KeywordEdit("最后一项", original: next))
        let clear = try KeywordEdit(" \n", original: single)
        precondition(clear.removed == 1 && clear.words.isEmpty)
        let empty = try await store.saveKeywords(clear)
        precondition(empty.words.isEmpty)
        do {
            _ = try await store.apply(.undo(single.revision))
            preconditionFailure("撤销不能跨越清空操作")
        } catch LiveError.Expired {}
        let restored = try await store.apply(.undo(empty.revision))
        let words = try await store.keywords()
        precondition(restored == 1 && words == ["最后一项"])
        let snapshot = try await store.keywordSnapshot()
        let imported = try await store.preview(.keywords, data: Data(#"["合成词"]"#.utf8))
        _ = try await store.apply(.merge(imported.plan))
        do {
            _ = try await store.saveKeywords(KeywordEdit("", original: snapshot))
            preconditionFailure("旧草稿不能清空刚导入的词")
        } catch LiveError.Expired {}
    }

    private static func check(_ folder: URL) async throws {
        let source = folder.appendingPathComponent("words.json")
        let kind = LibraryFile.json(.keywords)
        let fixture = Data(#"["合成","🎤","合成",".*"]"#.utf8)
        try fixture.write(to: source)
        guard case let .json(collection, data) = try await kind.load(source) else {
            preconditionFailure("JSON 输入类型错误")
        }
        let store = try RoomStore(opened: LiveLibrary(path: folder.appendingPathComponent("new.sqlite3").path))
        let before = await store.exchangeRevision
        let preview = try await store.preview(collection, data: data)
        let empty = try await store.keywords()
        precondition(preview.added == 3 && preview.skipped == 1 && empty.isEmpty)
        precondition(preview.duplicates == 1 && preview.unchanged == 0 && preview.hasMergeChanges)
        try Data(#"["已更改"]"#.utf8).write(to: source)
        let count = try await store.apply(.merge(preview.plan))
        let words = try await store.keywords()
        precondition(count == 3 && words == ["合成", "🎤", ".*"])
        var filter = RoomChatFilter()
        precondition(filter.update(list: false, blocked: words))
        precondition(!filter.config.messages && !filter.config.superChats && filter.config.revision == 1)
        precondition(filter.update(list: true, blocked: words))
        precondition(filter.config.messages && filter.config.superChats && filter.config.revision == 2)
        precondition(filter.config.blocked == words && filter.config.patterns.isEmpty)
        precondition(!filter.update(list: true, blocked: words))
        do {
            _ = try await store.apply(.undo(before))
            preconditionFailure("过期撤销不应影响其他窗口")
        } catch LiveError.Expired {}
        let current = await store.exchangeRevision
        let json = try await kind.export(store: store)
        let duplicate = try await store.preview(collection, data: json)
        precondition(duplicate.added == 0 && duplicate.skipped == 3)
        precondition(duplicate.unchanged == 3 && duplicate.duplicates == 0)
        precondition(duplicate.canMerge && !duplicate.hasMergeChanges && !duplicate.hasOverlayChanges)
        let ignored = try await store.apply(.merge(duplicate.plan))
        let stillCurrent = await store.exchangeRevision
        precondition(ignored == 0 && stillCurrent == current)
        let links = Data(#"""
            [{"siteId":"虎牙直播","roomId":"https://www.huya.com/123?x=example"},
             {"siteId":"bilibili","roomId":"https://b23.tv/Test123"},{}]
            """#.utf8)
        let review = try await store.preview(.favorites, data: links)
        precondition(review.normalized == 1 && review.unsupported == 1 && review.invalid == 1)
        precondition(review.reviewRows == [2] && review.added == 1 && review.overlayRemovals == nil)
        let backup = folder.appendingPathComponent("sample.zip")
        let bytes = try await LibraryFile.archive.export(store: store)
        try bytes.write(to: backup)
        guard case let .archive(zip, lists) = try await LibraryFile.archive.load(backup) else {
            preconditionFailure("ZIP 输入类型错误")
        }
        precondition(lists == [.favorites, .tags, .history, .keywords])
        let undone = try await store.apply(.undo(current))
        precondition(undone == 3)
        let cleared = try await store.keywords()
        precondition(filter.update(list: true, blocked: cleared))
        precondition(filter.config.blocked.isEmpty && filter.config.messages && filter.config.revision == 3)
        let incoming = try await store.preview(.keywords, archive: zip)
        let restored = try await store.apply(.merge(incoming.plan))
        precondition(restored == 3)
        let after = try await store.keywords()
        precondition(words == after)

        try Data().write(to: source)
        do {
            _ = try kind.decode(source) {}
            preconditionFailure("不应接受空文件")
        } catch LibraryFile.Problem.empty {}
        try Data(repeating: 32, count: kind.limit + 1).write(to: source)
        do {
            _ = try kind.decode(source) {}
            preconditionFailure("不应接受超限词表")
        } catch LibraryFile.Problem.tooLarge {}
        try Data(repeating: 32, count: 128 * 1024).write(to: source)
        var steps = 0
        do {
            _ = try LibraryFile.archive.decode(source) {
                steps += 1
                if steps == 3 { throw CancellationError() }
            }
            preconditionFailure("取消后不应继续 ZIP 解码")
        } catch is CancellationError {}
    }
}
