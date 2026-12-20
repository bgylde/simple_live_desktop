"""功率计算使用合成数字验证算式，绝不作为设备实测数据。"""
import unittest

import power


def example():
    data = power.template()
    data["device"].update(unit="synthetic", model="test", os="test", abi="test", display="1080p", refresh_hz=60)
    data["input"].update(fixture_id="test", codec="test", container="test", resolution="1080p", fps=60, route="test")
    data["conditions"].update(brightness=50, volume=20, display_mode="test", network="test", power_source="test")
    data["meter"].update(kind="external", point="box", calibration="test", absolute_error_w=0.01)
    for key, build in data["builds"].items():
        build.update(commit=key, dependencies="test", mode="release")
    for case, row in data["scenarios"].items():
        if case == "B0":
            continue
        drawing = case in ("B1-overlay", "B5", "B6", "B7")
        row.update(backend="new" if not case.startswith("B1") else "old", decoder="same",
                   decode_mode="hardware", seed=0, density_per_s=0 if case in ("B1-video", "B2", "B3") else 5,
                   messages="test", filter="standard", renderer="canvas" if drawing else None,
                   overlay_fps=(20 if case == "B7" else 30) if drawing else None)
    inputs = dict(zip(power.CASES, (1, 4, 5, 3, 2, 2.2, 3, 3.5, 2.6)))
    for row in data["runs"]:
        row.update(status="verified", thermal_start="normal", thermal_end="normal",
                   average_power_w=inputs[row["scenario"]], evidence_id="test-" + row["run_id"])
    return data


class MeterTest(unittest.TestCase):
    def test_template_keeps_measurements_and_percentages_null(self):
        report = power.summarize(power.template())
        self.assertEqual(27, len(report["excluded"]))
        self.assertTrue(all(row["average_w"] is None for row in report["scenarios"].values()))
        self.assertTrue(all(row["reduction_pct"] is None for row in report["comparisons"].values()))

    def test_matching_inputs_use_physical_power_and_separate_idle_adjustment(self):
        results = power.summarize(example())["comparisons"]
        self.assertEqual(50, results["video"]["reduction_pct"])
        self.assertEqual(40, results["overlay"]["reduction_pct"])
        self.assertAlmostEqual(66.667, results["video"]["idle_adjusted_reduction_pct"])
        self.assertEqual(0.8, results["drawing"]["delta_w"])
        self.assertEqual(1.5, results["interaction"]["delta_w"])
        self.assertEqual(-0.4, results["variant"]["delta_w"])
        self.assertIsNone(results["interaction"]["reduction_pct"])

    def test_no_claim_for_uncalibrated_or_short_runs(self):
        for key, change in (
            ("meter", dict(kind="battery_percent")),
            ("meter", dict(calibration=None)),
            ("meter", dict(absolute_error_w=-1)),
            ("sample", dict(warmup_s=179)),
            ("sample", dict(duration_s=599)),
            ("conditions", dict(power_source=None)),
        ):
            data = example()
            data[key].update(change)
            self.assertIsNone(power.summarize(data)["comparisons"]["video"]["delta_w"])

    def test_different_decoder_or_load_cannot_be_compared(self):
        for change in (dict(decode_mode="software"), dict(decoder="other"), dict(seed=3),
                       dict(overlay_fps=60), dict(density_per_s=4)):
            data = example()
            data["scenarios"]["B1-overlay"].update(change)
            result = power.summarize(data)["comparisons"]["overlay"]
            self.assertEqual("different_conditions", result["status"])
            self.assertIsNone(result["reduction_pct"])

    def test_disjoint_order_or_initial_thermal_state_prevents_comparison(self):
        data = example()
        data["runs"].sort(key=lambda row: row["scenario"])
        self.assertEqual("not_interleaved", power.summarize(data)["comparisons"]["video"]["status"])
        data = example()
        data["runs"][1]["thermal_start"] = "warm"
        self.assertEqual("different_conditions", power.summarize(data)["comparisons"]["video"]["status"])

    def test_duplicate_evidence_rejected(self):
        data = example()
        data["runs"][0]["evidence_id"] = " " + data["runs"][1]["evidence_id"] + " "
        with self.assertRaises(ValueError):
            power.summarize(data)

    def test_failed_windows_and_missing_data_do_not_count(self):
        for change in (dict(status="failed", reason="meter_failed"), dict(status="excluded", reason="interrupted"),
                       dict(average_power_w=0), dict(average_power_w=float("nan")), dict(average_power_w=None)):
            data = example()
            data["runs"][1].update(change)
            report = power.summarize(data)
            self.assertEqual(2, report["scenarios"]["B1-video"]["samples"])
            self.assertEqual(2, report["excluded"][0]["index"])
            self.assertIsNone(report["comparisons"]["video"]["delta_w"])

    def test_overlap_with_variation_or_meter_uncertainty_does_not_claim_savings(self):
        data = example()
        data["runs"][1]["average_power_w"] = 1.9
        result = power.summarize(data)["comparisons"]["video"]
        self.assertEqual("no_clear_difference", result["status"])
        self.assertIsNone(result["reduction_pct"])
        data = example()
        data["meter"]["absolute_error_w"] = 1.0
        self.assertEqual("no_clear_difference", power.summarize(data)["comparisons"]["overlay"]["status"])

    def test_no_savings_when_spread_exceeds_the_difference_without_overlap(self):
        data = example()
        data["runs"][1]["average_power_w"] = 15
        self.assertEqual("no_clear_difference", power.summarize(data)["comparisons"]["video"]["status"])

    def test_idle_must_be_from_the_same_round_and_unloaded(self):
        for missing in ("idle", "order", "round"):
            data = example()
            if missing == "idle":
                data["scenarios"]["B0"]["density_per_s"] = 5
            elif missing == "order":
                data["runs"].sort(key=lambda row: row["scenario"] != "B0")
            else:
                data["runs"][0]["round"] = 4
            report = power.summarize(data)["comparisons"]["video"]
            self.assertEqual(50, report["reduction_pct"])
            self.assertIsNone(report["idle_adjusted_reduction_pct"])

    def test_drawing_requires_same_messages_and_filter_with_zero_rendering_in_b4(self):
        for change in (dict(messages="other"), dict(filter="other"), dict(overlay_fps=30)):
            data = example()
            data["scenarios"]["B4"].update(change)
            self.assertIsNone(power.summarize(data)["comparisons"]["drawing"]["delta_w"])

    def test_no_comparison_when_rounds_are_missing_or_duplicated(self):
        data = example()
        data["runs"][1]["round"] = 4
        self.assertEqual("not_interleaved", power.summarize(data)["comparisons"]["video"]["status"])
        data["runs"][1]["round"] = 2
        with self.assertRaises(ValueError):
            power.summarize(data)


if __name__ == "__main__":
    unittest.main()
