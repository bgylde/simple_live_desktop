"""短检已打包程序的 UWP 设置快照预览、迁移及拒绝策略。不读取本机任何已安装应用。"""
from contextlib import closing
from datetime import datetime
from hashlib import sha256
import json
import os
from pathlib import Path
from shutil import which
import sqlite3
from struct import pack, pack_into, unpack_from
import subprocess
from tempfile import TemporaryDirectory
import argparse

ROOT = Path(__file__).resolve().parents[1]
SECRET = "synthetic-do-not-copy"
UWP = 100_000_000


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def fixture(index=b"lh", nested=False, fault=""):
    # 仅构造被读取的 REGF 子集。此夹具不用于加载系统注册表。
    buf = bytearray(8192)
    buf[0:4] = b"regf"
    pack_into("<II", buf, 4, 7, 6 if fault == "dirty" else 7)
    pack_into("<6I", buf, 20, 1, 5, 0, 1, 32, 4096)
    buf[4096:4100] = b"hbin"
    pack_into("<II", buf, 4100, 0, 4096)
    pos = 32

    def put(data):
        nonlocal pos
        span = (len(data) + 11) & ~7
        start = pos
        require(pos + span <= 4096, "夹具过大")
        pack_into("<i", buf, 4096 + pos, -span)
        buf[4100 + pos:4100 + pos + len(data)] = data
        pos += span
        return start

    def node(text, parent=0xffffffff):
        name = text.encode("utf-16-le")
        cell = bytearray(76)
        cell[:2] = b"nk"
        pack_into("<I", cell, 16, parent)
        pack_into("<H", cell, 72, len(name))
        return put(cell + name)

    def add(key, value, kind=12):
        if kind == 12:
            value = (str(value) + "\0").encode("utf-16-le")
        data = value + pack("<Q", 133000000000000000)
        offset = put(data)
        wide = key == "theme"
        name = key.encode("utf-16-le" if wide else "ascii")
        if fault == "offset" and key == "theme":
            offset += 8
        return put(pack("<2sHIIIHH", b"vk", len(name), len(data), offset, UWP + kind,
                        0 if wide else 1, 0) + name)

    root = node("test")
    local, other = node("LocalState", root), node("RoamingState", root)
    leaves = b"".join(pack("<I", k) + (b"\0"*4 if index != b"li" else b"") for k in (local, other))
    ptr = put(index + pack("<H", 2) + leaves)
    if nested:
        ptr = put(b"ri" + pack("<HI", 1, ptr))
    pack_into("<I", buf, 4100 + root + 20, 2)
    pack_into("<I", buf, 4100 + root + 28, ptr)
    refs = [add("theme", pack("<i", 2), 4), add("VideoDecoder", "2"),
            add("MouseBack", b"\0", 11), add("PlayerVolume", pack("<d", 0.65), 9),
            add("LiveDanmuShieldWordString1", '["甲","乙","甲"]'), add("LiveDanmuStyle", "2"),
            add("LiveDanmuArea", "0.6"), add("LiveDanmuBold", "True"), add("LiveDanmuShowBool", "False"),
            add("LiveDanmuColourful", "False"), add("LiveDanmuSpeed", "8"), add("LiveDanmuOpacity", "0.8"),
            add("LiveDanmuFontZoom", "1.25"), add("LiveTopMargin", "16"), add("PlayeBrightness", "0.2"),
            add("newWindowLiveRoom", "True"), add("PaneDisplayMode", "1"), add("XboxMode", "0"),
            add("KeepSuperChat", "False"), add("LiveCleanCount", "120"), add("MessageFontSize", "17"),
            add("PlayerRightDetailWidth", "316.5"), add("BiliCookie", SECRET), add("BiliUserId", SECRET)]
    if fault == "duplicate":
        refs.append(add("THEME", "1"))
    if fault == "account_only":
        refs = refs[-2:]
    pack_into("<II", buf, 4100 + local + 36, len(refs), put(b"".join(pack("<I", i) for i in refs)))
    pack_into("<II", buf, 4100 + other + 36, 1, put(pack("<I", add("theme", "1"))))
    pack_into("<i", buf, 4096 + pos, 4096 - pos)
    checksum = 0
    for i in range(0, 508, 4):
        checksum ^= unpack_from("<I", buf, i)[0]
    pack_into("<I", buf, 508, checksum ^ int(fault == "checksum"))
    return bytes(buf[:-1] if fault == "truncated" else buf)


def toolkit_values(root):
    # 与 UWP SettingHelper 完全相同的序列化器。只加载已有构建的纯 .NET 类库，
    # 不调用 ApplicationData.GetCurrent 或任何会查找应用容器的 API。
    uwp = os.environ.get("SIMPLE_LIVE_DESKTOP_UWP_DIR")
    require(uwp, "原生样本需要设置 SIMPLE_LIVE_DESKTOP_UWP_DIR，指向原 UWP 项目目录")
    dll = next((path for mode in ("Debug", "Release")
                if (path := Path(uwp) / "bin/x64" / mode / "Microsoft.Toolkit.dll").is_file()), None)
    pwsh = which("pwsh")
    require(dll and pwsh, "需要已有的 UWP x64 构建依赖和 PowerShell 7.3+")
    env = {k: os.environ[k] for k in ("SYSTEMROOT", "WINDIR", "SYSTEMDRIVE") if k in os.environ}
    env.update(TOOLKIT=str(dll), APPDATA=str(root), LOCALAPPDATA=str(root), USERPROFILE=str(root),
               TEMP=str(root), TMP=str(root), POWERSHELL_TELEMETRY_OPTOUT="1", POWERSHELL_UPDATECHECK="Off")
    code = r"""
$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$assembly = [System.Reflection.Assembly]::LoadFrom($env:TOOLKIT)
$s = [Microsoft.Toolkit.Helpers.SystemSerializer]::new()
[cultureinfo]::CurrentCulture = [cultureinfo]::GetCultureInfo("de-DE")
$s.Serialize[double](0.65)
$s.Serialize[double](316.5)
$s.Serialize[double](17.5)
[cultureinfo]::CurrentCulture = [cultureinfo]::GetCultureInfo("ar-EG")
$s.Serialize[double](0.15)
$s.Serialize[double](1.25)
[cultureinfo]::CurrentCulture = [cultureinfo]::GetCultureInfo("zh-CN")
$s.Serialize[double](0.75)
$s.Serialize[bool]($false)
$s.Serialize[int](2)
$s.Serialize[string]('["0,65","0٫65"]')
"""
    result = subprocess.run([pwsh, "-NoLogo", "-NoProfile", "-NonInteractive", "-Command", code],
                            cwd=root, env=env, timeout=8, creationflags=subprocess.CREATE_NO_WINDOW,
                            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, check=True)
    values = result.stdout.decode("utf-8-sig").splitlines()
    require(values[:3] == ["0,65", "316,5", "17,5"], "本机工具包未生成预期的区域小数")
    return dict(zip(("PlayerVolume", "PlayerRightDetailWidth", "MessageFontSize", "PlayeBrightness",
                     "LiveDanmuFontZoom", "LiveDanmuArea", "MouseBack", "theme",
                     "LiveDanmuShieldWordString1"), values, strict=True))


def native_fixture(root):
    """Windows Offline Registry 从零创建私有 REGF。仅 UWP 字符串类型和时间尾部为手工封装。"""
    import ctypes as win
    values = toolkit_values(root)
    api = win.WinDLL("offreg.dll", winmode=0x800)  # LOAD_LIBRARY_SEARCH_SYSTEM32
    handle, word, text = win.c_void_p, win.c_uint32, win.c_wchar_p
    ptr = win.POINTER

    def call(name, types, *args):
        procedure = getattr(api, name)
        procedure.argtypes = types
        procedure.restype = word
        status = procedure(*args)
        require(status == 0, f"{name} 返回 {status}")

    path = root / "native.dat"
    require(not path.exists(), "测试快照已存在")
    hive, key, result = handle(), handle(), word()
    call("ORCreateHive", [ptr(handle)], win.byref(hive))
    try:
        call("ORCreateKey", [handle, text, text, word, handle, ptr(handle), ptr(word)],
             hive, "LocalState", None, 0, None, win.byref(key), win.byref(result))
        try:
            # 迫使 Windows 自己分配多个 hbin，未知值必须被忽略。
            for name, value in [("Padding", "x" * 2000), *values.items()]:
                data = (value + "\0").encode("utf-16-le") + pack("<Q", 133000000000000000)
                call("ORSetValue", [handle, text, word, handle, word],
                     key, name, UWP + 12, data, len(data))
        finally:
            call("ORCloseKey", [handle], key)
        call("ORSaveHive", [handle, text, word, word], hive, str(path), 10, 0)
    finally:
        call("ORCloseHive", [handle], hive)
    data = path.read_bytes()
    require(data[:4] == b"regf" and data.count(b"hbin") >= 2, "未生成多区块 REGF")
    return data


def run(exe, root, report, native=False):
    src = root / "settings.dat"
    db_path = root / "data" / "simple_live_desktop.sqlite3"
    env = {k: os.environ[k] for k in ("SYSTEMROOT", "WINDIR", "SYSTEMDRIVE", "PROGRAMDATA") if k in os.environ}
    env.update(PATH="", APPDATA=str(root), LOCALAPPDATA=str(root), USERPROFILE=str(root),
               TEMP=str(root), TMP=str(root))

    def invoke(data, apply=False, error=False):
        src.write_bytes(data)
        flag = "--import-uwp-settings" if apply else "--preview-uwp-settings"
        proc = subprocess.run([exe, "--offline", "--data-dir", db_path.parent, flag, src],
                              env=env, cwd=root, creationflags=subprocess.CREATE_NO_WINDOW, timeout=4,
                              stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        require((proc.returncode != 0) == error, "退出码不符")
        require(src.read_bytes() == data and not list(root.glob("*.LOG*")), "写入了源文件或日志")
        require(SECRET.encode() not in proc.stdout and str(src).encode() not in proc.stdout, "输出包含隐私字段")
        return proc.stdout

    def rows():
        with closing(sqlite3.connect(db_path.as_uri() + "?mode=ro", uri=True)) as conn:
            return dict(conn.execute("select key,value from settings"))

    for index in (b"lh", b"lf", b"li"):
        preview = invoke(fixture(index, nested=index == b"li"))
        require(b"settings_fields=22 added_words=2 unchanged=false applied=false" in preview, "预览统计不符")
        require(not rows(), "预览改动了偏好")
        report["checks"].append("preview_" + index.decode())
    raw = fixture()
    require(b"applied=true" in invoke(raw, True), "提交失败")
    saved = rows()
    prefs = json.loads(saved.pop("player.preferences.v1"))
    require(saved == dict(theme="dark", navigation="top", gamepad="1", mouse_back="0", new_window="1"),
            "全局设置不符")
    require(prefs == dict(volume=65, brightness=80, sidebar=316.5, font_size=17, limit=120,
                          decoder="software", keep_super_chat=False, keywords=["甲", "乙"], keyword="甲",
                          danmaku=dict(top=16, area=60, duration=8, scale=125, opacity=80, effect="outline",
                                       bold=True, colored=False, enabled=False)), "播放设置不符")
    report["checks"].append("all_22_fields")
    before = rows()
    require(b"added_words=0 unchanged=true applied=true" in invoke(raw, True) and rows() == before,
            "重复导入改变了记录")
    report["checks"].append("idempotent")
    for fault in ("dirty", "duplicate", "offset", "account_only", "checksum", "truncated"):
        invoke(fixture(fault=fault), True, True)
        require(rows() == before, "错误快照改动了现有设置")
        report["checks"].append("reject_" + fault)
    require(SECRET.encode() not in db_path.read_bytes(), "测试凭据写入数据库")
    if native:
        sample = native_fixture(root)
        require(b"settings_fields=9 added_words=2" in invoke(sample) and rows() == before,
                "工具包样本预览不符")
        require(b"applied=true" in invoke(sample, True), "工具包样本提交失败")
        actual = json.loads(rows()["player.preferences.v1"])
        require(actual["font_size"] == 18 and actual["sidebar"] == 316.5 and actual["volume"] == 65
                and actual["brightness"] == 85 and actual["danmaku"]["area"] == 75
                and actual["danmaku"]["scale"] == 125 and actual["keywords"] == ["甲", "乙", "0,65", "0٫65"],
                "工具包样本还原不符")
        report["checks"].append("native_regf_toolkit")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--demo", type=Path)
    mode.add_argument("--emit-native", type=Path, help="只在新的测试目录内生成本机工具包 / 离线 REGF 样本")
    parser.add_argument("--native", action="store_true", help="附加本机工具包 / 离线 REGF 检查")
    args = parser.parse_args()
    if args.emit_native:
        work = args.emit_native.resolve()
        work.mkdir()
        native_fixture(work)
        raise SystemExit(0)
    exe = args.demo.resolve(strict=True)
    require(exe.name.lower() in ("simple_live_desktop.exe", "simple_live_desktop-cli.exe", "simple live cli.exe"),
            "需要桌面程序本体")
    folder = ROOT / "target/logs" / datetime.now().strftime("uwp-settings-%Y%m%d-%H%M%S-%f")
    folder.mkdir(parents=True)
    report = {"passed": False, "sha256": sha256(exe.read_bytes()).hexdigest(), "checks": []}
    try:
        with TemporaryDirectory(prefix="uwp-settings-", dir=ROOT / "target") as work:
            run(exe, Path(work), report, args.native)
        report["passed"] = True
    finally:
        (folder / "result.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
        print(folder.name, report["passed"], len(report["checks"]))
