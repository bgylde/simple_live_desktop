"""主机离线检查，不调用 Gradle、adb 或设备。"""
import hashlib
from io import BytesIO
import unittest
from zipfile import ZipFile

from run import scenario_asset, scenario_summary


def samples():
    records = [{"name": "device"}]
    for turn, order in enumerate(("234567", "456723", "672345"), 1):
        for case in order:
            feed = case >= "4"
            draw = case >= "5"
            chat = case == "6"
            records.append(dict(
                name="B" + case, backend="MEDIA3" if case == "2" else "RUST_FLV",
                session=1, attempt=1, round=turn, seconds=3, elapsed_ms=3000, decoder="synthetic",
                first_callback_ms=15, process_cpu_ms=turn * 60, main_cpu_ms=turn * 16,
                callbacks=3, submitted_delta=74, seed=42 if feed else None, rate=20 if feed else None,
                messages=60 if feed else 0, batches=58 if feed else 0, blocked=15 if feed else 0,
                fps=(24 if case == "7" else 30) if draw else None, scheduled_end=draw,
                draws=80 if draw else 0, deliveries=20 if draw else 0, visible_peak=18 if draw else 0,
                chat_rows=45 if chat else 0, chat_batches=44 if chat else 0, chat_peak=8 if chat else 0,
                close_ms=35, callbacks_after_close=0, closed=True,
            ))
    return records


class ScenariosTest(unittest.TestCase):
    def test_summary_keeps_groups_and_normalizes_each_sample_before_median(self):
        records = samples()
        next(row for row in records if row["name"] == "B2" and row["round"] == 2)["elapsed_ms"] = 9000
        result = scenario_summary(records, 3, 3)
        self.assertIsNone(result["power_w"])
        self.assertEqual(6, len(result["median"]))
        self.assertEqual(20, result["median"]["B2"]["process_cpu_ms_per_s"])
        self.assertEqual(15, result["median"]["B4"]["blocked"])
        self.assertEqual(8, result["median"]["B6"]["chat_peak"])
        self.assertEqual(0, result["median"]["B7"]["chat_peak"])

    def test_rejects_incomplete_or_noncomparable_groups(self):
        with self.assertRaises(ValueError):
            scenario_summary(samples()[:-1], 3, 3)
        for case, key, value in [
            ("B2", "backend", "RUST_FLV"), ("B3", "session", 2),
            ("B2", "decoder", None), ("B6", "chat_rows", 44), ("B6", "chat_batches", 0),
            ("B3", "first_callback_ms", None), ("B3", "submitted_delta", 0),
            ("B4", "draws", 1), ("B4", "seed", 17), ("B4", "blocked", 16),
            ("B5", "messages", 59), ("B5", "draws", 0), ("B6", "chat_peak", 9),
            ("B7", "fps", 30), ("B7", "callbacks_after_close", 1),
        ]:
            with self.subTest(case=case, key=key), self.assertRaises(ValueError):
                records = samples()
                next(r for r in records if r["name"] == case)[key] = value
                scenario_summary(records, 3, 3)

    def test_uses_bundled_media_and_rejects_legacy_apk(self):
        apk = BytesIO()
        with ZipFile(apk, "w") as package:
            package.writestr("classes.dex", b"old")
            package.writestr("assets/demo.flv", b"fixture")
        with self.assertRaises(SystemExit):
            scenario_asset(apk)
        with ZipFile(apk, "a") as package:
            package.writestr("classes2.dex", b"Lorg/simplelive/danmaku/ScenarioBenchmark;")
        self.assertEqual(hashlib.sha256(b"fixture").hexdigest(), scenario_asset(apk))


if __name__ == "__main__":
    unittest.main()
