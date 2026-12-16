import hashlib
import json
import math
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch

import rsc8_pair as pair
import sleeve_control as control
import rsc8_sleeve as drawable


class SleeveControl(unittest.TestCase):
    def test_explicit_mapping(self):
        origin = (0, 0, 0)
        basis = ((1, 0, 0), (0, 1, 0), (0, 0, 1))
        args = control.sleeve(), origin, origin, basis
        vertices, _, palette = drawable.convert_bmesh(*args, bone_map={45509: 91, 61163: 17})
        self.assertEqual(palette, [17, 91])
        self.assertEqual(vertices[0][5], (1,))
        self.assertEqual(vertices[-1][5], (0,))
        with self.assertRaisesRegex(ValueError, "palette"):
            drawable.convert_bmesh(*args, bone_map={45509: 91})

    def test_checker_requires_every_template_palette(self):
        lods = [drawable.sleeve()] * 3
        report = {"lods": [{"palette": [53675, 37873, 1]} for _ in lods]}
        self.assertTrue(drawable.supports_sleeve(report, lods))
        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.object(pair, "select_drawable", return_value=(b"source", None, "hash")),
            patch.object(pair.drawable, "inspect_ydd", return_value=report),
            patch.object(drawable, "build") as writer,
        ):
            for record in report["lods"]:
                with patch.dict(record, palette=[37873, 0xc452, 0x2b6e]):
                    with self.assertRaisesRegex(ValueError, "every template LOD palette"):
                        pair.build(Path("template.zip"), Path(tmp), "bl_test")
            writer.assert_not_called()
            self.assertFalse(any(Path(tmp).iterdir()))

    def test_encoded_control(self):
        mesh = control.kit.decode_bmesh_bytes(control.sleeve())
        lod = drawable.sleeve()
        streams, triangles, bounds = drawable.encode_lod(*lod)
        n = len(streams) // 60
        self.assertEqual((n, len(triangles) // 2), (119, 576))
        self.assertEqual(list(struct.unpack("<576H", triangles)), mesh["indices"])
        self.assertEqual(lod[2], [37873, 53675])
        points = list(struct.iter_unpack("<3f", streams[:12*n]))
        for k, coords in enumerate(zip(*points)):
            self.assertEqual((bounds[k], bounds[k+4]), (min(coords), max(coords)))
        axis = (1/math.sqrt(3), -1/math.sqrt(3), -1/math.sqrt(3))
        across = (1/math.sqrt(2), 1/math.sqrt(2), 0)
        up = (1/math.sqrt(6), -1/math.sqrt(6), 2/math.sqrt(6))
        wrist = [x + .118*a for x, a in zip((.366, -.005, .188), axis)]

        def project(p, direction):
            return sum((x-y)*d for x, y, d in zip(p, wrist, direction))

        def radius(start):
            return (project(points[start], across) - project(points[start+8], across)) / 2

        for p, v in zip(points, mesh["vertices"]):
            local = [project(p, d)+x for d, x in zip((axis, across, up), (.68, -.02, 1.4))]
            self.assertLess(math.dist(local, v["pos"]), 1e-6)
        self.assertAlmostEqual(project(points[-13], up), .114, delta=1e-6)
        self.assertAlmostEqual(project(points[-5], up), -.078, delta=1e-6)
        for start in (-34, -17):
            self.assertAlmostEqual(radius(start), .078, delta=1e-6)
            self.assertAlmostEqual(radius(start) - radius(-51), .025, delta=1e-6)
        for vertex, source in zip(lod[0], mesh["vertices"]):
            self.assertEqual(vertex[3], source["uv"])
            for joint, weight in enumerate(source["bone_weights"][:2]):
                actual = dict(zip(vertex[5], vertex[4])).get(joint, 0)
                self.assertLessEqual(abs(actual - weight*255), .5)

    def test_skin(self):
        mesh = control.kit.decode_bmesh_bytes(control.sleeve())
        self.assertEqual([b[0] for b in mesh["bones"]], [45509, 61163])
        self.assertEqual(mesh["index_count"], 576)
        vertices = mesh["vertices"]
        for v in vertices:
            self.assertGreater(v["pos"][0], 0)
            self.assertTrue(all(0 <= w <= 1 for w in v["bone_weights"]))
            self.assertAlmostEqual(sum(v["bone_weights"]), 1)
            self.assertEqual(v["material_id"], 0)
        cuff = vertices[-17:]
        self.assertAlmostEqual(max(v["pos"][2] for v in cuff) - 1.4, .114, places=6)
        self.assertAlmostEqual(1.4 - min(v["pos"][2] for v in cuff), .078, places=6)

        def bent(v):
            # Rotate forearm +90 degrees around world Y in the elbow frame.
            result = [0.] * 3
            for index, w in zip(v["bone_ids"], v["bone_weights"]):
                translation = mesh["bones"][index][1][12:15]
                x, y, z = (p + d for p, d in zip(v["pos"], translation))
                local = (z, y, -x) if index else (x, y, z)
                for axis in range(3):
                    result[axis] += w * (local[axis] - translation[axis])
            return result

        for v, expected in [(vertices[0], (.18, .074, 1.47)),
                            (vertices[2*17+4], (.473, 0, 1.463)),
                            (cuff[4], (.524, -.02, 1.19))]:
            self.assertLess(math.dist(bent(v), expected), 1e-6)

    def test_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "new"
            control.build(root)
            with self.assertRaises(FileExistsError):
                control.build(root)
            info = json.loads((root / "control.json").read_bytes())
            self.assertEqual((info["id"], info["version"]), ("backlot.left-sleeve", 1))
            for name in (info["mesh"], info["diffuse"]):
                data = (root / name).read_bytes()
                self.assertEqual(info["sha256"][name], hashlib.sha256(data).hexdigest())
            raw = (root / info["diffuse"]).read_bytes()
            self.assertEqual((raw[:4], raw[84:88], len(raw)), (b"DDS ", b"DXT1", 640))
            for i, (color, _, selectors) in enumerate(struct.iter_unpack("<HHI", raw[128:])):
                self.assertEqual(selectors, 0)
                self.assertEqual(color, (0xF800, 0x07FF)[(i // 8 + i % 8) % 2])


if __name__ == "__main__":
    unittest.main()
