"""仅使用已生成的宿主绑定。虚拟时间与替代宽度不能测 Apple 绘制性能。"""
from bisect import bisect_right
from pathlib import Path
import sys


ROOT = Path(__file__).resolve().parents[3]
BRIDGE = ROOT / "target/apple/check"


def check_replay(ffi, rate, draw, blocked, patterns):
    if rate < 0:
        times = [*range(2000, 7000, 50), *range(7000, 8000), *range(8000, 12000, 200)]
    else:
        times = [i * 1000 // rate for i in range(12 * rate)]
    if not times:
        return 0, 0, 0
    layout = ffi.create_overlay_layout(ffi.OverlayConfig(
        width_dp=390, height_dp=219, font_dp=18, area_percent=50, blocked=blocked, patterns=patterns))
    cursor = filtered = shown = 0
    for now in range(0, 12001, 40):
        end = bisect_right(times, now)
        if end == cursor:
            continue
        assert 0 < end - cursor <= 64
        batch = ffi.overlay_samples(42, cursor, end - cursor)
        passed = layout.prepare(end, now, batch)
        expected = [i for i, item in enumerate(batch) if not patterns and not any(w in item.text for w in blocked)]
        assert passed == expected
        filtered += len(batch) - len(passed)
        widths = [80 if draw and i in passed else 0 for i in range(len(batch))]
        frame = layout.place(end, now, widths)
        shown += len(frame.added)
        assert frame.received == end == frame.blocked + frame.invalid + frame.expired + frame.limited + shown
        assert frame.displayed == shown and frame.blocked == filtered
        for motion in frame.added:
            assert motion.index in passed and 0 < motion.center_y < 219 and motion.duration_ms > 0
            assert (motion.from_x > motion.to_x) == (batch[motion.index].placement == "scroll")
        cursor = end
    assert cursor == len(times) and (draw or not shown)
    return cursor, filtered, shown


def main():
    if not __debug__:
        raise SystemExit("需要启用 Python 断言")
    if not (BRIDGE / "simple_live_ffi.py").exists():
        raise SystemExit("请先运行 python tools/apple-bridge.py check")
    sys.path.insert(0, str(BRIDGE))
    import simple_live_ffi as ffi
    swift = (BRIDGE / "simple_live_ffi.swift").read_text(encoding="utf-8")
    for token in ["func overlaySamples(seed: Int64, first: Int64, count: Int32)",
                  "func createOverlayLayout(config: OverlayConfig)", "func prepare(batchId: Int64",
                  "func place(batchId: Int64", "case hevcConfig(id: Int64"]:
        assert token in swift, token
    for rate in (0, 5, 20, 50, 100, 200, -1):
        received, blocked, shown = check_replay(ffi, rate, True, ["晚"], [])
        assert (received, blocked, 0) == check_replay(ffi, rate, False, ["晚"], [])
        assert (received, received, 0) == check_replay(ffi, rate, True, [], [".*"])
        print(f"输入 {rate}，收取 {received}，过滤 {blocked}，替代宽度入场 {shown}")
    if "--syntax" in sys.argv:
        sys.path.insert(0, str(ROOT / "target/apple/syntax"))
        from tree_sitter import Language, Parser
        import tree_sitter_swift
        parser = Parser(Language(tree_sitter_swift.language()))
        sources = sorted((ROOT / "apps/apple").rglob("*.swift"))
        for source in sources:
            assert not parser.parse(source.read_bytes()).root_node.has_error, source.name
        print(f"tree-sitter 解析通过，共 {len(sources)} 个 Swift 文件。未执行 Swift 类型检查或编译。")


if __name__ == "__main__":
    main()
