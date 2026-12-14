"""Synthetic offline tests for the positional motion checker."""
import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest

import numpy as np

import check_motion_set as checker
from check_motion_set import IDS, exporter


# Independent world positions. Rotation of +90 degrees around Z at the pelvis
# turns local +X into +Y. Spine2 then turns +X toward -Z around its own Y.
def fixture(folder, label, x, frames=3):
    origin = np.zeros((frames, 3))
    origin[:, 0] = x
    origin[:, 1] = np.arange(frames) / 100.0
    identity = (0, 0, 0, 1)
    local = {
        "Pelvis": (origin, (0, 0, 1, 1)),
        "Spine0": ((.1, 0, 0), identity),
        "Spine1": ((.1, 0, 0), identity),
        "Spine2": ((.1, 0, 0), (0, 1, 0, 1)),
        "Spine3": ((.1, 0, 0), identity),
        "Neck_1": ((0, 0, .1), identity),
        "Head": ((0, 0, .1), identity),
    }
    offsets = {
        "Pelvis": (0, 0, .95),
        "Spine0": (0, .1, .95),
        "Spine1": (0, .2, .95),
        "Spine3": (0, .3, .85),
        "Neck_1": (0, .4, .85),
        "Head": (0, .5, .85),
    }
    for side, d in (("L_", .1), ("R_", -.1)):
        for j, bone in enumerate(("Clavicle", "UpperArm", "Forearm", "Hand"), start=1):
            local[side + bone] = ((0, -d, 0), identity)
            offsets[side + bone] = (j * d, .3, .85)
        for j, bone in enumerate(("Thigh", "Calf", "Foot"), start=1):
            local[side + bone] = ((0, -d, -.2), identity)
            offsets[side + bone] = (j * d, 0, .95 - .2 * j)
    clip = exporter.BclipData(label, 30, frames, round((frames - 1) * 1000 / 30),
                               source_pelvis_height_mm=950)
    for bone, (xyz, rotation) in reversed(local.items()):
        values = np.broadcast_to(xyz, (frames, 3)).tolist()
        clip.tracks.append(exporter.BclipBoneTrack(IDS["SKEL_" + bone], values, [rotation] * frames))
    centers = {str(IDS["SKEL_" + key]): origin + offset for key, offset in offsets.items()}
    entry = dict(name=label, clip=label + ".bclip", centers=label + ".npz")
    exporter.write_bclip(clip, folder / entry["clip"])
    np.savez(folder / entry["centers"], **centers)
    return entry, clip, centers


class MotionSetTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name)
        self.manifest = self.folder / "suite.json"
        self.a, self.clip, self.centers = fixture(self.folder, "lead", .4)
        self.b, _, _ = fixture(self.folder, "partner", -.5)
        self.take = dict(name="turn", roles=[self.a, self.b], fps=30, frames=3)
        self.doc = dict(takes=[self.take])

    def run_suite(self, expected, *args):
        self.manifest.write_text(json.dumps(self.doc), encoding="utf-8")
        output = self.folder / "report.json"
        with contextlib.redirect_stdout(io.StringIO()) as stream:
            status = checker.main([str(self.manifest), "--out", str(output), *args])
        result = json.loads(stream.getvalue())
        self.assertEqual(result, json.loads(output.read_bytes()))
        self.assertEqual(status, expected, result)
        self.assertIs(result["passed"], expected == 0)
        return result

    def test_multiple_takes_and_all_pairs(self):
        third, _, _ = fixture(self.folder, "third", .9)
        self.doc["takes"].append(dict(self.take, name="trio", roles=[self.a, self.b, third]))
        result = self.run_suite(0)
        self.assertEqual(result["coverage"], dict(takes=2, passed_takes=2, ticks=6, roles=5,
                         role_ticks=15, joint_samples=300, relative_samples=4800))
        self.assertLess(result["worst_joint"]["error_mm"], 1e-8)

    def test_identical_authored_motion_at_distinct_paths(self):
        exporter.write_bclip(self.clip, self.folder / self.b["clip"])
        np.savez(self.folder / self.b["centers"], **self.centers)
        result = self.run_suite(0)
        self.assertEqual(len(set(result["takes"][0]["clip_ids"].values())), 1)
        self.b["centers"] = self.a["centers"]
        self.assertIn("duplicate", self.run_suite(2)["error"])

    def test_measured_spine2_in_one_role(self):
        self.centers["24817"] = self.centers["11816"] + (0, .3, 0)
        np.savez(self.folder / self.a["centers"], **self.centers)
        coverage = self.run_suite(0)["coverage"]
        self.assertEqual(coverage["joint_samples"], 41 * 3)
        self.assertEqual(coverage["relative_samples"], 21 * 20 * 3)
        self.centers["24817"][2, 1] += .01
        np.savez(self.folder / self.a["centers"], **self.centers)
        self.assertEqual(self.run_suite(1)["worst_joint"]["bones"], ["SKEL_Spine2"])

    def test_absolute_pelvis_is_not_a_relative_reference(self):
        pelvis = next(t for t in self.clip.tracks if t.bone_id == IDS["SKEL_Pelvis"])
        for z in (.45, -1.2):
            pelvis.translations[1][2] = z
            exporter.write_bclip(self.clip, self.folder / self.a["clip"])
            self.assertIn("relative playback", self.run_suite(2)["error"])

    def test_swapped_roles(self):
        self.a["clip"], self.b["clip"] = self.b["clip"], self.a["clip"]
        result = self.run_suite(1)
        self.assertAlmostEqual(result["worst_joint"]["error_mm"], 900)
        self.assertAlmostEqual(result["worst_relative"]["error_mm"], 1800)

    def test_relative_only_failure_at_last_tick_of_last_pair(self):
        roles = []
        for index, (bone, shift) in enumerate((("Pelvis", 0), ("L_Hand", -.002), ("Head", .002))):
            entry, _, centers = fixture(self.folder, str(index), index, frames=257)
            centers[str(IDS["SKEL_" + bone])][-1, 1] += shift
            np.savez(self.folder / entry["centers"], **centers)
            roles.append(entry)
        self.take.update(frames=257, roles=roles)
        result = self.run_suite(1, "--relative-mm", "3")
        self.assertLess(result["worst_joint"]["error_mm"], 3)
        worst = result["worst_relative"]
        self.assertEqual(worst["tick"], 256)
        self.assertEqual(worst["roles"], ["1", "2"])
        self.assertEqual(worst["bones"], ["SKEL_L_Hand", "SKEL_Head"])
        self.assertAlmostEqual(worst["error_mm"], 4)

    def test_uses_decoded_half_millimeters(self):
        hand = next(t for t in self.clip.tracks if t.bone_id == IDS["SKEL_R_Hand"])
        hand.translations[1][0] += .0033
        exporter.write_bclip(self.clip, self.folder / self.a["clip"])
        result = self.run_suite(1)
        self.assertAlmostEqual(result["worst_joint"]["error_mm"], 3.5)
        self.assertEqual(result["worst_joint"]["tick"], 1)
        self.assertEqual(result["worst_joint"]["bones"], ["SKEL_R_Hand"])

    def test_incompatible_clock(self):
        for attr, value in (("fps", 60), ("duration_ms", 66)):
            with self.subTest(attr=attr):
                original = getattr(self.clip, attr)
                setattr(self.clip, attr, value)
                exporter.write_bclip(self.clip, self.folder / self.a["clip"])
                self.assertIn("duration_ms", self.run_suite(2)["error"])
                setattr(self.clip, attr, original)
        self.take.update(frames=2)
        self.run_suite(2)

    def test_checksum_and_bad_descriptors(self):
        path = self.folder / self.a["clip"]
        data = bytearray(path.read_bytes())
        data[-1] ^= 1
        path.write_bytes(data)
        self.assertIn("checksum", self.run_suite(2)["error"])
        self.clip.tracks[0].translations = None
        exporter.write_bclip(self.clip, path)
        self.assertIn("translation", self.run_suite(2)["error"])
        self.clip.tracks[0] = self.clip.tracks[1]
        exporter.write_bclip(self.clip, path)
        self.assertIn("distinct", self.run_suite(2)["error"])

    def test_missing_or_invalid_centers(self):
        path = self.folder / self.a["centers"]
        path.unlink()
        self.run_suite(2)
        for bad in (np.zeros((2, 3)), np.full((3, 3), np.nan), np.full((3, 3), np.inf)):
            self.centers["11816"] = bad
            np.savez(path, **self.centers)
            self.assertIn("SKEL_Pelvis", self.run_suite(2)["error"])
        del self.centers["11816"]
        np.savez(path, **self.centers)
        self.run_suite(2)

    def test_no_vacuous_or_anonymous_pass(self):
        for takes in ([], [self.take, self.take], [dict(self.take, name=" ")]):
            self.doc["takes"] = takes
            self.run_suite(2)
        for roles in ([self.a], [self.a, self.a], [self.a, dict(self.b, name="")],
                      [self.a, dict(self.b, clip=self.a["clip"])]):
            self.doc["takes"] = [dict(self.take, roles=roles)]
            self.run_suite(2)
        self.doc["takes"] = [self.take]
        self.clip.clip_name = ""
        exporter.write_bclip(self.clip, self.folder / self.a["clip"])
        self.assertIn("anonymous", self.run_suite(2)["error"])

    def test_bad_tolerance_and_duplicate_json_key(self):
        for threshold in ("nan", "inf", "-1"):
            self.run_suite(2, "--joint-mm", threshold)
        self.manifest.write_text('{"takes":[],"takes":[]}', encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "duplicate JSON"):
            checker.check_set(self.manifest)


if __name__ == "__main__":
    unittest.main()
