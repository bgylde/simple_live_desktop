"""复用预生成的宿主绑定。只用内存 ZIP 与 target 下的临时 SQLite。"""
import gc
import io
import json
from pathlib import Path
import sqlite3
import sys
import tempfile
import zipfile


ROOT = Path(__file__).resolve().parents[3]
BRIDGE = ROOT / "target/apple/check"
if not __debug__ or not (BRIDGE / "simple_live_ffi.py").is_file():
    raise SystemExit("需要 Python 断言和 tools/apple-bridge.py check 生成的宿主绑定")
sys.path.insert(0, str(BRIDGE))
import simple_live_ffi as ffi


C = ffi.Collection
NAMES = {
    C.FAVORITES: "SimpleLive_follows.json",
    C.TAGS: "SimpleLive_Tags.json",
    C.HISTORY: "SimpleLive_histories.json",
    C.KEYWORDS: "SimpleLive_blocked_word.json",
}


def check_signatures():
    swift = (BRIDGE / "simple_live_ffi.swift").read_text(encoding="utf-8")
    for token in (
        "func exportList(collection: Collection)", "func listBackup()", "func readChunk()",
        "func preview(collection: Collection, data: Data)", "func append(chunk: Data)",
        "func preview(library: LiveLibrary, collection: Collection)", "func finish() throws  -> [Collection]",
        "func merge(plan: ImportPlan)", "func prepareReplacement()", "func replace(plan: ReplacementPlan)",
        "func undo()", "func keywords()", "func saveKeywords(data: Data)", "case keywords",
        "case tags", "case favorites", "case history",
        "func startLanReceiver(name: String, platform: String, version: String)",
        "func encodeQr(text: String)",
        "func sendListWithOverlay(peer: LanPeer, library: LiveLibrary, collection: Collection, overlay: Bool)",
        "func sendFollowAndTags(peer: LanPeer, library: LiveLibrary, overlay: Bool)",
        "func sendBiliAccount(peer: LanPeer)",
        "func verifyLanBiliAccount(account: LanBiliAccount)",
        "func receiveNext(library: LiveLibrary)",
        "func peekPending()", "func ignoreNext()", "func displayName() -> String?",
        "public struct LanDeviceInfo", "public struct LanPendingInfo",
        "public struct QrMatrix", "public enum LanIncoming",
    ):
        assert token in swift, token
    record = swift.split("public struct ImportSummary {", 1)[1].split("\n}", 1)[0]
    fields = ("duplicates", "unchanged", "invalid", "unsupported", "localTimes", "normalized", "mergeUpdates")
    for field in fields:
        assert f"public var {field}: Int32" in record, field
    assert "public var reviewRows: [Int32]" in record
    for field in ("hasMergeChanges", "hasOverlayChanges"):
        assert f"public var {field}: Bool" in record, field


def encoded(value):
    return json.dumps(value, ensure_ascii=False).encode()


def rejects(error, operation):
    try:
        operation()
    except error:
        return
    raise AssertionError("预期拒绝操作")


def pack(files):
    stream = io.BytesIO()
    with zipfile.ZipFile(stream, "w", zipfile.ZIP_DEFLATED) as archive:
        for name, data in files.items():
            archive.writestr(name, data)
    return stream.getvalue()


def unpack(data):
    archive = ffi.ZipImport()
    for i in range(0, len(data), 37):
        archive.append(data[i:i + 37])
    return archive, archive.finish()


def export(db):
    reader = db.list_backup()
    data = bytearray()
    while chunk := reader.read_chunk():
        assert len(chunk) <= 65536
        data.extend(chunk)
    assert 0 < len(data) <= 32 * 1024 * 1024
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        assert sorted(archive.namelist()) == sorted(NAMES.values())
        for kind, filename in NAMES.items():
            assert json.loads(archive.read(filename)) == {"data": json.loads(db.export_list(kind))}
    return bytes(data)


def verify_edits(folder):
    path = str(folder / "editor.sqlite3")
    db = ffi.LiveLibrary(path)
    words = ["短语", "🎤" * 32, ".*", "/a.+/", "é", "e\u0301", '双引号"与反斜线\\']
    db.save_keywords(encoded([" 短语 ", *words]))
    assert db.keywords() == words
    db.follow(ffi.contract_sample().room, True)
    db.watched(ffi.contract_sample().room)
    unaffected = {kind: db.export_list(kind) for kind in (C.FAVORITES, C.HISTORY, C.TAGS)}
    # 仅给合成库加入未知设置，确认词表修改不会覆盖其他偏好或导出表达式。
    key = "player.preferences.v1"
    other = {"patterns": ["^合成.*$"], "opacity": 0.75, "extra": {"labels": ["☀"]}}
    conn = sqlite3.connect(path)
    try:
        raw, = conn.execute("SELECT value FROM settings WHERE key=?", (key,)).fetchone()
        conn.execute("UPDATE settings SET value=? WHERE key=?",
                     (json.dumps(json.loads(raw) | other, ensure_ascii=False), key))
        conn.commit()
        def preserved():
            record, = conn.execute("SELECT value FROM settings WHERE key=?", (key,)).fetchone()
            prefs = json.loads(record)
            assert {k: prefs[k] for k in other} == other
            assert all(db.export_list(kind) == data for kind, data in unaffected.items())
        stale = db.preview(C.KEYWORDS, encoded(["旧预览"]))
        for invalid in (b"", encoded([""]), encoded(["\t"]), encoded(["🎤" * 32 + "x"]),
                        encoded([str(i) for i in range(257)]), encoded([{"regexp": ".*"}])):
            rejects(ffi.LiveError.InvalidInput, lambda: db.save_keywords(invalid))
        assert db.keywords() == words
        db.save_keywords(encoded(["新词", *words[1:]]))
        rejects(ffi.LiveError.Storage, lambda: db.merge(stale.plan))
        preserved()
        assert db.undo() == 2 and db.keywords() == words
        archive, _ = unpack(export(db))
        empty = db.preview(C.KEYWORDS, b"[]")
        assert empty.overlay_removals is None
        rejects(ffi.LiveError.InvalidInput, empty.plan.prepare_replacement)
        assert db.keywords() == words
        db.save_keywords(b"[]")
        assert db.keywords() == [] and db.export_list(C.KEYWORDS) == b"[]"
        preserved()
        del db
        gc.collect()
        db = ffi.LiveLibrary(path)
        assert db.keywords() == [] and db.undo() == len(words) and db.keywords() == words
        assert db.undo() == 0
        preserved()
        copy = ffi.LiveLibrary(str(folder / "copy.sqlite3"))
        assert copy.merge(archive.preview(copy, C.KEYWORDS).plan) == len(words)
        assert copy.keywords() == words
        db.save_keywords(encoded(["最后一项"]))
        db.save_keywords(b"[]")
        assert db.keywords() == [] and db.undo() == 1 and db.keywords() == ["最后一项"]
        preserved()
    finally:
        conn.close()


def verify(folder):
    path = str(folder / "first.sqlite3")
    db = ffi.LiveLibrary(path)
    base = {"siteId": "huya", "roomId": "120", "id": "huya_120",
            "userName": "示例 🎤", "face": "https://example.invalid/icon?temporary=1"}
    local = base | {"addTime": "2026-01-17T22:00:00+08:00", "tag": "游戏"}
    newer = base | {"updateTime": "2026-01-17T22:04:00.013+08:00"}
    older = base | {"updateTime": "2026-01-17T14:03:00Z"}
    words = ["晚", "🎤", ".*"]
    links = db.preview(C.FAVORITES, encoded([
        {"siteId": "虎牙直播", "roomId": "https://www.huya.com/123?x=example"},
        {"siteId": "bilibili", "roomId": "https://b23.tv/Test123"},
        {"siteId": "other", "roomId": "120"},
    ]))
    assert links.normalized == links.added == 1 and links.unsupported == 2
    assert links.review_rows == [2, 3] and links.overlay_removals is None
    # 跨过多个分页边界，确认序号保留在来源数组中的位置，预览不写入。
    source = [{"siteId": "other", "roomId": str(i)} if i % 4 else {} for i in range(1, 101)]
    review = db.preview(C.FAVORITES, encoded(source))
    assert review.review_rows == [i for i in range(1, 101) if i % 4]
    assert review.unsupported == 75 and review.invalid == 25 and review.skipped == 100
    assert not review.has_merge_changes and db.export_list(C.FAVORITES) == b"[]"
    summary = db.preview(C.FAVORITES, encoded([local, local, {}]))
    assert (summary.added, summary.conflicts, summary.skipped) == (1, 0, 2)
    assert (summary.duplicates, summary.invalid, summary.unchanged) == (1, 1, 0)
    assert summary.has_merge_changes
    assert summary.overlay_removals is None and db.export_list(C.FAVORITES) == b"[]"
    rejects(ffi.LiveError.InvalidInput, summary.plan.prepare_replacement)
    assert db.merge(summary.plan) == 1
    rejects(ffi.LiveError.Expired, lambda: db.merge(summary.plan))
    assert b"temporary" not in db.export_list(C.FAVORITES)
    changed = local | {"addTime": "2025-01-17T22:00:00+08:00"}
    time_only = db.preview(C.FAVORITES, encoded([changed]))
    assert time_only.conflicts == 1 and time_only.merge_updates == 0
    assert time_only.has_overlay_changes and not time_only.has_merge_changes
    assert db.merge(time_only.plan) == 0
    assert json.loads(db.export_list(C.FAVORITES))[0]["addTime"] == local["addTime"]
    unzoned = db.preview(C.HISTORY, encoded([base | {"updateTime": "2026-01-17 22:04:00.1"}]))
    assert unzoned.local_times == 1 and unzoned.has_merge_changes
    assert db.merge(db.preview(C.HISTORY, encoded([newer, older])).plan) == 1
    old = db.preview(C.HISTORY, encoded([older]))
    assert old.local_times == old.merge_updates == 0 and old.conflicts == 1
    assert old.can_merge and not old.has_merge_changes and old.has_overlay_changes
    assert db.merge(old.plan) == 0
    assert json.loads(db.export_list(C.HISTORY))[0]["updateTime"] == newer["updateTime"]
    first = db.preview(C.KEYWORDS, encoded(words + ["晚"]))
    assert first.skipped == 1 and first.added == 3 and first.can_merge
    assert db.merge(first.plan) == 3
    duplicate = db.preview(C.KEYWORDS, encoded(words))
    assert duplicate.added == duplicate.conflicts == 0 and duplicate.skipped == 3
    assert duplicate.unchanged == 3 and not duplicate.has_merge_changes and not duplicate.has_overlay_changes
    assert db.merge(duplicate.plan) == 0
    rejects(ffi.LiveError.Malformed, lambda: db.preview(C.KEYWORDS, encoded([{"regexp": ".*"}])))
    rejects(ffi.LiveError.Malformed, lambda: db.preview(C.HISTORY, b""))
    rejects(ffi.LiveError.Malformed, lambda: db.preview(C.KEYWORDS, b" " * 65536 + b"[]"))
    over = db.preview(C.KEYWORDS, encoded([str(i) for i in range(255)]))
    assert not over.can_merge
    rejects(ffi.LiveError.InvalidInput, lambda: db.merge(over.plan))
    saved = export(db)
    for invalid in (saved[:-32], pack({"../SimpleLive_follows.json": b'{"data":[]}'}),
                    pack({NAMES[C.HISTORY]: b"x" * (8 * 1024 * 1024 + 65)})):
        rejects(ffi.LiveError.Malformed, lambda: unpack(invalid))
    assert db.undo() == 3 and db.keywords() == []
    zip_input, lists = unpack(saved)
    assert set(lists) == set(NAMES)
    second = ffi.LiveLibrary(str(folder / "second.sqlite3"))
    summary = zip_input.preview(second, C.KEYWORDS)
    assert second.keywords() == [] and second.merge(summary.plan) == 3
    assert second.keywords() == words and second.export_list(C.FAVORITES) == b"[]"
    layout = ffi.create_overlay_layout(ffi.OverlayConfig(
        width_dp=600, height_dp=240, font_dp=18, area_percent=50, blocked=second.keywords(), patterns=[]))
    chat = [ffi.ChatItem(text=text, color=-1, placement="scroll")
            for text in ("示例", "晚上好", "可见", "🎤", "字面量.*")]
    assert layout.prepare(1, 0, chat) == [0, 2]
    assert layout.place(1, 0, [40, 0, 40, 0, 0]).blocked == 3
    for kind in (C.FAVORITES, C.TAGS, C.HISTORY):
        summary = zip_input.preview(second, kind)
        if summary.can_merge and summary.has_merge_changes:
            second.merge(summary.plan)
    assert second.export_list(C.HISTORY) == db.export_list(C.HISTORY)
    assert second.export_list(C.FAVORITES) == db.export_list(C.FAVORITES)
    assert second.export_list(C.TAGS) == db.export_list(C.TAGS)
    partial, choices = unpack(pack({NAMES[C.KEYWORDS]: encoded({"data": ["甲"]}),
                                    "SimpleLive_Settings.json": b"ignored"}))
    assert choices == [C.KEYWORDS]
    plan = partial.preview(db, C.KEYWORDS)
    db.follow(ffi.contract_sample().room, True)
    rejects(ffi.LiveError.Storage, lambda: db.merge(plan.plan))
    assert db.keywords() == []
    assert db.merge(db.preview(C.KEYWORDS, encoded(["乙"])).plan) == 1
    redo = partial.preview(db, C.KEYWORDS)
    assert redo.overlay_removals == 1 and db.replace(redo.plan.prepare_replacement()) == 2
    assert db.keywords() == ["甲"]
    same = partial.preview(db, C.KEYWORDS)
    assert same.overlay_removals == 0 and not same.has_overlay_changes
    assert db.replace(same.plan.prepare_replacement()) == 0
    del db
    gc.collect()
    db = ffi.LiveLibrary(path)
    assert db.undo() == 2 and db.keywords() == ["乙"] and db.undo() == 0


def verify_lan():
    qr = ffi.encode_qr("192.168.1.10;10.0.0.2")
    assert qr.side > 0 and len(qr.modules) == qr.side * qr.side
    for invalid in ("", "192.168.1.10\n", "a" * 1025):
        rejects(ffi.LiveError.InvalidInput, lambda value=invalid: ffi.encode_qr(value))
    receiver = ffi.start_lan_receiver("Check", "ios", "1.0.0")
    try:
        status = receiver.status()
        assert isinstance(status.receiving, bool) and isinstance(status.discovering, bool)
        assert receiver.peek_pending() is None
        assert receiver.ignore_next() is False
    finally:
        receiver.stop()
    rejects(ffi.LiveError.Cancelled, receiver.peek_pending)


if __name__ == "__main__":
    check_signatures()
    verify_lan()
    with tempfile.TemporaryDirectory(dir=ROOT / "target/apple") as folder:
        verify(Path(folder))
        verify_edits(Path(folder))
        gc.collect()
    print("宿主 JSON、ZIP 四表、损坏与超长输入、快照冲突、编辑、清空与撤销、偏好保留、普通词过滤、局域网 FFI 均通过")
