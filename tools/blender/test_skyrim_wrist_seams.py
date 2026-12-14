"""Synthetic split rings and palette weights for the offline seam diagnostic."""

import unittest
from unittest.mock import patch

import numpy as np

import skyrim_wrist_seams as seam


def source(ankles=False, *, part=False):
    # Two open square bases with split UVs on the first vertex of each.
    joints = ("Calf", "Clf") if ankles else ("ForearmTwist1", "Lt1")
    binds = {f"NPC {side} {joints[0]} [{side}{joints[1]}]": np.eye(4) for side in "LR"}
    points = np.array([[1., 0, 0], [2., 0, 0], [2., 1, 0], [1., 1, 0], [1., 0, 0], [1.5, .5, 1]])
    faces = np.array([[0, 1, 5], [1, 2, 5], [2, 3, 5], [3, 4, 5]])
    weights = np.zeros((12, 4))
    weights[:, 0] = 1.
    slots = np.zeros((12, 4), dtype=int)
    slots[6:, 0] = 1
    for side, apex in (("L", 5), ("R", 11)):
        names = [seam.importer.PELVIS]
        if part:
            names = ([f"NPC {side} Foot [{side}ft ]"] if ankles else
                     [f"NPC {side} Hand [{side}Hnd]", f"NPC {side} Finger10 [{side}F10]",
                      f"NPC {side} Finger40 [{side}F40]"])
        for j, name in enumerate(names):
            binds[name] = np.eye(4)
            weights[apex, j] = 1. / len(names)
            slots[apex, j] = list(binds).index(name)
    geo = (np.vstack((points, -points)), None, None, weights, slots, np.vstack((faces, faces + 6)))
    return "shape", np.eye(4), binds, geo


def match(a, b, **options):
    with patch.object(seam, "Nif") as nif:
        nif.return_value.mesh.side_effect = [a, b]
        return seam.match_boundaries(b"a", b"b", .01, **options)


def mesh(hand_weight, offset=0.):
    kit = seam.importer.kit
    bones = []
    for name, pivot in (("Forearm", (-1, 0, 0)), ("Hand", (0, 0, 0)),
                        ("Finger10", (1, -1, 0)), ("Finger40", (1, 1, 0))):
        bone = kit.RAGE9_BIPED_V1_EXTENDED_BONE_IDS["SKEL_L_" + name]
        bones.append((bone, kit._translation_inv_bind_col_major(pivot)))
    v = dict(pos=(.01 + offset, 0, 0), bone_ids=[0, 1, 0, 0],
             bone_weights=[1 - hand_weight, hand_weight, 0, 0])
    return dict(bones=bones, vertices=[v])


class WristSeamTests(unittest.TestCase):
    def test_uv_duplicates_and_original_indices(self):
        a, b = source(), source(part=True)
        # Change vertex order and winding while keeping all triangles.
        b[-1][0][:] = b[-1][0][::-1]
        b[-1][3][:] = b[-1][3][::-1]
        b[-1][4][:] = b[-1][4][::-1]
        b[-1][5][:] = 11 - b[-1][5][:, ::-1]
        pairs = match(a, b)
        for side, start in (("L", 0), ("R", 6)):
            expected = {(start + i, 11 - start - j) for i in (0, 4) for j in (0, 4)}
            expected.update((start + i, 11 - start - i) for i in (1, 2, 3))
            self.assertEqual(set(pairs[side]), expected)
            self.assertEqual(len(pairs[side]), 7)

    def test_ankles_and_missing_side(self):
        a, b = source(True), source(True, part=True)
        self.assertEqual(len(match(a, b, joints=("Calf", "Foot"))["L"]), 7)
        with self.assertRaisesRegex(ValueError, "missing L Hand"):
            match(a, b)
        b = source(part=True)
        b[-1][4][6:11] = 0
        with self.assertRaisesRegex(ValueError, "expected one closed"):
            match(source(), b)

    def test_missing_and_ambiguous_matches(self):
        a, b = source(), source(part=True)
        b[-1][0][7, 0] += .05
        with self.assertRaisesRegex(ValueError, "R Hand boundary body: 1 unmatched"):
            match(a, b)
        b = source(part=True)
        for part in (a, b):
            part[-1][0][1, 0] = 1.01
        with self.assertRaisesRegex(ValueError, "2 ambiguous"):
            match(a, b)

    def test_incompatible_connectivity(self):
        a, b = source(), source(part=True)
        b[-1][0][[1, 2]] = b[-1][0][[2, 1]]
        with self.assertRaisesRegex(ValueError, "edge mismatch"):
            match(a, b)

    def test_wrong_shape_roles(self):
        with self.assertRaisesRegex(ValueError, "weighted pelvis"):
            match(source(part=True), source(part=True))
        with self.assertRaisesRegex(ValueError, "pelvis"):
            match(source(), source())
        hands = source(part=True)
        hands[-1][3][11, 2] = 0.
        with self.assertRaisesRegex(ValueError, "R_Finger40"):
            match(source(), hands)

    def test_retained_faces_drive_matching_and_replay(self):
        a, b = source(), source(part=True)
        # The first face has zero area. Its omission exposes the apex as
        # a new boundary vertex on one mesh.
        a[-1][0][5] = b[-1][0][5] = (1.5, 0., 0.)
        self.assertEqual(len(match(a, b)["L"]), 7)
        retained = a[-1][5][1:].ravel()
        with self.assertRaisesRegex(ValueError, "mixed influences"):
            match(a, b, body_faces=retained)
        with self.assertRaisesRegex(ValueError, "mixed influences"):
            match(a, b, part_faces=b[-1][5][1:])
        with patch.object(seam, "Nif") as nif, patch.object(seam.importer, "convert") as convert, \
                patch.object(seam.importer.kit, "decode_bmesh_bytes") as decode:
            nif.return_value.mesh.side_effect = [a, b]
            convert.return_value = (b"mesh", {"meters_per_unit": .01})
            decode.side_effect = [{"indices": retained}, {"indices": b[-1][5].ravel()}]
            with self.assertRaisesRegex(ValueError, "mixed influences"):
                seam.analyze(b"body", b"hands", b"rig", drop_degenerate=True)

    def test_motion_and_fit_openings_are_separate(self):
        rest = np.array([[.01, 0, 0]])
        source_points = rest, rest
        result = seam._measure("L", [(0, 0)], source_points, mesh(0.), mesh(.5))
        self.assertEqual(result["motion_openings"], 1)
        self.assertEqual(result["fit_openings"], 0)
        self.assertAlmostEqual(result["worst"]["worst_mm"], 10 * np.sin(np.pi / 8))
        self.assertEqual(result["worst"]["motion"], "bend")
        self.assertEqual(len(result["frames"]), 13)
        for frame in result["frames"]:
            if frame["motion"] == "twist":
                self.assertAlmostEqual(frame["worst_mm"], 0.)
        fit = seam._measure("L", [(0, 0)], source_points, mesh(0.), mesh(0., .001))
        self.assertEqual(fit["fit_openings"], 1)
        self.assertEqual(fit["motion_openings"], 0)
        self.assertAlmostEqual(fit["worst"]["worst_mm"], 1.)

    def test_duplicate_opens_in_twist_only(self):
        a, b = mesh(0.), mesh(0.)
        a["vertices"][0]["pos"] = b["vertices"][0]["pos"] = (0., .01, 0.)
        b["vertices"].append(dict(b["vertices"][0], bone_weights=[0., 1., 0., 0.]))
        rest = np.array([[0., .01, 0.]])
        result = seam._measure("L", [(0, 0), (0, 1)], (rest, rest.repeat(2, 0)), a, b)
        self.assertEqual(result["openings_from_source"], 1)
        self.assertEqual(result["worst"]["hand"], 1)
        self.assertEqual(result["worst"]["motion"], "twist")
        self.assertAlmostEqual(result["worst"]["worst_mm"], 20 * np.sin(np.pi / 8))


if __name__ == "__main__":
    unittest.main()
