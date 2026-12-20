"""生成独立于 APK 资产的离线播放器矩阵，用 ffprobe 检查封装、编解码与时间戳。"""
import argparse
from fractions import Fraction
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "target/android-matrix"
PROFILES = {
    "720p": (1280, 720, 30),
    "1080p30": (1920, 1080, 30),
    "1080p60": (1920, 1080, 60),
    "4k": (3840, 2160, 30),
}
DURATION = 12
SCHEMA = "simple-live-android-matrix-v1"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(path):
    with path.open("rb") as data:
        return hashlib.file_digest(data, "sha256").hexdigest()


def write_json(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8", newline="\n")


def version(tool):
    return subprocess.check_output([tool, "-version"], text=True, encoding="utf-8").splitlines()[0]


def ffmpeg(folder, *args):
    subprocess.run(["ffmpeg", "-hide_banner", "-nostdin", "-loglevel", "error",
                    "-filter_threads", "1", "-threads", "1", "-y", *args], cwd=folder, check=True)


def encode(folder, filename, shape, gop, hevc=False):
    width, height, rate = shape
    frames = gop * rate
    codec = (["-c:v", "libx265", "-tag:v", "hvc1", "-x265-params",
              f"pools=none:frame-threads=1:wpp=0:info=0:open-gop=0:scenecut=0:keyint={frames}:log-level=error"]
             if hevc else ["-c:v", "libx264", "-sc_threshold", "0"])
    ffmpeg(folder,
           "-f", "lavfi", "-i", f"testsrc2=size={width}x{height}:rate={rate}:duration={DURATION}",
           "-f", "lavfi", "-i", f"sine=frequency=440:sample_rate=48000:duration={DURATION}",
           "-map", "0:v:0", "-map", "1:a:0", "-map_metadata", "-1",
           *codec, "-pix_fmt", "yuv420p", "-threads:v", "1", "-crf", "26", "-preset", "veryfast",
           "-g", str(frames), "-bf", "0", "-af", "volume=0.25", "-c:a", "aac", "-ac", "2",
           "-threads:a", "1", "-b:a", "64k", "-flags:v", "+bitexact", "-flags:a", "+bitexact",
           "-fflags", "+bitexact", filename)


def hls(root, source, name, fragmented):
    path = root / name
    path.mkdir()
    extra = (["-hls_segment_type", "fmp4", "-hls_fmp4_init_filename", "init.mp4"]
             if fragmented else ["-hls_segment_type", "mpegts"])
    suffix = "m4s" if fragmented else "ts"
    segment = "segment%02d." + suffix
    ffmpeg(path, "-i", "../" + source, "-map", "0:v:0", "-map", "0:a:0",
           "-c", "copy", "-fflags", "+bitexact", "-f", "hls", "-hls_time", "2",
           "-hls_flags", "independent_segments", "-hls_playlist_type", "vod",
           "-hls_list_size", "0", *extra, "-hls_segment_filename", segment, "index.m3u8")
    playlist = path / "index.m3u8"
    lines = playlist.read_text(encoding="utf-8").splitlines()
    files = [line for line in lines if line and not line.startswith("#")]
    require("#EXT-X-ENDLIST" in lines and files == [segment % n for n in range(DURATION // 2)],
            f"{name} 播放列表或分片数量异常")
    if fragmented:
        require('#EXT-X-MAP:URI="init.mp4"' in lines and (path / "init.mp4").stat().st_size > 8,
                f"{name} 缺少初始化段")
    for relative in files:
        with (path / relative).open("rb") as data:
            header = data.read(8)
        require(header[4:8] in (b"styp", b"moof") if fragmented else header[:1] == b"\x47",
                f"{name} 分片格式错误 {relative}")
    return playlist


def faults(folder, first_pts_ms):
    # 在同一条完整 FLV 的视频标签内部截断，另外构造音视频同时向前跳变的输入。
    data = bytearray((folder / "avc.flv").read_bytes())
    require(data[:4] == b"FLV\x01", "生成文件没有 FLV 头")
    offset = int.from_bytes(data[5:9], "big") + 4
    cut = None
    # FLV 为 AAC 编码延迟留出时间，视频首包不一定在零点（60 fps 可能相差一帧以上）。
    boundary = first_pts_ms + 6_000
    while offset < len(data):
        require(offset + 15 <= len(data), "源 FLV 标签头损坏")
        kind = data[offset]
        size = int.from_bytes(data[offset + 1:offset + 4], "big")
        stamp = int.from_bytes(data[offset + 4:offset + 7], "big") | (data[offset + 7] << 24)
        end = offset + 11 + size
        require(end + 4 <= len(data) and int.from_bytes(data[end:end + 4], "big") == size + 11,
                "源 FLV 标签尾损坏")
        if cut is None and kind == 9 and stamp >= boundary:
            require(stamp == boundary and size > 32 and data[offset + 11:offset + 13] == b"\x17\x01",
                    "截断位置不是第六秒的 AVC 关键帧")
            cut = offset + 11 + size // 2
            with (folder / "avc.flv").open("rb") as source:
                (folder / "truncated.flv").write_bytes(source.read(cut))
        if kind in (8, 9) and stamp >= boundary:
            changed = (stamp + 7_000).to_bytes(4, "big")
            data[offset + 4:offset + 8] = changed[1:] + changed[:1]
        offset = end + 4
    require(cut is not None, "未找到截断位置")
    (folder / "timestamp-jump.flv").write_bytes(data)
    return cut


def probe(path, shape, codec, *, audio=True, gop=2, truncated=False, jump=False):
    entries = ("stream=index,codec_type,codec_name,width,height,pix_fmt,r_frame_rate,sample_rate,channels:"
               "packet=stream_index,pts_time,dts_time,flags:format=format_name")
    command = ["ffprobe", "-v", "error", "-threads", "1", "-protocol_whitelist", "file",
               "-show_entries", entries, "-of", "json", path.name]
    result = subprocess.run(command, cwd=path.parent, capture_output=True, check=True)
    require(truncated or not result.stderr, f"ffprobe 报告异常 {path.name}")
    report = json.loads(result.stdout)
    streams = report["streams"]
    tracks = {item["codec_type"]: item for item in streams}
    require(len(streams) == 1 + int(audio) and "video" in tracks and ("audio" in tracks) == audio,
            f"{path.name} 轨道数量错误")
    video = tracks["video"]
    width, height, rate = shape
    require((video["codec_name"], video["width"], video["height"], video["pix_fmt"]) ==
            (codec, width, height, "yuv420p") and Fraction(video["r_frame_rate"]) == rate,
            f"{path.name} 视频参数不匹配")
    container = report["format"]["format_name"].split(",")[0]
    require(container == {".flv": "flv", ".mp4": "mov", ".m3u8": "hls"}[path.suffix],
            f"{path.name} 封装格式不匹配")
    packets = [p for p in report["packets"] if p["stream_index"] == video["index"]]
    expected = (6 if truncated else DURATION) * rate
    reported = len(packets)
    # 有些版本的 ffprobe 报告最后一个残包，有些直接忽略。完整区间必须独立通过全部检查。
    if truncated and reported == expected + 1:
        partial = packets.pop()
        require("C" in partial["flags"] and
                abs(float(partial["pts_time"]) - float(packets[0]["pts_time"]) - 6) < 0.002,
                f"{path.name} 末包没有在预期位置损坏")
    require(len(packets) == expected and all("C" not in p["flags"] for p in packets),
            f"{path.name} 完整视频包数量或标记错误")
    pts = [round(float(p["pts_time"]) * 1000) for p in packets]
    dts = [round(float(p["dts_time"]) * 1000) for p in packets]
    keys = [i for i, p in enumerate(packets) if "K" in p["flags"]]
    require(pts == dts and keys == list(range(0, len(packets), gop * rate)),
            f"{path.name} 关键帧或解码时间不匹配")
    for i, actual in enumerate(pts):
        shift = 7_000 if jump and i >= rate * 6 else 0
        require(abs(actual - pts[0] - i * 1000 / rate - shift) <= 2,
                f"{path.name} 第 {i} 个视频时间戳异常")
    summary = dict(container=container, codec=codec, width=width, height=height, fps=rate,
                   video_packets=len(packets), reported_video_packets=reported,
                   first_pts_ms=pts[0], last_pts_ms=pts[-1],
                   keyframe_pts_ms=[pts[i] for i in keys], gop_seconds=gop,
                   truncated=truncated, timestamp_jump_ms=7_000 if jump else 0,
                   probe_reported_error=bool(result.stderr), audio=None)
    if audio:
        sound = tracks["audio"]
        require((sound["codec_name"], int(sound["sample_rate"]), sound["channels"]) == ("aac", 48_000, 2),
                f"{path.name} 音频参数不匹配")
        stamps = [round(float(p["pts_time"]) * 1000) for p in report["packets"]
                  if p["stream_index"] == sound["index"]]
        require(len(stamps) > 1 and all(a < b for a, b in zip(stamps, stamps[1:])),
                f"{path.name} 音频包或时间戳错误")
        gaps = [b - a for a, b in zip(stamps, stamps[1:]) if b - a > 100]
        require((len(gaps) == 1 and 7_020 <= gaps[0] <= 7_023) if jump else not gaps,
                f"{path.name} 音频跳变不匹配")
        require(abs(stamps[-1] - pts[-1]) < 150, f"{path.name} 音视频结束时间差过大")
        summary["audio"] = dict(codec="aac", sample_rate=48_000, channels=2, packets=len(stamps),
                                first_pts_ms=stamps[0], last_pts_ms=stamps[-1])
    return summary


def legacy_hevc(source, dest):
    """将本地 FFmpeg 生成的无 B 帧 hvc1 标签改写为 CodecID 12，保留原始压缩数据。"""
    data = source.read_bytes()
    require(data[:9] == b"FLV\x01\x05\x00\x00\x00\x09" and data[9:13] == bytes(4), "增强 FLV 头不匹配")
    output = bytearray(data[:13])
    offset = 13
    configs = frames = 0
    video_end = False
    last_video = None

    def emit(header, body):
        output.extend(header[:1] + len(body).to_bytes(3, "big") + header[4:] + body)
        output.extend((11 + len(body)).to_bytes(4, "big"))

    while offset < len(data):
        header = data[offset:offset + 11]
        size = int.from_bytes(header[1:4], "big")
        end = offset + 11 + size
        require(end + 4 <= len(data) and int.from_bytes(data[end:end + 4], "big") == size + 11,
                "增强 FLV 标签长度错误")
        body = data[offset + 11:end]
        offset = end + 4
        if header[0] == 18:
            continue  # 不复制指向原始文件偏移的索引或描述增强编码的脚本。
        if header[0] == 8:
            emit(header, body)
            continue
        require(header[0] == 9 and len(body) >= 5 and body[0] & 128 and body[1:5] == b"hvc1",
                "需要 hvc1 增强视频标签")
        kind = body[0] & 15
        if kind == 4:
            continue
        require(not video_end, "增强视频序列结束后仍有视频")
        if kind == 2:
            require(last_video is not None and len(body) == 5, "增强视频结束标签错误")
            video_end = True
            continue  # 最后单独追加旧式视频序列结束标签。
        require(kind in (0, 1, 3) and body[0] & 0x70 in (0x10, 0x20), "意外的增强视频包")
        if kind == 0:
            configs += 1
        else:
            frames += 1
            last_video = header
        if kind == 1:
            require(body[5:8] == bytes(3), "本矩阵只转换零合成偏移输入")
        prefix = bytes([(body[0] & 0x70) | 12, int(kind != 0), 0, 0, 0])
        emit(header, prefix + body[8 if kind == 1 else 5:])
    require(configs == 1 and last_video and frames, "缺少 HEVC 配置或视频")
    emit(last_video, b"\x1c\x02\x00\x00\x00")
    dest.write_bytes(output)
    return frames, video_end


def generate(base, profile, hevc):
    shape = PROFILES[profile]
    cases = {}
    for codec, source, label in [("h264", "avc.flv", "avc"), ("hevc", "hevc.mp4", "hevc")]:
        if codec == "hevc" and not hevc:
            continue
        encode(base, source, shape, 2, hevc=codec == "hevc")
        cases[source] = probe(base / source, shape, codec)
        if codec == "hevc":
            ffmpeg(base, "-i", source, "-map", "0:v:0", "-map", "0:a:0", "-c", "copy",
                   "-fflags", "+bitexact", "-f", "flv", "hevc.flv")
            ref = probe(base / "hevc.flv", shape, codec)
            count, video_end = legacy_hevc(base / "hevc.flv", base / "hevc-legacy.flv")
            cases["hevc.flv"] = dict(ref, video_tag="hvc1", video_end=video_end)
            require(count == ref["video_packets"], "旧式 HEVC 压缩包数量不匹配")
            # FFmpeg 对私有 CodecID 的支持不一致。用增强源的时间和逐包哈希作独立参照。
            cases["hevc-legacy.flv"] = dict(ref, video_tag="CodecID12", reference="hevc.flv")
        for fragment, suffix in [(False, "ts"), (True, "fmp4")]:
            playlist = hls(base, source, f"{label}-hls-{suffix}", fragment)
            cases[playlist.relative_to(base).as_posix()] = probe(playlist, shape, codec)
    encode(base, "long-gop.flv", shape, 6)
    ffmpeg(base, "-i", "avc.flv", "-map", "0:v:0", "-c:v", "copy", "-an",
           "-fflags", "+bitexact", "no-audio.flv")
    cut = faults(base, cases["avc.flv"]["first_pts_ms"])
    for name, flags in [("long-gop.flv", dict(gop=6)), ("no-audio.flv", dict(audio=False)),
                        ("timestamp-jump.flv", dict(jump=True)), ("truncated.flv", dict(truncated=True))]:
        cases[name] = probe(base / name, shape, "h264", **flags)
    files = {p.relative_to(base).as_posix(): dict(bytes=p.stat().st_size, sha256=sha(p))
             for p in sorted(base.rglob("*")) if p.is_file()}
    manifest = dict(schema=SCHEMA, profile=profile, duration_seconds=DURATION, hevc=hevc,
                    ffmpeg=version("ffmpeg"), ffprobe=version("ffprobe"), generator_sha256=sha(Path(__file__)),
                    truncated_at_byte=cut, cases=cases, files=files)
    write_json(base / "manifest.json", manifest)
    checksums = [f"{item['sha256']}  {name}\n" for name, item in files.items()]
    checksums.append(f"{sha(base / 'manifest.json')}  manifest.json\n")
    (base / "SHA256SUMS").write_text("".join(checksums), encoding="ascii", newline="\n")
    return len(cases), sum(item["bytes"] for item in files.values())


def build(profile, hevc):
    name = profile + ("-hevc" if hevc else "")
    output = OUT / name
    if output.exists():
        require(output.resolve() == output and (output / "manifest.json").is_file(), f"拒绝覆盖未知目录 {name}")
        prior = json.loads((output / "manifest.json").read_bytes())
        require(prior.get("schema") == SCHEMA and prior["profile"] == profile and prior["hevc"] == hevc,
                f"已有目录不是该档样本 {name}")
        allowed = set(prior["files"]) | {"manifest.json", "SHA256SUMS"}
        require(all(p.relative_to(output).as_posix() in allowed for p in output.rglob("*") if p.is_file()),
                f"已有目录含其他文件 {name}")
    with tempfile.TemporaryDirectory(dir=OUT) as temp:
        stage = Path(temp) / name
        stage.mkdir()
        count, size = generate(stage, profile, hevc)
        old = Path(temp) / "previous"
        if output.exists():
            output.rename(old)
        try:
            stage.rename(output)
        except OSError:
            if old.exists():
                old.rename(output)
            raise
    print(f"{output.relative_to(ROOT).as_posix()}  {count - int(hevc)} 项通过 ffprobe，"
          f"{int(hevc)} 项旧式标签转换，媒体共 {size} 字节")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profiles", nargs="+", choices=PROFILES, default=["720p"],
                        help="逐档生成，默认仅 720p30")
    parser.add_argument("--hevc", action="store_true", help="另加 HEVC MP4、两种 HLS 和两种 FLV，要求 libx265 与增强 FLV 复用器")
    args = parser.parse_args()
    try:
        OUT.mkdir(parents=True, exist_ok=True)
        require(OUT.resolve() == OUT, "输出目录不能经过符号链接")
        for profile in dict.fromkeys(args.profiles):
            build(profile, args.hevc)
    except (KeyError, ValueError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"媒体矩阵生成失败，{error}")


if __name__ == "__main__":
    main()
