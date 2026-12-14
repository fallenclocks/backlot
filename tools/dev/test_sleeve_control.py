import hashlib
import json
import math
from pathlib import Path
import struct
import tempfile
import unittest

import sleeve_control as control


class SleeveControl(unittest.TestCase):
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
