"""Generated hands only. No game, browser or source files required."""

import tempfile
import unittest
from pathlib import Path

import numpy as np

import skyrim_hand_motion as motion
from skyrim_hand_preview import write_preview
from test_skyrim_hand_motion import rig


class PreviewTests(unittest.TestCase):
    def test_guard_records_original_face_ids(self):
        source = np.vstack([np.eye(3), np.eye(3) + 2])
        weighted = source.copy()
        weighted[5] = source[3] - .05 * (source[5] - source[3])
        study = {}
        faces = np.arange(6).reshape(2, 3)
        _, _, count = motion.importer.guard_hand_faces(
            source, weighted, np.tile(np.eye(3), (6, 1, 1)), faces, study)
        self.assertEqual(count, 1)
        np.testing.assert_array_equal(study["guarded"], [1])

    def test_both_sides_and_same_worst_frame(self):
        mesh = rig()
        # The third corner curls across the other two, just on the left.
        for i, point in enumerate(((.39, -.04, .91), (.39, -.02, .91), (.4, -.03, .91))):
            mesh["indices"].append(len(mesh["vertices"]))
            mesh["vertices"].append(dict(pos=point, bone_ids=[4 if i == 2 else 0, 0, 0, 0],
                                         bone_weights=[1., 0., 0., 0.]))
        rest = np.array([v["pos"] for v in mesh["vertices"]])
        study = dict(source=rest * 1.01, weighted=rest * .98, guarded=np.array([16]))
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder)
            results = motion.replay(mesh, out, study)
            evidence = dict(fit=dict(shape="<script>", hand_faces_guarded=1),
                            hand="a&b", skeleton="rig", mesh_sha256="0" * 64, sweeps=results)
            write_preview(out, mesh, study, evidence)
            page = (out / "preview.html").read_text(encoding="utf8")
            self.assertNotIn("<script>", page)
            self.assertIn("a&amp;b", page)
            left, right = page.split("<h2>Right hand</h2>")
            self.assertEqual(right.count("guarded face 16"), 3)
            self.assertNotIn("guarded face", left)
            self.assertIn("reversed face 32", left)
            self.assertNotIn("reversed face", right)
            for side, html in (("L", left), ("R", right)):
                self.assertEqual(html.count("<svg "), 6)
                for gesture in motion.GESTURES:
                    with np.load(out / f"{side}-{gesture}.npz") as snapshot:
                        self.assertIn(f'{gesture.title()} &middot; step {snapshot["step"]} ', html)
                        np.testing.assert_array_equal(snapshot["posed"], study[side][gesture]["posed"])
            write_preview(out, mesh, study, evidence)
            self.assertEqual(page, (out / "preview.html").read_text(encoding="utf8"))
            study["R"]["pinch"]["step"] += 1
            with self.assertRaisesRegex(ValueError, "snapshot mismatch"):
                write_preview(out, mesh, study, evidence)


if __name__ == "__main__":
    unittest.main()
