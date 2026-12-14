"""Synthetic point-on-prop regressions. No game, external clips or CLI build required."""
import json
import math
import unittest
from unittest.mock import Mock, patch

from inspect_capture import inspect, replay


def capture():
    scope = dict(session_id="qa", scene_id=12, target_raw=2, target_generation=7)
    geometry = dict(player_raw=3, player_generation=8, prop_raw=4, attachment_seq=1)
    plan = dict(session_id="qa", scene_id=12, scenario="paired-carry",
                player=dict(raw=3, gen=8), target=dict(raw=2, gen=7))
    rows = []
    for i in range(4):
        tick = 5 + i
        query = dict(**plan, tick=tick, model_hash=21, prop_hash=45, target_bone=11)
        for actor in ("target", "player"):
            query[actor] = dict(plan[actor])
        # A fixed local 10 cm lever translates and turns through +90 degrees.
        q = math.sqrt(0.5)
        position = [i, -i, 1]
        rotation = [0, 0, 0, 1] if i == 0 else [0, 0, q, q]
        socket = [0.1, 0, 1] if i == 0 else [i, -i + 0.1, 1]
        pose = dict(query=query, attachment_seq=1, prop_raw=4, socket_bone=16,
                    socket_world_m=socket, target_world_m=[1, 0, 0],
                    world_from_prop=dict(position=position, rotation=rotation))
        obs = dict(tick=tick, trace_seq=i+1, pose=pose, coverage_complete=True,
                   obstacle_scan_tick=tick, rig=dict(tick=tick),
                   solver_contact=dict(tick=tick, radial_offset_m=[0.003, 0.004]),
                   arm=dict(tick=tick, wrist_clamped=True))
        rows.append(dict(**scope, **geometry, tick=tick, trace_seq=i+1, pose_tick=tick,
                         obstacle_scan_tick=tick, coverage_complete=True, ok=True,
                         prop_tip_to_mouth_error_mm=4., observation=obs))
    return dict(**scope, scenario=plan["scenario"], evidence_version=2,
                capture=dict(phase="after_commands", plan=plan),
                geometry=dict(**geometry, frame="world_m"), probe_samples=rows)


class SocketDriftTests(unittest.TestCase):
    def setUp(self):
        self.report = capture()
        self.samples = self.report["probe_samples"]

    def test_rigid_motion_quaternion_sign_and_cumulative_slip(self):
        pose = self.samples[2]["observation"]["pose"]
        frame = pose["world_from_prop"]
        frame["rotation"] = [-v for v in frame["rotation"]]
        pose["socket_world_m"][1] += 0.006
        self.samples[3]["observation"]["pose"]["socket_world_m"][1] += 0.010
        rows = list(inspect(self.report))
        self.assertTrue(all(r["socket_reference_tick"] == 5 for r in rows))
        self.assertIsNone(rows[0]["socket_drift_mm"])
        for row, mm in zip(rows[1:], [0, 6, 10]):
            self.assertAlmostEqual(row["socket_drift_mm"], mm)

    def test_contact_error_corridor_estimate_and_arm_solution_are_independent(self):
        row = next(inspect(self.report))
        self.assertEqual(row["solver_radial_source"], "corridor_estimate")
        self.assertEqual(row["solver_radial_mm"], 5)
        self.assertEqual(row["observed_error_mm"], 4)
        self.assertTrue(row["wrist_clamped"])
        self.assertIsNone(row["arm_solver_residual_mm"])
        self.assertIsNone(row["swing_excess_deg"])
        self.samples[0]["observation"]["arm"]["diagnostic"] = dict(
            swing_excess_deg=1., twist_excess_deg=0.,
            target_world_m=[0., 1., 0.], solved_world_m=[0., 1., 0.008])
        row = next(inspect(self.report))
        self.assertEqual(row["swing_excess_deg"], 1)
        self.assertEqual(row["arm_solver_residual_mm"], 8)
        self.assertEqual(row["observed_error_mm"], 4)

    def test_wrong_binding_or_invalid_observation_breaks_reference(self):
        changes = [
            ("target_generation", 9), ("player_generation", 0), ("scene_id", None),
            ("session_id", "other"), ("pose_tick", 9), ("trace_seq", True),
            ("observation.pose.query.target.gen", 4), ("observation.pose.query.player.raw", 9),
            ("observation.pose.query.scene_id", 13), ("observation.pose.attachment_seq", 3),
            ("observation.pose.prop_raw", 11), ("observation.pose.query.target_bone", 9),
            ("observation.pose.socket_bone", 55), ("observation.pose.query.model_hash", 55),
            ("observation.pose.query.prop_hash", 55), ("observation.arm", None),
            ("observation.rig.tick", 99), ("observation.obstacle_scan_tick", 98),
            ("observation.pose.world_from_prop.rotation", [0, 0, 0, 0]),
            ("observation.pose.world_from_prop.rotation", [0, 0, 0, 2]),
            ("observation.pose.world_from_prop.position", [0, 0, math.inf]),
            ("observation.pose.socket_world_m", [0, 0, math.nan]),
            ("observation.pose.target_world_m", [0, 0]),
            ("observation.coverage_complete", False),
        ]
        for path, value in changes:
            with self.subTest(path=path, value=value):
                report = capture()
                field = report["probe_samples"][1]
                *parts, name = path.split(".")
                for part in parts:
                    field = field[part]
                field[name] = value
                _, bad, first, next_row = list(inspect(report))
                self.assertNotEqual(bad["state"], "measured")
                self.assertIsNone(bad["observed_error_mm"])
                self.assertIsNone(bad["socket_drift_mm"])
                self.assertIsNone(first["socket_drift_mm"])
                self.assertEqual(first["socket_reference_tick"], 7)
                self.assertAlmostEqual(next_row["socket_drift_mm"], 0)

    def test_missing_tick_or_skipped_sequence_starts_another_segment(self):
        self.samples.pop(1)
        _, first, second = list(inspect(self.report))
        self.assertTrue(first["discontinuous"])
        self.assertIsNone(first["socket_drift_mm"])
        self.assertEqual(second["socket_reference_tick"], 7)
        report = capture()
        for sample in report["probe_samples"][1:]:
            sample["trace_seq"] += 1
            sample["observation"]["trace_seq"] += 1
        first = list(inspect(report))[1]
        self.assertTrue(first["discontinuous"])
        self.assertIsNone(first["socket_drift_mm"])

    def test_repeated_sample_and_wrong_plan_are_rejected(self):
        self.samples.insert(1, self.samples[0])
        second = list(inspect(self.report))[1]
        self.assertEqual(second["state"], "stale")
        self.assertTrue(second["discontinuous"])
        self.report["capture"]["plan"]["target"]["gen"] = 99
        self.assertTrue(all(r["state"] == "stale" for r in inspect(self.report)))

    @patch("inspect_capture.subprocess.run")
    def test_peak_and_selection_cannot_upgrade_the_strict_verdict(self, run):
        self.samples[1]["prop_tip_to_mouth_error_mm"] = 80.
        self.samples[3]["observation"]["pose"]["socket_world_m"][1] += 0.01
        path = Mock()
        path.read_text.return_value = json.dumps(self.report)
        for rc, passed in ((1, False), (0, False), (1, True), (0, True)):
            run.return_value = Mock(returncode=rc, stdout=json.dumps(dict(ok=passed)))
            result = replay("cli", path, tick=6)
            self.assertIn("--strict", run.call_args.args[0])
            self.assertEqual(result["ok"], rc == 0 and passed)
            self.assertEqual(result["socket_comparisons"], 3)
            self.assertEqual(result["worst_socket_drift"]["tick"], 8)
            self.assertEqual(result["worst"]["tick"], 6)
            self.assertEqual(result["selection"], [result["worst"]])


if __name__ == "__main__":
    unittest.main()
