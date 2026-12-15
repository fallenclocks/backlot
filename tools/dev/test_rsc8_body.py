import os
from pathlib import Path
import tempfile
import unittest

import rsc8_body as body


class BodyTests(unittest.TestCase):
    def test_skin(self):
        self.assertEqual(body.skin([11, 12], (0, 1, 0, 0), (.25, .5, .25, 0)), ((11, 128), (12, 127)))
        with self.assertRaises(ValueError):
            body.skin([11], (0, 0, 0, 0), (0, 0, 0, 0))

    def test_split(self):
        pts = {i: ((0, 0, z), (), (), 0) for i, z in enumerate((.04, .04, .04, .2, -.2))}
        halves, seam = body.split(pts, [(0, 1, 3), (1, 2, 3), (0, 1, 4), (1, 2, 4)])
        self.assertEqual(seam, {0, 1, 2})
        self.assertEqual([len(h) for h in halves], [2, 2])

    @unittest.skipUnless(os.getenv("BACKLOT_PRIVATE_SETS") and os.getenv("BACKLOT_RSC8_TEMPLATE"),
                         "private inputs unavailable")
    def test_private(self):
        for label in ("HIMBO0-TNG", "HIMBO1-TNG", "UBE"):
            with self.subTest(label=label), tempfile.TemporaryDirectory() as tmp:
                root = Path(os.environ["BACKLOT_PRIVATE_SETS"]) / label
                report = body.build(Path(os.environ["BACKLOT_RSC8_TEMPLATE"]), root, Path(tmp))
                self.assertFalse(report["registered"])
                errors = report["geometry"]["endpoint_error_mm"]
                self.assertEqual(len(errors), 6)
                self.assertLess(max(errors.values()), 5.)
                self.assertEqual(len(report["resources"]), 4)
                self.assertGreaterEqual(min(report["geometry"]["seam_vertices"]), 3)
                for filename, record in report["resources"].items():
                    output = next(Path(tmp).glob("*/"+filename))
                    self.assertEqual(body.sha(output.read_bytes()), record["sha256"])
                    if filename.endswith(".ydd"):
                        for lod in record["details"]["lods"]:
                            self.assertEqual(lod["diffuse"], filename[:-4]+"_ab")
                            self.assertTrue(set(lod["palette"]) <= set(body.BONES.values()))


if __name__ == "__main__":
    unittest.main()
