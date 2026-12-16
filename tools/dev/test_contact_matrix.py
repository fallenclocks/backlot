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



class SignoffTests(unittest.TestCase):
    def setUp(self):
        self.roles = ["first", "second", "third"]
        self.band = dict(pack="backlot.poc.test", scene="scene", role="first", node="loop",
                         region="hand", channel="effector", bone=42, start_sec=0, end_sec=1,
                         max_mm=1, status="proposed")

    def pair(self, fps=30):
        tf = dict(position=[0, 0, 0], rotation=[0, 0, 0, 1])
        poses = [dict(role=r, actor=dict(raw=i+1, gen=1), root=tf, bones=[[42, tf]])
                 for i, r in enumerate(self.roles)]
        supports, contacts = [], []
        for tick in range(1, fps+2):
            for r in self.roles:
                supports.append(dict(tick=tick, role=r, node="loop", pelvis_offset_m=[0]*3,
                                     composed_feet_m=[[0]*3, [0]*3]))
            contacts.append(dict(tick=tick, role="first", node="loop", actor=poses[0]["actor"],
                                 channel="effector", bone=42, target_world_m=[0]*3,
                                 source_offset_local_m=[0]*3, weight=1,
                                 measurement=dict(source="offline_fk", state="measured",
                                                  observed_gap_mm=2, requested_gap_mm=0, error_mm=2)))
        return dict(ticks_simulated=fps+1, initiator_build="a", target_build="b",
                    keyframes=[dict(tick=1, time_sec=1/fps, node_id="loop", poses=poses)],
                    contact_trace=dict(fps=fps, supports=supports, contacts=contacts))

    def evaluate(self, pair):
        return matrix.signoff.evaluate(pair, 30, (self.roles, [self.band]))

    def test_complete_tuple_and_invalid_observations(self):
        evidence = self.evaluate(self.pair())
        self.assertEqual(evidence["role_tuple"], list(zip(self.roles, ["a", "b", "preset_average"])))
        self.assertEqual(evidence["bands"][0]["samples"], 31)
        for change in [
            lambda p: p["keyframes"][0]["poses"].pop(),
            lambda p: p["keyframes"][0]["poses"][2]["root"].update(rotation=[0]*4),
            lambda p: p["keyframes"][0]["poses"][0]["bones"][0][1].update(position=[float("nan")]*3),
            lambda p: p["contact_trace"]["supports"].pop(),
            lambda p: p["contact_trace"]["contacts"].pop(5),
            lambda p: p["contact_trace"]["contacts"].append(p["contact_trace"]["contacts"][0]),
            lambda p: p["contact_trace"]["contacts"][1]["measurement"].update(state="missing"),
            lambda p: p["contact_trace"].update(fps=60),
        ]:
            pair = self.pair()
            change(pair)
            with self.assertRaises(ValueError):
                self.evaluate(pair)

    def test_signoff_cli(self):
        def execute(cmd, **kwargs):
            self.assertIn("--contact-trace", cmd)
            fps = int(cmd[cmd.index("--fps") + 1])
            report = sample()
            scene = report["scenes"][0]
            scene.update(pack_id="backlot.poc.test")
            for record in (report, scene):
                record.update(stage1_ik_layer="--stage1-ik" in cmd,
                              canonical_pelvis="--canonical-pelvis" in cmd,
                              blend_clearance="--blend-clearance" in cmd)
            for pair, builds in zip(scene["pairs"], [("a", "b"), ("b", "a")]):
                pair.update(self.pair(fps))
                pair["initiator_build"], pair["target_build"] = builds
            Path(cmd[-1]).write_text(json.dumps(report), encoding="utf8")
            return type("Run", (), {"returncode": 1})

        with (tempfile.TemporaryDirectory() as temp,
              patch.object(matrix, "PACKS", {"folder": ("test", 2)}),
              patch.object(matrix, "expected_pairs", return_value={("scene", "a", "b"), ("scene", "b", "a")}),
              patch.object(matrix.signoff, "load_bands", return_value={}),
              patch.object(matrix.signoff, "plans", return_value={"scene": (self.roles, [self.band])}),
              patch.object(matrix.subprocess, "run", side_effect=execute),
              contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO())):
            report, md = Path(temp)/"report.json", Path(temp)/"report.md"
            args = ["old", "new", "--signoff", "--out-report", str(report), "--out-markdown", str(md)]
            self.assertEqual(matrix.main(args + ["--fps", "30", "60"]), 2)
            with patch.object(matrix, "VARIANTS", {"default": [], "stage1": matrix.STAGE}):
                self.assertEqual(matrix.main(args), 2)
            self.assertEqual(matrix.main(args), 0)
            result = json.loads(report.read_bytes())
            self.assertEqual(result["signoff"]["proposed"]["breaches"], 18)
            self.assertIn("proposed bands exceeded in 18", md.read_text())
            groups = result["groups"]
            groups[0]["cases"].pop()
            with self.assertRaises(ValueError):
                matrix.signoff.summarize(groups, ["backlot.poc.test"])
            self.band["status"] = "approved"
            self.assertEqual(matrix.main(args), 1)
            self.band["max_mm"] = 2
            self.assertEqual(matrix.main(args), 0)

    def test_checked_in_plan_covers_every_manifest_role(self):
        bands = matrix.signoff.load_bands(Path(matrix.__file__).with_name("contact_signoff.toml"))
        for folder, (pack, _) in matrix.PACKS.items():
            path = matrix.ROOT / "showcase/phase1-pocs" / folder / "packs" / ("backlot.poc." + pack)
            matrix.signoff.plans(path, bands)
        self.assertFalse(bands)

    def test_checked_in_surface_budgets_are_the_approved_ones(self):
        b = matrix.signoff.load_surface_budgets(Path(matrix.__file__).with_name("contact_signoff.toml"))
        self.assertEqual(b["status"], "approved")
        self.assertEqual(b["non_contact_min_clearance_mm"], 2.0)
        self.assertEqual(b["vanilla_contact_gap_mm"], [0.0, 2.0])
        self.assertEqual(b["custom_compression_mm"], [1.0, 6.0])
        self.assertEqual(b["custom_max_residual_area_mm2"], 10.0)
        self.assertEqual(b["cpu_ms_per_scene_p95"], 1.4)
        self.assertEqual(b["review_sample_cases"], 6)

    def test_invalid_surface_budgets_are_rejected(self):
        import tempfile
        good = Path(matrix.__file__).with_name("contact_signoff.toml").read_text(encoding="utf-8")
        for bad in ("custom_compression_mm = [6.0, 1.0]", "review_sample_cases = 0",
                    'status = "maybe"', "cpu_ms_per_scene_p95 = -1.0"):
            key = bad.split(" = ")[0]
            lines = [bad if line.startswith(key + " = ") and i < 20 else line
                     for i, line in enumerate(good.splitlines())]
            with tempfile.TemporaryDirectory() as tmp:
                path = Path(tmp) / "policy.toml"
                path.write_text("\n".join(lines), encoding="utf-8")
                with self.assertRaises(ValueError, msg=bad):
                    matrix.signoff.load_surface_budgets(path)


if __name__ == "__main__":
    unittest.main()
