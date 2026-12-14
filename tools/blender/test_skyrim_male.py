"""Synthetic SSE helper, vertex layout and split-edge regression tests."""

import unittest

import numpy as np

import import_skyrim_body as importer
import skyrim_wrist_seams as seams
from skyrim_nif import Reader, read_partitions
from test_import_skyrim_body import nif, pack, partition
from test_skyrim_wrist_seams import match, source


class MaleImportTests(unittest.TestCase):
    def test_pelvic_projection_is_explicit_and_preserves_weight(self):
        for helper in ("NPC GenitalsBase [GenBase]", "NPC Genitals01 [Gen01]"):
            data = nif(thigh=helper.encode())
            with self.assertRaisesRegex(ValueError, "--collapse"):
                importer.convert(data)
            raw, report = importer.convert(data, collapse=True)
            self.assertEqual(report["collapsed_bones"], {helper: "SKEL_Pelvis"})
            self.assertEqual(report["mean_collapsed_weight"], .75)
            self.assertEqual(report["palette"], ["SKEL_Pelvis"])
            for vertex in importer.kit.decode_bmesh_bytes(raw)["vertices"]:
                self.assertEqual(list(vertex["bone_weights"]), [1., 0., 0., 0.])
        with self.assertRaisesRegex(ValueError, "unmapped weighted bones"):
            importer.convert(nif(thigh=b"NPC Genitals02 [Gen02]"), collapse=True)

    def test_color_without_normals(self):
        compact = partition(2, 1, -10, True, (.25, .75, 0, 0))
        desc = 0x6300065000409
        vertices = b"".join(compact[i:i+20] + b"\xff\x00\xff\xff" + compact[i+20:i+32]
                            for i in range(20, 116, 32))
        tail = compact[116:].replace(pack("Q", 0x4300050000408), pack("Q", desc))
        data = pack("IIIQ", 1, len(vertices), 36, desc) + vertices + tail
        _, uv, normals, weights, ids, _ = read_partitions(Reader(data), desc, 2)
        self.assertIsNone(normals)
        np.testing.assert_array_equal(uv[0], [.25, .5])
        np.testing.assert_array_equal(weights[0], [.25, .75, 0., 0.])
        np.testing.assert_array_equal(ids[0], [0, 1, 0, 0])
        with self.assertRaisesRegex(ValueError, "unsupported skin vertex layout"):
            read_partitions(Reader(data), desc + 1, 2)

    def test_rounded_split_keeps_all_copies_and_checks_every_gap(self):
        a, b = source(), source(part=True)
        a[-1][0][4, 0] -= .00005  # 0.0005 mm at fixture scale
        self.assertEqual(len(match(a, b)["L"]), 7)
        b[-1][0][[0, 4], 0] += .02498
        with self.assertRaisesRegex(ValueError, "split copy outside"):
            match(a, b)
        a[-1][0][4, 0] -= .001
        with self.assertRaisesRegex(ValueError, "mixed influences|count mismatch"):
            match(a, source(part=True))

    def test_nonrepresentative_split_cannot_match_competing_group(self):
        for index in (0, 1):
            with self.subTest(split=index):
                a, b = source(), source(part=True)
                (a, b)[index][-1][0][4, 0] += .00005
                # Representatives are 0.25025 mm apart. One rounded copy
                # also matches the next position at 0.24975 mm.
                a[-1][0][1, 0] = b[-1][0][1, 0] = 1.025025
                with self.assertRaisesRegex(ValueError, "ambiguous"):
                    match(a, b)

    def test_interior_slit_requires_matching_skin_uv_and_winding(self):
        # Two opposing copies of a two-edge path, with a common apex behind it.
        points = np.array([[0., 0, 0], [1., 0, 0], [2., 0, 0], [1., .000011, 0], [1., 0, 1]])
        faces = np.array([[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]])
        uv = np.zeros((5, 2))
        weights = np.tile([1., 0., 0., 0.], (5, 1))
        slots = np.zeros((5, 4), dtype=int)

        def edges():
            return seams._boundary_groups(points, uv, weights, slots, faces)[1]

        self.assertFalse(edges())
        uv[1, 0] = 1.
        self.assertTrue(edges())
        uv[1, 0] = 0.
        slots[1, 0] = 1
        self.assertTrue(edges())
        slots[1, 0] = 0
        faces[2:] = faces[2:, ::-1]
        self.assertTrue(edges())


if __name__ == "__main__":
    unittest.main()
