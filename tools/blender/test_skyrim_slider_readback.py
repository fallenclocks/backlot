"""Compare every mapped source delta with the production Rust .bmesh decoder."""

import json
from pathlib import Path
import struct
import subprocess
import unittest

from test_import_skyrim_body import imp, kit, nif, pack, sized


def readback(raw):
    command = ["cargo", "run", "--quiet", "-p", "backlot-stage", "--example", "read_bmesh_morphs"]
    return json.loads(subprocess.check_output(command, cwd=Path(__file__).resolve().parents[2], input=raw))


def f32(vector):
    return struct.unpack("<3f", pack("3f", *vector))


class TestSliderReadback(unittest.TestCase):
    def test_all_offsets(self):
        # Two channels, out-of-order sparse indices and a shared vertex. Source units are
        # 100 per metre. The test basis negates X and Y and preserves Z.
        records = {"A": [(2, 1, 2, 3), (0, -4, 0, 6)], "B": [(1, 0, -2, 3), (2, 4, 5, -6)]}
        tri = b"PIRT" + pack("H", 1) + sized(b"Body", "B") + pack("H", len(records))
        osd = b"\0DSO" + pack("II", 1, len(records))
        expected = []
        for key, rows in records.items():
            tri += sized(key.encode(), "B") + pack("fH", .25, len(rows))
            osd += sized(("Body" + key).encode(), "B") + pack("H", len(rows))
            deltas = []
            for i, x, y, z in rows:
                tri += pack("H3h", i, 4*x, 4*y, 4*z)
                osd += pack("H3f", i, x, y, z)
                deltas.append((i, f32((-x/100, -y/100, z/100)), (0., 0., 0.)))
            expected.append((kit.MORPH_CHANNELS[len(expected)], deltas))
        for prefix, opts in [("", dict(tri=tri + pack("H", 0))), ("Body", dict(osd=osd))]:
            with self.subTest(prefix=prefix):
                mapping = dict(zip((prefix + k for k in records), kit.MORPH_CHANNELS))
                raw, report = imp.convert(nif(), morph_map=mapping, **opts)
                self.assertEqual(sum(report["mapped_deltas"].values()), 4)
                actual = [(m["name"], [(d["vert_idx"], f32(d["dpos"]), f32(d["dnorm"]))
                                       for d in m["deltas"]]) for m in readback(raw)]
                self.assertEqual(actual, expected)


if __name__ == "__main__":
    unittest.main()
