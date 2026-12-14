"""Generated hand rigs only. No Skyrim installation or archives required."""

import tempfile
import unittest
from pathlib import Path

import numpy as np

import skyrim_hand_motion as motion


def rig():
    """Mirrored hands with a rigid triangle on every joint."""
    kit = motion.importer.kit
    bones, vertices = [], []
    for side, sign in (("L", 1), ("R", -1)):
        def add(name, xyz):
            pivot = np.array(xyz) * [sign, 1, 1]
            slot = len(bones)
            bone = kit.RAGE9_BIPED_V1_EXTENDED_BONE_IDS[f"SKEL_{side}_{name}"]
            bones.append((bone, kit._translation_inv_bind_col_major(pivot)))
            for delta in ((0, 0, 0), (0, .002, 0), (0, 0, .002)):
                vertices.append(dict(pos=pivot + delta, bone_ids=[slot, 0, 0, 0],
                                     bone_weights=[1., 0., 0., 0.]))

        add("Hand", (.4, 0., 1.))
        for joint in range(3):
            add(f"Finger0{joint}", (.39, -.04 - .015 * joint, .98 - .02 * joint))
        for digit in range(1, 5):
            for joint in range(3):
                add(f"Finger{digit}{joint}", (.4, (digit - 2.5) * .02, .93 - .02 * joint))
    return dict(bones=bones, vertices=vertices, indices=list(range(len(vertices))))


class MotionTests(unittest.TestCase):
    def test_reversal_in_rotated_frame(self):
        rest = np.eye(3)
        faces = np.array([[0, 1, 2]])
        turn = motion.rotation([0, 1, 0], np.pi)
        linear = np.tile(turn, (3, 1, 1))
        posed = rest @ turn.T + [5, 3, 2]
        for order, expected in (([0, 1, 2], 1), ([0, 2, 1], -1), ([0, 1, 1], 0)):
            ratio = motion.signed_ratios(rest, posed[order], linear, faces)
            self.assertAlmostEqual(ratio[0], expected)
        with self.assertRaisesRegex(ValueError, "undefined reference"):
            motion.signed_ratios(rest, posed, linear * 0, faces)

    def test_replay_both_hands(self):
        mesh = rig()
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder)
            results = motion.replay(mesh, out)
            self.assertEqual(set(results), {f"{s}-{g}" for s in "LR" for g in ("palm", "fist", "pinch")})
            for name, sweep in results.items():
                self.assertEqual(len(sweep["frames"]), 11)
                self.assertEqual(sweep["face_count"], 16)
                for frame in sweep["frames"]:
                    self.assertEqual((frame["reversed"], frame["zero"]), (0, 0))
                    self.assertAlmostEqual(frame["min_ratio"], 1.)
                with np.load(out / f"{name}.npz") as snap:
                    self.assertEqual(int(snap["step"]), sweep["worst"]["step"])
                    np.testing.assert_array_equal(snap["faces"].ravel(), mesh["indices"])
            for side in "LR":
                frames = results[f"{side}-pinch"]["frames"]
                self.assertLess(frames[-1]["tip_proxy_gap_mm"], frames[0]["tip_proxy_gap_mm"])

    def test_fold_saved_with_original_id(self):
        mesh = rig()
        # An extra left triangle straddles the fixed palm and the index
        # knuckle. Curling its third corner takes it across the opposite edge.
        for i, point in enumerate(((.39, -.04, .91), (.39, -.02, .91), (.4, -.03, .91))):
            mesh["indices"].append(len(mesh["vertices"]))
            mesh["vertices"].append(dict(pos=point, bone_ids=[4 if i == 2 else 0, 0, 0, 0],
                                         bone_weights=[1., 0., 0., 0.]))
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder)
            results = motion.replay(mesh, out)
            left = results["L-fist"]
            self.assertEqual(left["frames"][0]["reversed"], 0)
            self.assertEqual(left["worst"]["reversed"], 1)
            self.assertEqual(results["R-fist"]["worst"]["reversed"], 0)
            with np.load(out / "L-fist.npz") as snap:
                np.testing.assert_array_equal(snap["reversed_ids"], [32])
                self.assertLess(snap["posed"][-1, 0], .39)

    def test_missing_joint_rejected(self):
        mesh = rig()
        forearm = motion.importer.kit.RAGE9_BIPED_V1_EXTENDED_BONE_IDS["SKEL_R_Forearm"]
        mesh["bones"][-1] = (forearm, mesh["bones"][-1][1])
        with tempfile.TemporaryDirectory() as folder, self.assertRaisesRegex(ValueError, "missing R"):
            motion.replay(mesh, Path(folder))


if __name__ == "__main__":
    unittest.main()
