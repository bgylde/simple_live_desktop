"""Simple Live 多平台发布计划、产物校验、清单合并与说明生成工具（仅依赖标准库）。"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch
from zipfile import BadZipFile

if __package__:
    from .harmonyos import verify as hap
else:
    from harmonyos import verify as hap

ROOT = Path(__file__).resolve().parents[1]
PLATFORMS = ("windows", "macos", "linux", "android", "android-tv", "ios", "harmonyos")
LABELS = {
    "windows": "Windows x64",
    "macos": "macOS Apple Silicon",
    "linux": "Linux x64",
    "android": "Android 手机和平板",
    "android-tv": "Android TV",
    "ios": "iOS (iPhone / iPad)",
    "harmonyos": "HarmonyOS",
}
STABLE_VERSION = re.compile(r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$")
PRE_VERSION = re.compile(
    r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)$"
)
REPO_RE = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$")
GRADLE_PROPS_KEYS = {
    "android": "simpleLiveMobileVersionCode",
    "android-tv": "simpleLiveTvVersionCode",
}
ANDROID_PACKAGES = {
    "android": "com.simple_live.app",
    "android-tv": "com.simple_live.tv",
}
IOS_BUNDLE_ID = "com.simple-live.app"
ANDROID_RELEASE_ABIS = ("arm64-v8a", "armeabi-v7a", "x86_64", "universal")
ASSET_LABELS = {
    "windows": [("setup.exe", "安装版"), (".zip", "便携版")],
    "macos": [(".dmg", "DMG")],
    "linux": [(".deb", "DEB"), (".tar.gz", "TAR.GZ")],
    "android": [
        ("-arm64-v8a.apk", "APK (arm64-v8a)"),
        ("-armeabi-v7a.apk", "APK (armeabi-v7a)"),
        ("-x86_64.apk", "APK (x86_64)"),
        ("-universal.apk", "APK (通用)"),
        (".apk", "APK"),
    ],
    "android-tv": [
        ("-arm64-v8a.apk", "APK (arm64-v8a)"),
        ("-armeabi-v7a.apk", "APK (armeabi-v7a)"),
        ("-x86_64.apk", "APK (x86_64)"),
        ("-universal.apk", "APK (通用)"),
        (".apk", "APK"),
    ],
    "ios": [("-nosign.ipa", "IPA（未签名）"), (".ipa", "IPA")],
    "harmonyos": [("-nosign.hap", "HAP（未签名）")],
}


def parse_semver(text):
    match = STABLE_VERSION.fullmatch(text)
    if match:
        return (int(match[1]), int(match[2]), int(match[3])), ()
    match = PRE_VERSION.fullmatch(text)
    if not match:
        raise ValueError(f"版本号不符合规范：{text}")
    core = (int(match[1]), int(match[2]), int(match[3]))
    pre = tuple((0, int(part)) if part.isdigit() else (1, part) for part in match[4].split("."))
    return core, pre


def compare_semver(left, right):
    lc, lp = parse_semver(left)
    rc, rp = parse_semver(right)
    if lc != rc:
        return -1 if lc < rc else 1
    if lp == rp:
        return 0
    if not lp:
        return 1
    if not rp:
        return -1
    for a, b in zip(lp, rp):
        if a != b:
            return -1 if a < b else 1
    return -1 if len(lp) < len(rp) else 1


def parse_platforms(raw):
    items = [item.strip() for item in raw.split(",") if item.strip()]
    if not items:
        raise ValueError("至少选择一个平台")
    seen = []
    for item in items:
        if item not in PLATFORMS:
            raise ValueError(f"不支持的平台：{item}")
        if item not in seen:
            seen.append(item)
    return seen


def read_workspace_versions(root=ROOT):
    cargo = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    version = cargo["workspace"]["package"]["version"]
    members = cargo["workspace"]["members"]
    member_names = set()
    for member in members:
        pkg = tomllib.loads((root / member / "Cargo.toml").read_text(encoding="utf-8"))
        member_names.add(pkg["package"]["name"])
    lock = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))
    mismatched = [
        f"{p['name']}={p['version']}"
        for p in lock["package"]
        if p["name"] in member_names and p["version"] != version
    ]
    if mismatched:
        raise ValueError(f"Cargo.lock 中工作区包版本与 {version} 不一致：{', '.join(mismatched)}")
    return version


def read_gradle_properties(root=ROOT):
    props = {}
    for line in (root / "apps/android/gradle.properties").read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        k, v = line.split("=", 1)
        props[k.strip()] = v.strip()
    return props


def read_ios_project_versions(root=ROOT):
    text = (root / "apps/ios/project.yml").read_text(encoding="utf-8")
    ver_match = re.search(r'(?m)^\s*MARKETING_VERSION:\s*"?([0-9A-Za-z.-]+)"?\s*$', text)
    build_match = re.search(r'(?m)^\s*CURRENT_PROJECT_VERSION:\s*"?([0-9]+)"?\s*$', text)
    if not ver_match or not build_match:
        raise ValueError("无法从 apps/ios/project.yml 读取 MARKETING_VERSION 或 CURRENT_PROJECT_VERSION")
    return ver_match[1], int(build_match[1])


def harmonyos_version_code(version, root=ROOT):
    app = json.loads((root / "apps/harmonyos/AppScope/app.json5").read_bytes())["app"]
    if app["bundleName"] != hap.BUNDLE_NAME or app["versionName"] != version.split("-", 1)[0]:
        raise ValueError("HarmonyOS AppScope 的 bundleName 或 versionName 与发布配置不一致")
    code = app["versionCode"]
    if type(code) is not int or code < 1:
        raise ValueError("HarmonyOS versionCode 必须为正整数")
    return code


def expected_files(version, platform):
    """返回 (主发布附件映射, 附带校验/源码归档列表)。"""
    if platform == "windows":
        assets = {
            "x64": [
                f"simple_live_desktop-{version}-windows-x64-setup.exe",
                f"simple_live_desktop-{version}-windows-x64.zip",
            ]
        }
        extras = ["ffmpeg-windows-x64.tar.gz"]
    elif platform == "macos":
        assets = {"arm64": [f"simple_live_desktop-{version}-macos-arm64.dmg"]}
        extras = ["ffmpeg-macos-source.tar.gz"]
    elif platform == "linux":
        assets = {
            "x64": [
                f"simple_live_desktop-{version}-linux-x64.deb",
                f"simple_live_desktop-{version}-linux-x64.tar.gz",
            ]
        }
        extras = ["ffmpeg-linux-source.tar.gz"]
    elif platform == "android":
        assets = {abi: [f"simple_live-{version}-android-{abi}.apk"] for abi in ANDROID_RELEASE_ABIS}
        extras = []
    elif platform == "android-tv":
        assets = {abi: [f"simple_live-{version}-android-tv-{abi}.apk"] for abi in ANDROID_RELEASE_ABIS}
        extras = []
    elif platform == "ios":
        assets = {"arm64": [f"simple_live-{version}-ios-nosign.ipa"]}
        extras = []
    elif platform == "harmonyos":
        assets = {"universal": [f"simple_live-{version}-harmonyos-nosign.hap"]}
        extras = []
    else:
        raise ValueError(f"不支持的平台：{platform}")
    return assets, extras


def parse_bool(text):
    value = text.strip().lower()
    if value in ("true", "1", "yes"):
        return True
    if value in ("false", "0", "no"):
        return False
    raise ValueError(f"无效的布尔值：{text}")


def cmd_plan(args):
    version = args.version.strip()
    prerelease = parse_bool(args.prerelease)
    dry_run = parse_bool(args.dry_run)
    mark_latest = parse_bool(args.mark_latest) and not prerelease
    platforms = parse_platforms(args.platforms)
    core, pre = parse_semver(version)
    if prerelease and not pre:
        raise ValueError("预发布版本号必须包含预发布后缀，例如 1.1.0-beta.1")
    if not prerelease and pre:
        raise ValueError("正式版版本号不能包含预发布后缀")
    workspace_version = read_workspace_versions(ROOT)
    base_version = f"{core[0]}.{core[1]}.{core[2]}"
    if base_version != workspace_version:
        raise ValueError(f"输入版本 {version} 的主版本号 {base_version} 与根 Cargo.toml ({workspace_version}) 不一致")
    props = read_gradle_properties(ROOT)
    mobile_code = int(props[GRADLE_PROPS_KEYS["android"]])
    tv_code = int(props[GRADLE_PROPS_KEYS["android-tv"]])
    if mobile_code < 1 or tv_code < 1:
        raise ValueError("Android versionCode 必须为正整数")
    ios_marketing_version, ios_code = read_ios_project_versions(ROOT)
    if "ios" in platforms and ios_marketing_version != workspace_version:
        raise ValueError(f"apps/ios/project.yml MARKETING_VERSION ({ios_marketing_version}) 与根 Cargo.toml ({workspace_version}) 不一致")
    if ios_code < 1:
        raise ValueError("iOS CURRENT_PROJECT_VERSION 必须为正整数")
    plan = {
        "version": version,
        "tag": version,
        "channel": "beta" if prerelease else "stable",
        "manifest_file": "beta.json" if prerelease else "stable.json",
        "prerelease": prerelease,
        "dry_run": dry_run,
        "mark_latest": mark_latest,
        "platforms": platforms,
        "platforms_csv": ",".join(platforms),
        "windows": "windows" in platforms,
        "macos": "macos" in platforms,
        "linux": "linux" in platforms,
        "android": "android" in platforms,
        "android_tv": "android-tv" in platforms,
        "ios": "ios" in platforms,
        "harmonyos": "harmonyos" in platforms,
        "android_version_code": mobile_code,
        "android_tv_version_code": tv_code,
        "ios_version_code": ios_code,
    }
    if plan["harmonyos"]:
        plan["harmonyos_version_code"] = harmonyos_version_code(version)
    if args.github_output:
        lines = []
        for k, v in plan.items():
            if isinstance(v, bool):
                lines.append(f"{k}={'true' if v else 'false'}")
            elif isinstance(v, list):
                lines.append(f"{k}={json.dumps(v, ensure_ascii=False)}")
            else:
                lines.append(f"{k}={v}")
        Path(args.github_output).open("a", encoding="utf-8").write("\n".join(lines) + "\n")
    print(json.dumps(plan, indent=2, ensure_ascii=False))


def verify_sha256_file(path):
    checksum_file = path.with_name(path.name + ".sha256")
    if not checksum_file.is_file() or checksum_file.stat().st_size == 0:
        raise ValueError(f"缺少校验文件：{checksum_file.name}")
    content = checksum_file.read_text(encoding="ascii").strip()
    parts = content.split()
    if len(parts) < 2 or not re.fullmatch(r"[0-9a-fA-F]{64}", parts[0]):
        raise ValueError(f"校验文件格式无效：{checksum_file.name}")
    expected_name = parts[-1].lstrip("*")
    if Path(expected_name).name != path.name:
        raise ValueError(f"校验文件目标不匹配：{checksum_file.name}")
    actual = hashlib.sha256(path.read_bytes()).hexdigest()
    if actual.lower() != parts[0].lower():
        raise ValueError(f"SHA-256 校验失败：{path.name}")


def verify_android_meta(meta_path, platform, version):
    if not meta_path.is_file():
        raise ValueError(f"缺少 Android 元数据：{meta_path.name}")
    meta = json.loads(meta_path.read_text(encoding="utf-8"))
    if meta.get("package") != ANDROID_PACKAGES[platform]:
        raise ValueError(f"{platform} 包名不符：{meta.get('package')}")
    if meta.get("signed") is not True:
        raise ValueError(f"{platform} 必须使用正式签名包")
    if meta.get("debuggable") is not False:
        raise ValueError(f"{platform} 不能发布调试包")
    if meta.get("version_name") != version:
        raise ValueError(f"{platform} versionName 不符：{meta.get('version_name')} != {version}")
    code = meta.get("version_code")
    if type(code) is not int or code < 1:
        raise ValueError(f"{platform} versionCode 无效：{code}")
    return meta


def verify_ios_meta(meta_path, version):
    if not meta_path.is_file():
        raise ValueError(f"缺少 iOS 元数据：{meta_path.name}")
    meta = json.loads(meta_path.read_text(encoding="utf-8"))
    if meta.get("bundle_id") != IOS_BUNDLE_ID:
        raise ValueError(f"ios Bundle ID 不符：{meta.get('bundle_id')}")
    if meta.get("unsigned") is not True:
        raise ValueError("ios 产物必须为未签名 IPA")
    if meta.get("version_name") != version:
        raise ValueError(f"ios version_name 不符：{meta.get('version_name')} != {version}")
    code = meta.get("version_code")
    if type(code) is not int or code < 1:
        raise ValueError(f"ios version_code 无效：{code}")
    return meta


def verify_harmonyos_meta(meta_path, version):
    meta = json.loads(meta_path.read_bytes())
    if meta.get("platform") != "harmonyos" or meta.get("bundle_name") != hap.BUNDLE_NAME:
        raise ValueError("HarmonyOS 平台或包名不符")
    if meta.get("unsigned") is not True or meta.get("abis") != list(hap.EXPECTED_ELF_MACHINE):
        raise ValueError("HarmonyOS 产物必须为未签名双架构 HAP")
    if (meta.get("version_name") != version or type(meta.get("version_code")) is not int
            or meta["version_code"] != harmonyos_version_code(version)):
        raise ValueError("HarmonyOS 版本与发布配置不一致")
    if meta.get("hap") != expected_files(version, "harmonyos")[0]["universal"][0]:
        raise ValueError("HarmonyOS 产物文件名不符")
    return meta


def verify_artifacts_dir(directory, version, platforms):
    base = Path(directory)
    payload = {"files": [], "android": {}}
    for platform in platforms:
        assets, extras = expected_files(version, platform)
        names = [name for group in assets.values() for name in group] + extras
        for name in names:
            target = base / name
            if not target.is_file() or target.stat().st_size == 0:
                raise ValueError(f"缺少非空产物：{name}")
            verify_sha256_file(target)
            payload["files"].extend([name, name + ".sha256"])
        if platform in ANDROID_PACKAGES:
            payload["android"][platform] = verify_android_meta(base / f"{platform}-meta.json", platform, version)
        elif platform == "ios":
            payload["ios"] = verify_ios_meta(base / "ios-meta.json", version)
        elif platform == "harmonyos":
            meta = verify_harmonyos_meta(base / "harmonyos-meta.json", version)
            report = hap.verify(base / meta["hap"], version, require_build_info=True, require_unsigned=True)
            if hap.release_metadata(report) != meta:
                raise ValueError("HarmonyOS 元数据与 HAP 实际内容不一致")
            payload["harmonyos"] = meta
    return payload


def cmd_verify_artifacts(args):
    platforms = parse_platforms(args.platforms)
    payload = verify_artifacts_dir(args.dir, args.version.strip(), platforms)
    print(json.dumps(payload, indent=2, ensure_ascii=False))


def load_manifest(path):
    target = Path(path)
    if not target.is_file():
        return {"schema": 1, "platforms": {}}
    data = json.loads(target.read_text(encoding="utf-8"))
    if data.get("schema") != 1 or not isinstance(data.get("platforms"), dict):
        raise ValueError(f"清单格式不受支持：{target}")
    return data


def merge_manifest_data(existing, version, tag, platforms, notes, meta_dir=None):
    if existing.get("schema") != 1 or not isinstance(existing.get("platforms"), dict):
        raise ValueError("清单 schema 必须为 1")
    parse_semver(version)
    merged = {"schema": 1, "platforms": dict(existing["platforms"])}
    clean_notes = notes.strip() or f"Simple Live {version}"
    for platform in platforms:
        assets, _ = expected_files(version, platform)
        entry = {
            "version": version,
            "tag": tag,
            "notes": clean_notes,
            "assets": assets,
        }
        prev = merged["platforms"].get(platform)
        if platform in ANDROID_PACKAGES or platform in ("ios", "harmonyos"):
            if meta_dir is None:
                raise ValueError(f"合并 {platform} 清单需要提供 --meta-dir")
            meta_path = Path(meta_dir) / f"{platform}-meta.json"
            if platform == "ios":
                meta = verify_ios_meta(meta_path, version)
            elif platform == "harmonyos":
                meta = verify_harmonyos_meta(meta_path, version)
            else:
                meta = verify_android_meta(meta_path, platform, version)
            code = meta["version_code"]
            if prev and prev.get("tag") != tag:
                prev_code = prev.get("versionCode", 0)
                if code <= prev_code:
                    raise ValueError(
                        f"{platform} versionCode 必须递增：新值 {code} <= 现有 {prev_code}"
                    )
            entry["versionCode"] = code
        if prev and prev.get("tag") != tag:
            if compare_semver(version, prev["version"]) < 0:
                raise ValueError(
                    f"{platform} 不能回退版本：新版本 {version} < 现有 {prev['version']}"
                )
        merged["platforms"][platform] = entry
    return merged


def cmd_merge_manifest(args):
    platforms = parse_platforms(args.platforms)
    existing = load_manifest(args.manifest)
    merged = merge_manifest_data(
        existing,
        args.version.strip(),
        args.tag.strip(),
        platforms,
        args.notes,
        args.meta_dir,
    )
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(merged, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def render_release_notes(manifest, updated, version, repo, notes="", prerelease=False):
    if not REPO_RE.fullmatch(repo):
        raise ValueError(f"仓库格式无效：{repo}")
    updated_set = set(updated)
    if len(updated) == len(PLATFORMS):
        title_scope = "全平台发布" if not prerelease else "全平台预发布"
    else:
        joined = "、".join(LABELS[p] for p in updated)
        title_scope = f"{joined} {'预发布' if prerelease else '更新'}"
    summary = notes.strip() or ("本次更新所列平台。" if prerelease else "其他平台无需更新。")
    lines = [
        f"### Simple Live {version} · {title_scope}",
        "",
        summary,
        "",
        "| 平台 | 版本 | 下载 |",
        "| --- | --- | --- |",
    ]
    base_url = f"https://github.com/{repo}"
    for platform in PLATFORMS:
        entry = manifest["platforms"].get(platform)
        if not entry:
            continue
        is_updated = platform in updated_set
        label = f"**{LABELS[platform]}**" if is_updated else LABELS[platform]
        ver_text = f"**{entry['version']}（本次更新）**" if is_updated else entry["version"]
        flat_assets = [name for group in entry["assets"].values() for name in group]
        links = []
        for asset in flat_assets:
            text = asset
            for suffix, display in ASSET_LABELS[platform]:
                if asset.endswith(suffix):
                    text = display
                    break
            url = f"{base_url}/releases/download/{entry['tag']}/{asset}"
            links.append(f"[{text}]({url})")
        download_cell = " · ".join(links)
        if is_updated:
            download_cell = f"**{download_cell}**"
        lines.append(f"| {label} | {ver_text} | {download_cell} |")
    lines.extend([
        "",
        f"[查看各平台当前最新版]({base_url}#下载与安装) · "
        f"[构建与校验]({base_url}/blob/main/docs/build.md) · "
        f"[反馈问题]({base_url}/issues)",
        "",
    ])
    return "\n".join(lines)


def cmd_render_notes(args):
    manifest = load_manifest(args.manifest)
    updated = parse_platforms(args.updated)
    markdown = render_release_notes(
        manifest,
        updated,
        args.version.strip(),
        args.repo.strip(),
        args.notes,
        args.prerelease,
    )
    if args.out:
        out = Path(args.out)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(markdown, encoding="utf-8")
    else:
        print(markdown, end="")


def initial_manifests():
    stable = {
        "schema": 1,
        "platforms": {
            "windows": {
                "version": "1.0.4",
                "tag": "1.0.4",
                "notes": "让滚动弹幕跟随显示刷新率并减少高刷下的抖动",
                "assets": {
                    "x64": [
                        "simple_live_desktop-1.0.4-windows-x64-setup.exe",
                        "simple_live_desktop-1.0.4-windows-x64.zip",
                    ]
                },
            },
            "macos": {
                "version": "1.0.4",
                "tag": "1.0.4",
                "notes": "让滚动弹幕跟随显示刷新率并减少高刷下的抖动",
                "assets": {
                    "arm64": ["simple_live_desktop-1.0.4-macos-arm64.dmg"]
                },
            },
            "linux": {
                "version": "1.0.4",
                "tag": "1.0.4",
                "notes": "让滚动弹幕跟随显示刷新率并减少高刷下的抖动",
                "assets": {
                    "x64": [
                        "simple_live_desktop-1.0.4-linux-x64.deb",
                        "simple_live_desktop-1.0.4-linux-x64.tar.gz",
                    ]
                },
            },
        },
    }
    beta = {
        "schema": 1,
        "platforms": {
            "android": {
                "version": "1.0.1",
                "versionCode": 10001,
                "tag": "android-1.0.1-beta.1",
                "notes": "Android 手机与平板 1.0.1 测试版",
                "assets": {
                    "universal": ["simple_live-1.0.1-android-universal.apk"]
                },
            },
            "android-tv": {
                "version": "1.0.1",
                "versionCode": 10001,
                "tag": "android-1.0.1-beta.1",
                "notes": "Android TV 1.0.1 测试版",
                "assets": {
                    "universal": ["simple_live-1.0.1-android-tv-universal.apk"]
                },
            },
        },
    }
    return stable, beta


def cmd_init_manifest(args):
    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    stable, beta = initial_manifests()
    (out_dir / "stable.json").write_text(
        json.dumps(stable, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
    )
    (out_dir / "beta.json").write_text(
        json.dumps(beta, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
    )


class ReleaseToolTests(unittest.TestCase):
    def test_tv_only_plan_allows_unchanged_ios_version(self):
        args = argparse.Namespace(
            version="1.2.1", platforms="android-tv", prerelease="false",
            dry_run="false", mark_latest="false", github_output=None,
        )
        with (
            patch(__name__ + ".read_workspace_versions", return_value="1.2.1"),
            patch(__name__ + ".read_ios_project_versions", return_value=("1.2.0", 10200)),
            patch(__name__ + ".print") as output,
        ):
            cmd_plan(args)
            plan = json.loads(output.call_args.args[0])
            self.assertEqual(plan["platforms"], ["android-tv"])
            self.assertFalse(plan["mark_latest"])
            args.platforms = "android-tv,ios"
            with self.assertRaisesRegex(ValueError, "MARKETING_VERSION"):
                cmd_plan(args)

    def _write_artifact(self, base, name, content=b"bin"):
        path = base / name
        path.write_bytes(content)
        digest = hashlib.sha256(content).hexdigest()
        path.with_name(name + ".sha256").write_text(f"{digest}  {name}\n", encoding="ascii")

    def test_partial_releases_and_nine_updates_preserve_other_platforms(self):
        stable, _ = initial_manifests()
        m = merge_manifest_data(stable, "1.1.0", "1.1.0", ["windows", "macos", "linux"], "全量桌面")
        # 连续 9 次仅更新 Windows，Linux 和 macOS 记录不变。
        for patch in range(1, 10):
            v = f"1.1.{patch}"
            m = merge_manifest_data(m, v, v, ["windows"], f"Win {v}")
        self.assertEqual(m["platforms"]["windows"]["version"], "1.1.9")
        self.assertEqual(m["platforms"]["linux"]["version"], "1.1.0")
        self.assertEqual(m["platforms"]["macos"]["version"], "1.1.0")
        # 同版本幂等重试允许通过，较低版本被拒绝。
        self.assertEqual(
            merge_manifest_data(m, "1.1.9", "1.1.9", ["windows"], "retry")["platforms"]["windows"]["tag"],
            "1.1.9",
        )
        with self.assertRaises(ValueError):
            merge_manifest_data(m, "1.1.8", "1.1.8", ["windows"], "rollback")

    def test_android_isolation_and_monotonic_version_code(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            stable, beta = initial_manifests()
            (base / "android-meta.json").write_text(
                json.dumps({
                    "package": "com.simple_live.app",
                    "signed": True,
                    "debuggable": False,
                    "version_name": "1.1.2",
                    "version_code": 10102,
                }),
                encoding="utf-8",
            )
            (base / "android-tv-meta.json").write_text(
                json.dumps({
                    "package": "com.simple_live.tv",
                    "signed": True,
                    "debuggable": False,
                    "version_name": "1.1.0",
                    "version_code": 10100,
                }),
                encoding="utf-8",
            )
            merged = merge_manifest_data(stable, "1.1.0", "1.1.0", ["android-tv"], "TV 首发", base)
            merged = merge_manifest_data(merged, "1.1.2", "1.1.2", ["android"], "手机更新", base)
            self.assertEqual(merged["platforms"]["android"]["versionCode"], 10102)
            self.assertEqual(merged["platforms"]["android-tv"]["versionCode"], 10100)
            self.assertEqual(beta["platforms"]["android-tv"]["versionCode"], 10001)
            # 拒绝相同或更低 versionCode 的新标签
            (base / "android-meta.json").write_text(
                json.dumps({
                    "package": "com.simple_live.app",
                    "signed": True,
                    "debuggable": False,
                    "version_name": "1.1.3",
                    "version_code": 10102,
                }),
                encoding="utf-8",
            )
            with self.assertRaises(ValueError):
                merge_manifest_data(merged, "1.1.3", "1.1.3", ["android"], "bad code", base)

    def test_verify_artifacts_rejects_missing_and_unsigned(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            for abi in ANDROID_RELEASE_ABIS:
                self._write_artifact(base, f"simple_live-1.1.0-android-{abi}.apk", b"apk")
            meta = base / "android-meta.json"
            meta.write_text(
                json.dumps({
                    "package": "com.simple_live.app",
                    "signed": False,
                    "debuggable": False,
                    "version_name": "1.1.0",
                    "version_code": 10100,
                }),
                encoding="utf-8",
            )
            with self.assertRaises(ValueError):
                verify_artifacts_dir(base, "1.1.0", ["android"])
            meta.write_text(
                json.dumps({
                    "package": "com.simple_live.app",
                    "signed": True,
                    "debuggable": False,
                    "version_name": "1.1.0",
                    "version_code": 10100,
                }),
                encoding="utf-8",
            )
            report = verify_artifacts_dir(base, "1.1.0", ["android"])
            self.assertEqual(len(report["files"]), len(ANDROID_RELEASE_ABIS) * 2)
            with self.assertRaises(ValueError):
                verify_artifacts_dir(base, "1.1.0", ["windows"])

    def test_ios_verify_merge_and_render_notes(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            self._write_artifact(base, "simple_live-1.1.0-ios-nosign.ipa", b"ipa")
            meta = base / "ios-meta.json"
            meta.write_text(
                json.dumps({
                    "platform": "ios",
                    "bundle_id": "com.simple-live.app",
                    "unsigned": False,
                    "version_name": "1.1.0",
                    "version_code": 10100,
                }),
                encoding="utf-8",
            )
            with self.assertRaises(ValueError):
                verify_artifacts_dir(base, "1.1.0", ["ios"])
            meta.write_text(
                json.dumps({
                    "platform": "ios",
                    "bundle_id": "com.simple-live.app",
                    "unsigned": True,
                    "version_name": "1.1.0",
                    "version_code": 10100,
                }),
                encoding="utf-8",
            )
            report = verify_artifacts_dir(base, "1.1.0", ["ios"])
            self.assertEqual(report["files"], ["simple_live-1.1.0-ios-nosign.ipa", "simple_live-1.1.0-ios-nosign.ipa.sha256"])
            self.assertEqual(report["ios"]["version_code"], 10100)

            stable, _ = initial_manifests()
            merged = merge_manifest_data(stable, "1.1.0", "1.1.0", ["ios"], "iOS 首发", base)
            self.assertEqual(merged["platforms"]["ios"]["versionCode"], 10100)
            self.assertEqual(merged["platforms"]["windows"]["version"], "1.0.4")
            text = render_release_notes(
                merged, ["ios"], "1.1.0", "xiaoyaocz/simple_live_app", "新增 iOS 未签名包。"
            )
            self.assertIn("### Simple Live 1.1.0 · iOS (iPhone / iPad) 更新", text)
            self.assertIn("IPA（未签名）", text)
            self.assertIn(
                "https://github.com/xiaoyaocz/simple_live_app/releases/download/1.1.0/"
                "simple_live-1.1.0-ios-nosign.ipa",
                text,
            )

            # 同标签幂等重试通过；新标签不递增 versionCode 被拒绝。
            self.assertEqual(
                merge_manifest_data(merged, "1.1.0", "1.1.0", ["ios"], "retry", base)["platforms"]["ios"]["versionCode"],
                10100,
            )
            meta.write_text(
                json.dumps({
                    "platform": "ios",
                    "bundle_id": "com.simple-live.app",
                    "unsigned": True,
                    "version_name": "1.1.1",
                    "version_code": 10100,
                }),
                encoding="utf-8",
            )
            with self.assertRaises(ValueError):
                merge_manifest_data(merged, "1.1.1", "1.1.1", ["ios"], "bad code", base)

    def test_harmonyos_manifest_and_release_notes(self):
        app = json.loads((ROOT / "apps/harmonyos/AppScope/app.json5").read_bytes())["app"]
        version = app["versionName"] + "-beta.1"
        code = harmonyos_version_code(version)
        name = f"simple_live-{version}-harmonyos-nosign.hap"
        meta = {
            "platform": "harmonyos",
            "bundle_name": "com.simple_live.app",
            "version_name": version,
            "version_code": code,
            "unsigned": True,
            "abis": ["arm64-v8a", "x86_64"],
            "hap": name,
        }
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            path = base / "harmonyos-meta.json"
            for change in ({"unsigned": False}, {"version_code": code + 1}, {"version_name": "0.0.0"},
                           {"abis": ["x86_64"]}, {"bundle_name": "invalid"}, {"hap": "other.hap"}):
                with self.subTest(change=change), self.assertRaises(ValueError):
                    path.write_text(json.dumps({**meta, **change}), encoding="utf-8")
                    verify_harmonyos_meta(path, version)
            path.write_text(json.dumps(meta), encoding="utf-8")
            _, beta = initial_manifests()
            merged = merge_manifest_data(beta, version, version, ["harmonyos"], "鸿蒙", base)
            entry = merged["platforms"]["harmonyos"]
            self.assertEqual(entry["versionCode"], code)
            self.assertEqual(entry["assets"], {"universal": [name]})
            self.assertEqual(merged["platforms"]["android"], beta["platforms"]["android"])
            text = render_release_notes(merged, ["harmonyos"], version, "owner/repo", prerelease=True)
            self.assertIn("HAP（未签名）", text)
            self.assertIn(f"releases/download/{version}/{name}", text)
            self.assertEqual(merged, merge_manifest_data(merged, version, version, ["harmonyos"], "鸿蒙", base))
            entry.update(tag="0.0.1", version="0.0.1")
            with self.assertRaisesRegex(ValueError, "versionCode"):
                merge_manifest_data(merged, version, version, ["harmonyos"], "版本码未递增", base)

    def test_render_notes_highlights_updated_and_links_each_platform_tag(self):
        stable, _ = initial_manifests()
        merged = merge_manifest_data(stable, "1.1.4", "1.1.4", ["macos"], "修复启动闪退")
        text = render_release_notes(
            merged, ["macos"], "1.1.4", "xiaoyaocz/simple_live_app", "本次修复 macOS 启动闪退。"
        )
        self.assertIn("### Simple Live 1.1.4 · macOS Apple Silicon 更新", text)
        self.assertIn("**1.1.4（本次更新）**", text)
        self.assertIn("https://github.com/xiaoyaocz/simple_live_app#下载与安装", text)
        self.assertIn("releases/download/1.0.4/simple_live_desktop-1.0.4-windows-x64-setup.exe", text)
        self.assertIn("releases/download/1.1.4/simple_live_desktop-1.1.4-macos-arm64.dmg", text)
        self.assertIn("releases/download/1.0.4/simple_live_desktop-1.0.4-linux-x64.deb", text)

    def test_semver_ordering(self):
        self.assertEqual(compare_semver("1.10.0", "1.9.9"), 1)
        self.assertEqual(compare_semver("1.1.0-beta.1", "1.1.0"), -1)
        self.assertEqual(compare_semver("1.1.0-beta.2", "1.1.0-beta.10"), -1)
        self.assertEqual(compare_semver("1.0.4", "1.0.4"), 0)


def cmd_self_test(_args):
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(ReleaseToolTests)
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    if not result.wasSuccessful():
        sys.exit(1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    p_plan = sub.add_parser("plan")
    p_plan.add_argument("--version", required=True)
    p_plan.add_argument("--prerelease", default="false")
    p_plan.add_argument("--dry-run", default="false")
    p_plan.add_argument("--mark-latest", default="true")
    p_plan.add_argument("--platforms", required=True)
    p_plan.add_argument("--github-output")
    p_plan.set_defaults(func=cmd_plan)

    p_verify = sub.add_parser("verify-artifacts")
    p_verify.add_argument("--dir", required=True)
    p_verify.add_argument("--version", required=True)
    p_verify.add_argument("--platforms", required=True)
    p_verify.set_defaults(func=cmd_verify_artifacts)

    p_merge = sub.add_parser("merge-manifest")
    p_merge.add_argument("--manifest", required=True)
    p_merge.add_argument("--out", required=True)
    p_merge.add_argument("--version", required=True)
    p_merge.add_argument("--tag", required=True)
    p_merge.add_argument("--platforms", required=True)
    p_merge.add_argument("--notes", default="")
    p_merge.add_argument("--meta-dir")
    p_merge.set_defaults(func=cmd_merge_manifest)

    p_notes = sub.add_parser("render-notes")
    p_notes.add_argument("--manifest", required=True)
    p_notes.add_argument("--updated", required=True)
    p_notes.add_argument("--version", required=True)
    p_notes.add_argument("--repo", required=True)
    p_notes.add_argument("--notes", default="")
    p_notes.add_argument("--prerelease", action="store_true")
    p_notes.add_argument("--out")
    p_notes.set_defaults(func=cmd_render_notes)

    p_init = sub.add_parser("init-manifest")
    p_init.add_argument("--out-dir", required=True)
    p_init.set_defaults(func=cmd_init_manifest)

    p_test = sub.add_parser("self-test")
    p_test.set_defaults(func=cmd_self_test)

    args = parser.parse_args()
    try:
        args.func(args)
    except (OSError, ValueError, KeyError, BadZipFile) as error:
        sys.exit(f"发布工具失败：{error}")


if __name__ == "__main__":
    main()
