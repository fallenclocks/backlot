import math
import os
from pathlib import Path
import struct
import tempfile
import unittest

import rsc8_foot as foot


def fixture(normal=1., weight=.25, tag=14201, last=2):
    data = struct.pack("<4sHHII4H", b"BMES", 1, 0, 4, 6, 2, 0, 1, 0)
    for bone in (tag, 63931):
        data += struct.pack("<H2x16f", bone, *(float(i % 5 == 0) for i in range(16)))
    for x, y in ((.1, 0), (.2, 0), (.1, .1), (-.1, .1)):
        data += struct.pack("<8f4H4fIB3x", x, y, .05, 0., 0., normal, x, y,
                            0, 1, 0, 0, weight, .75, 0., 0., 0, 0)
    data += struct.pack("<6I", 0, 1, last, 1, 2, 3)
    return data + struct.pack("<Q", foot._fnv(data))


class FootTests(unittest.TestCase):
    def check_levels(self, levels):
        self.assertEqual(len(levels), 3)
        for (verts, indices, palette), cap in zip(levels, foot.CAPS):
            self.assertEqual(palette, [45454, 55120])
            self.assertTrue(0 < len(verts) <= cap[0])
            self.assertTrue(0 < len(indices) <= cap[1])
            self.assertEqual(len(indices) % 3, 0)
            self.assertEqual(set(indices), set(range(len(verts))))
            for p, n, t, uv, weights, joints in verts:
                self.assertTrue(all(lo <= x <= hi for x, (lo, hi) in zip(p, foot.BOX)))
                self.assertTrue(all(map(math.isfinite, uv)))
                self.assertAlmostEqual(math.hypot(*t[:3]), 1.)
                self.assertAlmostEqual(foot._dot(n, t[:3]), 0.)
                self.assertIn(t[3], (-1, 1))
                self.assertEqual(sum(weights), 255)
                self.assertTrue(all(isinstance(w, int) and w > 0 for w in weights))
                self.assertEqual(len(weights), len(joints))
                self.assertTrue(set(joints) <= {0, 1})
            for i in range(0, len(indices), 3):
                tri = indices[i:i+3]
                face = foot._face(verts, tri)
                self.assertGreater(math.hypot(*face), 1e-14)
                avg = tuple(map(sum, zip(*(verts[j][1] for j in tri))))
                self.assertGreater(foot._dot(face, avg), 0)

    def check_translation(self, levels, target):
        moved, delta = foot.translate_foot(levels, target)
        for got, wanted in zip(foot._anchor([v[0] for v in moved[0][0]]), target):
            self.assertAlmostEqual(got, wanted)
        for (before, ii, pp), (after, jj, qq) in zip(levels, moved):
            self.assertEqual((ii, pp, len(before)), (jj, qq, len(after)))
            for v, w in zip(before, after):
                self.assertEqual(v[1:], w[1:])
                for x, y, d in zip(v[0], w[0], delta):
                    self.assertAlmostEqual(y-x, d)

    def test_translation(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "feet.bmesh"
            path.write_bytes(fixture())
            levels = foot.foot_lods(path)
            self.check_translation(levels, (.2, -.1, -1.))
            with self.assertRaises(ValueError):
                foot.translate_foot(levels, (.2, math.nan, -1.))

    @unittest.skipUnless(os.environ.get("BACKLOT_RSC8_TEMPLATE"), "private template unavailable")
    def test_private_anchor(self):
        import zipfile
        from rsc8_drawable import LIMIT
        with zipfile.ZipFile(os.environ["BACKLOT_RSC8_TEMPLATE"]) as archive:
            with archive.open("lowertorso_fr1_003.ydd") as stream:
                target = foot.reference_anchor(stream.read(LIMIT + 1))
            with archive.open("uppertorso_fr1_000.ydd") as stream, self.assertRaises(ValueError):
                foot.reference_anchor(stream.read(LIMIT + 1))
        for got, expected in zip(target, (.159, -.029, -1.006)):
            self.assertAlmostEqual(got, expected, delta=.005)
        if os.environ.get("BACKLOT_PRIVATE_SETS"):
            root = Path(os.environ["BACKLOT_PRIVATE_SETS"])
            for name in ("UBE", "HIMBO0-TNG", "HIMBO1-TNG"):
                self.check_translation(foot.foot_lods(root / name / "feet.bmesh"), target)


    def test_only_left_triangles(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "feet.bmesh"
            path.write_bytes(fixture())
            levels = foot.foot_lods(path)
            self.check_levels(levels)
            self.assertEqual(levels[0][1], [0, 1, 2])
            for p, _, tangent, uv, weights, joints in levels[0][0]:
                self.assertEqual(uv, p[:2])
                self.assertEqual(tangent, (1., 0., 0., 1))
                self.assertEqual((weights, joints), ((64, 191), (0, 1)))

    def test_reject_invalid(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "feet.bmesh"
            for data in (fixture()[:-1], fixture() + b"x", fixture()[:-8] + bytes(8),
                         fixture(normal=math.nan), fixture(normal=.1), fixture(weight=.6),
                         fixture(tag=77), fixture(tag=63931), fixture(last=4)):
                path.write_bytes(data)
                with self.assertRaises(ValueError):
                    foot.foot_lods(path)

    @unittest.skipUnless(os.environ.get("BACKLOT_PRIVATE_SETS"), "private samples unavailable")
    def test_private_sets(self):
        root = Path(os.environ["BACKLOT_PRIVATE_SETS"])
        for name in ("UBE", "HIMBO0-TNG", "HIMBO1-TNG"):
            path = root / name / "feet.bmesh"
            levels = foot.foot_lods(path)
            self.check_levels(levels)
            self.assertEqual(levels, foot.foot_lods(path))
            expected = (4068, 22560) if name == "UBE" else (642, 3366)
            self.assertEqual(tuple(map(len, levels[0][:2])), expected)


if __name__ == "__main__":
    unittest.main()


