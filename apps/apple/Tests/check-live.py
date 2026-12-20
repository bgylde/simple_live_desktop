"""使用已生成的宿主绑定做目录、SQLite 与媒体输入检查，不访问站点。"""
import gc
from pathlib import Path
import re
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[3]
BRIDGE = ROOT / "target/apple/check"
APPLE = ROOT / "apps/apple"


def check_project():
    project = (APPLE / "SimpleLive.xcodeproj/project.pbxproj").read_text(encoding="utf-8")
    ids = re.findall(r"^\s*([0-9A-F]{24}) = \{", project, re.M)
    assert len(set(ids)) == len(ids)
    assert set(ids) == set(re.findall(r"\b[0-9A-F]{24}\b", project))
    group = project.split("isa = PBXSourcesBuildPhase;", 1)[1].split(");", 1)[0]
    for file in (APPLE / "SimpleLive").glob("*.swift"):
        ref, = re.findall(r"([A-Z0-9]{24}) = \{[^\n]*path = SimpleLive/" + re.escape(file.name) + ";", project)
        build, = re.findall(r"([A-Z0-9]{24}) = \{ isa = PBXBuildFile; fileRef = " + ref, project)
        assert build in group, file
    swift = (BRIDGE / "simple_live_ffi.swift").read_text(encoding="utf-8")
    for signature in [
        "init(path: String)", "func rooms(history: Bool, page: Int32)",
        "func recommend(site: String, page: Int32)", "func categories(site: String)",
        "func categoryRooms(site: String, category: CategoryInfo, page: Int32)",
        "func search(site: String, keyword: String, page: Int32)",
        "func liveStatus(site: String, id: String)", "func roomDetail(site: String, id: String)",
        "func openRoom(site: String, id: String)", "func selectQuality(ticket: PlaybackTicket, qualityId: String)",
        "func reader(index: Int32)", "func read(maxBytes: Int32)", "func chat()",
        "func nextUpdate()", "func configureList(config: ChatListConfig)",
        "func follow(room: RoomInfo, enabled: Bool)", "func followed(site: String, id: String)",
        "func watched(room: RoomInfo)", "func forget(site: String, id: String)",
    ]:
        assert signature in swift, signature


def check_transitions(name, initial, call):
    """读取 Swift 声明的同一张表和同一批事件序列。只验证数据，不执行 Swift。"""
    source = (APPLE / "SimpleLive/RoomControls.swift").read_text(encoding="utf-8")
    tests = (APPLE / "Tests/RoomControlsTest.swift").read_text(encoding="utf-8")
    source = source.split(f"enum {name}:", 1)[1]
    block = source.split("private static let transitions:", 1)[1].split("= [", 1)[1].split("\n    ]", 1)[0]
    table = {}
    for row in block.strip().splitlines():
        key, entries = re.fullmatch(r"\.(\w+): \[(.+)\],", row.strip()).groups()
        for entry in entries.split(", "):
            event, target = re.fullmatch(r"\.(\w+): \.(\w+)", entry).groups()
            assert (key, event) not in table
            table[key, event] = target
    cases = re.findall(rf"^ +{call}\(\[([.\w, ]+)\], \.(\w+)\)$", tests, re.M)
    assert cases and len(cases) == tests.count(f"{call}([")
    visited = set()
    for events, expected in cases:
        state = initial
        for event in events.split(", "):
            edge = state, event.removeprefix(".")
            visited.add(edge)
            state = table.get(edge, state)
        assert state == expected, (events, state, expected)
    assert not set(table) - visited
    print(f"{name} 的 {len(table)} 个转换和 {len(cases)} 组合成序列核对通过，未执行 Swift")


def check_library(ffi, filename):
    db = ffi.LiveLibrary(str(filename))
    room = ffi.contract_sample().room
    for site in ("huya", "douyu", "bilibili", "douyin"):
        room.site = site
        db.follow(room, True)
        db.follow(room, True)
        db.watched(room)
        db.watched(room)
        assert db.followed(site, room.id)
    assert len(db.rooms(False, 1).rooms) == len(db.rooms(True, 1).rooms) == 4
    db.follow(room, False)
    db.forget(room.site, room.id)
    assert not db.followed(room.site, room.id)
    for i in range(46):
        room.id = str(5000 + i)
        db.follow(room, True)
    del db
    gc.collect()
    db = ffi.LiveLibrary(str(filename))
    page = db.rooms(False, 1)
    last = db.rooms(False, 2)
    assert len(page.rooms) == 48 and page.has_more and len(last.rooms) == 1 and not last.has_more
    assert len({(r.site, r.id) for r in page.rooms + last.rooms}) == 49
    assert len(db.rooms(True, 1).rooms) == 3
    db.follow(last.rooms[0], False)
    # Rust 自动折回末页，宿主通过前一页的 has_more 修正页码。
    first = db.rooms(False, 1)
    assert not first.has_more and len(first.rooms) == 48
    assert [r.id for r in db.rooms(False, 2).rooms] == [r.id for r in first.rooms]
    assert all(r.title == "测试 🌅" for r in db.rooms(False, 1).rooms)


def check_stream(ffi):
    parser = ffi.FlvDemuxer()
    origin = None
    video = audio = 0
    with (BRIDGE / "DemoMedia/demo.flv").open("rb") as sample:
        while chunk := sample.read(8191):
            batch = parser.push(chunk)
            while True:
                for event in batch.events:
                    if not isinstance(event, ffi.FlvEvent.SAMPLE):
                        continue
                    assert event.timeline == 0 and event.config_id == 1
                    if origin is None:
                        if not event.video or not event.keyframe:
                            continue
                        origin = event.dts_us
                    if event.video:
                        video += 1
                    elif event.pts_us >= origin:
                        audio += 1
                if not batch.more:
                    break
                batch = parser.drain()
    parser.finish()
    print(f"受控输入首个关键帧 DTS {origin} 微秒，视频 {video} 包，音频 {audio} 包")
    assert (origin, video, audio) == (21000, 600, 1125)


if __name__ == "__main__":
    if not __debug__ or not (BRIDGE / "simple_live_ffi.py").is_file():
        raise SystemExit("需要 Python 断言和 tools/apple-bridge.py check 生成的本机绑定")
    sys.path.insert(0, str(BRIDGE))
    import simple_live_ffi as ffi
    check_project()
    check_transitions("RoomPause", "open", "check")
    check_transitions("HLSPicture", "inline", "picture")
    with tempfile.TemporaryDirectory(dir=ROOT / "target/apple") as folder:
        check_library(ffi, Path(folder) / "local.sqlite3")
        gc.collect()
    print("Swift 工程引用与绑定声明、四站房间键、离线关注历史增删和跨页重开检查通过")
    if (BRIDGE / "DemoMedia/demo.flv").is_file():
        check_stream(ffi)
    else:
        print("未生成本地 FLV，跳过字节输入检查")
