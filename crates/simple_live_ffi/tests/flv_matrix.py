"""Compare every local synthetic FLV case with the UniFFI host binding."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[3]
MATRIX = ROOT / "target/android-matrix"
BIN = ROOT / "target/debug"
OUT = ROOT / "target/android/flv-bridge"


def bindings():
    library = {"win32": "simple_live_ffi.dll", "darwin": "libsimple_live_ffi.dylib"}.get(
        sys.platform, "libsimple_live_ffi.so")
    bindgen = "simple-live-bindgen.exe" if sys.platform == "win32" else "simple-live-bindgen"
    OUT.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(BIN / library, OUT / library)
    subprocess.run([BIN / bindgen, "generate", "--library", OUT / library, "--language", "python",
                    "--out-dir", OUT, "--no-format", "--metadata-no-deps"], cwd=ROOT, check=True)
    sys.path.insert(0, str(OUT))
    import simple_live_ffi
    return simple_live_ffi


def packet_reference(path):
    """由增强 FLV 独立生成逐包对照。旧 CodecID 12 可能无法被系统 ffprobe 直接识别。"""
    output = subprocess.check_output([
        "ffprobe", "-v", "error", "-threads", "1", "-protocol_whitelist", "file",
        "-show_packets", "-show_data_hash", "sha256", "-show_streams", "-show_entries",
        "stream=index,codec_type,time_base:packet=stream_index,dts,pts,data_hash,flags", "-of", "json", path,
    ])
    ref = json.loads(output)
    assert all(s["time_base"] == "1/1000" for s in ref["streams"])
    tracks = {s["index"]: s["codec_type"] == "video" for s in ref["streams"]}
    return [(tracks[p["stream_index"]], p["dts"] * 1000, p["pts"] * 1000,
             tracks[p["stream_index"]] and "K" in p["flags"], p["data_hash"])
            for p in ref["packets"]]


def verify_packet(item, reference):
    data = item.data
    if item.video:
        # 样本是单层 HEVC，hvcC 的 NAL 长度为四字节。逆变换保留长度与内容。
        head, *units = data.split(b"\0\0\0\1")
        assert not head and units and all(len(n) >= 2 for n in units)
        data = b"".join(len(n).to_bytes(4, "big") + n for n in units)
    actual = (item.video, item.dts_us, item.pts_us, item.keyframe, "SHA256:" + hashlib.sha256(data).hexdigest())
    assert actual == reference


def probe(ffi, path, manifest, size, reference=None):
    case = manifest["cases"][path.name]
    expected = manifest["files"][path.name]
    demux = ffi.FlvDemuxer()
    event = ffi.FlvEvent
    digest = hashlib.sha256()
    video, audio, keys = [], [], []
    configs = {}
    first = ends = resets = calls = max_bytes = 0
    with path.open("rb") as source:
        while chunk := source.read(size):
            digest.update(chunk)
            batch = demux.push(chunk)
            while True:
                calls += 1
                assert len(batch.events) <= 64
                total = 0
                for item in batch.events:
                    if isinstance(item, event.HEADER):
                        first += 1
                        assert item.video and item.audio == bool(case["audio"])
                    elif isinstance(item, event.AVC_CONFIG):
                        assert case["codec"] == "h264"
                        assert True not in configs and item.id == 1
                        assert (item.width, item.height) == (case["width"], case["height"])
                        assert item.sps.startswith(b"\0\0\0\1\x67") and item.pps.startswith(b"\0\0\0\1\x68")
                        configs[True] = item.id
                        total += len(item.sps) + len(item.pps)
                    elif isinstance(item, event.HEVC_CONFIG):
                        assert case["codec"] == "hevc" and True not in configs and item.id == 1
                        assert (item.width, item.height, item.bit_depth) == (case["width"], case["height"], 8)
                        for kind, unit in enumerate((item.vps, item.sps, item.pps), 32):
                            assert unit.startswith(b"\0\0\0\1") and unit[4] >> 1 == kind
                            total += len(unit)
                        configs[True] = item.id
                    elif isinstance(item, event.AAC_CONFIG):
                        assert False not in configs and item.id == 1
                        assert item.asc and item.channels == case["audio"]["channels"]
                        assert item.sample_rate == case["audio"]["sample_rate"]
                        configs[False] = item.id
                        total += len(item.asc)
                    elif isinstance(item, event.SAMPLE):
                        assert item.config_id == configs[item.video]
                        if reference is not None:
                            verify_packet(item, reference[len(video) + len(audio)])
                        assert item.data and item.dts_us == item.pts_us and item.pts_us % 1000 == 0
                        assert item.timeline in (resets, resets + 1)
                        resets = item.timeline
                        pts = item.pts_us // 1000
                        if item.video:
                            assert item.data.startswith(b"\0\0\0\1")
                            if item.keyframe:
                                keys.append(pts)
                            video.append(pts)
                        else:
                            assert not item.keyframe
                            audio.append(pts)
                        total += len(item.data)
                    else:
                        assert isinstance(item, event.VIDEO_END)
                        ends += 1
                assert total <= 65536 or (total <= 4194304 and len(batch.events) == 1)
                max_bytes = max(max_bytes, total)
                if not batch.more:
                    break
                batch = demux.drain()
    assert digest.hexdigest() == expected["sha256"]
    expected_end = case.get("video_end", not case["truncated"] and case.get("video_tag") != "hvc1")
    assert first == 1 and ends == int(expected_end)
    if reference is not None:
        assert len(reference) == len(video) + len(audio)
    try:
        demux.finish()
    except ffi.LiveError.Malformed:
        assert case["truncated"]
        assert demux.failure_detail() == "flv_truncated"
    else:
        assert not case["truncated"]
        assert demux.failure_detail() is None
        demux.finish()
    assert len(video) == case["video_packets"] and keys == case["keyframe_pts_ms"]
    assert (video[0], video[-1]) == (case["first_pts_ms"], case["last_pts_ms"])
    assert resets == int(bool(case["timestamp_jump_ms"]))
    if case["audio"]:
        track = case["audio"]
        assert len(audio) == track["packets"]
        assert (audio[0], audio[-1]) == (track["first_pts_ms"], track["last_pts_ms"])
    else:
        assert not audio and False not in configs
    return len(video), len(audio), len(keys), resets, calls, max_bytes


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("运行断言时请关闭 Python 优化")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--require-hevc", action="store_true", help="要求至少一档 HEVC 配对样本")
    args = parser.parse_args()
    manifests = sorted(MATRIX.glob("*/manifest.json"))
    if args.require_hevc and not any(json.loads(path.read_bytes()).get("hevc") for path in manifests):
        raise SystemExit("缺少 HEVC 样本，请运行 python tools/android-media-matrix.py --profiles 720p --hevc")
    if not manifests:
        raise SystemExit("请先运行 tools/android-media-matrix.py")
    ffi = bindings()
    print("profile file video audio keys resets calls max_payload")
    for file in manifests:
        manifest = json.loads(file.read_bytes())
        assert manifest["schema"] == "simple-live-android-matrix-v1"
        names = ["avc.flv", "no-audio.flv", "long-gop.flv", "timestamp-jump.flv", "truncated.flv"]
        if manifest["hevc"]:
            names.extend(["hevc.flv", "hevc-legacy.flv"])
            for name in names:
                if (name not in manifest["cases"] or name not in manifest["files"]
                        or not (file.parent / name).is_file()):
                    raise SystemExit(f"缺少 {name}，请运行 python tools/android-media-matrix.py "
                                     f"--profiles {manifest['profile']} --hevc")
            packets = packet_reference(file.parent / "hevc.flv")
        for name in names:
            path = file.parent / name
            reference = packets if name.startswith("hevc") else None
            result = probe(ffi, path, manifest, 65536, reference)
            assert probe(ffi, path, manifest, 9973, reference)[:4] == result[:4]
            print(file.parent.name, name, *result, flush=True)
