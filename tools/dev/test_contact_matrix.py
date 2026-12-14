"""Offline negative controls for the comparison gate. No game or CLI required."""
import contextlib
import copy
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import contact_matrix as matrix


def sample():
    settings = dict(stage1_ik_layer=False, canonical_pelvis=False, blend_clearance=False)
    pair = dict.fromkeys(matrix.METRICS, 1)
    pair.update(initiator_build="a", target_build="b", passed=False, ticks_simulated=30,
                keyframes=[dict(tick=15, time_sec=0.25)], issues=["1 joint ROM violation(s)"],
                min_hand_to_entry_clearance_mm=None, hand_clearance_depth_clamped=False)
    scene = dict(pack_id="pack", scene_id="scene", profile="hug", total_pairs=2,
                 passed_pairs=0, passed=False, pairs=[pair, dict(pair, initiator_build="c")],
                 **settings)
    budgets = dict.fromkeys(matrix.BUDGETS, 100)
    return dict(total_pairs=2, total_scenes=1, passed_pairs=0, failed_pairs=2, passed=False,
                budgets=dict(budgets, allow_pole_flips=False), mode="full", scenes=[scene],
                **settings)


class MatrixTests(unittest.TestCase):
    def setUp(self):
        self.before = sample()
        self.after = copy.deepcopy(self.before)
        self.scene = self.after["scenes"][0]
        self.pairs = self.scene["pairs"]
        self.expected = {("scene", i, "b") for i in ("a", "c")}

    def compare(self):
        a, b = [matrix.rows(r, self.expected, "pack", "default", 60)
                for r in (self.before, self.after)]
        return matrix.compare_group(a, b, "pack", "default", 60)

    def test_worsening_in_a_failing_pair_cannot_hide_behind_an_improvement(self):
        name = "max_foot_skate_mm_s"
        self.before["scenes"][0]["pairs"][0][name] = 2
        self.pairs[0][name] = 0.5
        self.pairs[1][name] = 1.5
        self.pairs.reverse()
        group = self.compare()
        self.assertEqual(group["metrics"][name]["delta"], -0.5)
        self.assertEqual(group["summary"]["regression_cases"], 1)
        self.assertIn(name, group["cases"][1]["regressions"][0])

    def test_duration_coverage_and_clamp(self):
        self.pairs[0].update(ticks_simulated=31, hand_clearance_depth_clamped=True)
        self.pairs[1][matrix.CLEARANCE] = 5
        group = self.compare()
        self.assertEqual(group["summary"]["coverage_changes"], 2)
        self.assertEqual(group["summary"]["regression_cases"], 1)
        self.assertEqual(group["metrics"][matrix.CLEARANCE]["measured"], [0, 1])
        self.assertIsNone(group["metrics"][matrix.CLEARANCE]["delta"])
        self.before["scenes"][0]["pairs"][1][matrix.CLEARANCE] = 6
        self.assertEqual(self.compare()["summary"]["regression_cases"], 2)

    def test_each_metric_and_new_failure(self):
        for metric in matrix.METRICS:
            with self.subTest(metric=metric):
                old = {metric: 1, "passed": True, "hand_clearance_depth_clamped": False,
                       "issues": [], **dict.fromkeys(set(matrix.METRICS) - {metric}, 0)}
                new = dict(old, passed=False, issues=["failure"])
                new[metric] = 0 if metric == matrix.CLEARANCE else 2
                self.assertEqual(len(list(matrix.compare(old, new))), 2)

    def test_reject_invalid_numbers_settings_and_missing_data(self):
        for record, key, values in [
            (self.pairs[0], "max_ik_error_mm", [float("nan"), float("inf"), None, True, "1", -1]),
            (self.pairs[0], "pole_flips", [0.5, True]),
            (self.pairs[0], matrix.CLEARANCE, [False, float("-inf")]),
            (self.pairs[0], "ticks_simulated", [0, True, 1.5]),
            (self.pairs[0], "keyframes", [[], [dict(tick=15, time_sec=0.5)]]),
            (self.pairs[0], "issues", [[], [None]]),
            (self.pairs[0], "initiator_build", ["c", "unknown"]),
            (self.pairs[0], "hand_clearance_depth_clamped", [0]),
            (self.scene, "pairs", [self.pairs[:1]]),
            (self.scene, "profile", ["prone"]),
            (self.scene, "pack_id", ["other"]),
            (self.scene, "total_pairs", [1]),
            (self.scene, "canonical_pelvis", [True]),
            (self.after, "mode", ["fast"]),
            (self.after, "stage1_ik_layer", [True]),
            (self.after, "failed_pairs", [1]),
            (self.after, "passed_pairs", [False]),
            (self.after["budgets"], "max_ik_error_mm", [None, 101]),
        ]:
            for value in values:
                with self.subTest(key=key, value=value), patch.dict(record, {key: value}):
                    with self.assertRaises(ValueError):
                        self.compare()
        with self.assertRaises(ValueError):
            json.loads('{"passed":true,"passed":false}', object_pairs_hook=matrix.unique_fields)

    def run_cli(self, *flags, code=1):
        def execute(cmd, **kwargs):
            fps = int(cmd[cmd.index("--fps") + 1])
            self.rates.append(fps)
            data = copy.deepcopy(self.before if cmd[0].name == "old" else self.after)
            for pair in data["scenes"][0]["pairs"]:
                pair["keyframes"][0]["time_sec"] = 15 / fps
            Path(cmd[-1]).write_text(json.dumps(data), encoding="utf-8")
            return type("Run", (), {"returncode": code})

        self.rates = []
        with (patch.object(matrix, "PACKS", {"folder": ("test", 2)}),
              patch.object(matrix, "VARIANTS", {"default": []}),
              patch.object(matrix, "expected_pairs", return_value=self.expected),
              patch.object(matrix.subprocess, "run", side_effect=execute),
              contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO())):
            for report in [self.before, self.after]:
                report["scenes"][0]["pack_id"] = "backlot.poc.test"
            return matrix.main(["old", "new", *flags])

    def test_cli_default_and_all_rates_deterministic(self):
        self.assertEqual(self.run_cli(), 0)
        self.assertEqual(self.rates, [60, 60])
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "comparison.json"
            flags = ["--out-report", str(path), "--fps", "30", "60", "120"]
            self.assertEqual(self.run_cli(*flags), 0)
            self.assertEqual(self.rates, [30, 30, 60, 60, 120, 120])
            result = path.read_bytes()
            report = json.loads(result)
            self.assertEqual(report["summary"]["candidate"]["failing"], 6)
            self.assertEqual(report["status"], "clean")
            self.pairs.reverse()
            self.assertEqual(self.run_cli(*flags), 0)
            self.assertEqual(path.read_bytes(), result)
            self.pairs[0]["max_ik_error_mm"] = 2
            self.assertEqual(self.run_cli(*flags), 1)
            self.assertEqual(json.loads(path.read_bytes())["status"], "changed")
            del self.pairs[0]["max_ik_error_mm"]
            self.assertEqual(self.run_cli(*flags), 2)
            report = json.loads(path.read_bytes())
            self.assertEqual(report["status"], "invalid")
            self.assertEqual(report["summary"]["total"], 0)

    def test_cli_rejects_wrong_exit_and_bad_rates(self):
        self.assertEqual(self.run_cli(code=0), 2)
        for rates in [("60", "60"), ("60", "--fps", "60"), ("59",)]:
            with self.assertRaises(SystemExit) as error:
                self.run_cli("--fps", *rates)
            self.assertEqual(error.exception.code, 2)
            self.assertEqual(self.rates, [])


if __name__ == "__main__":
    unittest.main()
