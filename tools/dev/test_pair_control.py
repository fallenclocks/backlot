"""Check clock, role ordering and quantized joint motion in the synthetic pair."""

from pathlib import Path
from tempfile import TemporaryDirectory
import tomllib
import unittest

from scipy.spatial.transform import Rotation

import pair_control as control
from import_hkx import PARENT, readback


class PairControlTest(unittest.TestCase):
    def test_export(self):
        with TemporaryDirectory() as root:
            out = Path(root) / "pack"
            control.generate(out)
            with self.assertRaises(FileExistsError):
                control.generate(out)
            manifest = tomllib.loads((out / "manifest.toml").read_text(encoding="utf-8"))
            scene, = manifest["scenes"]
            self.assertEqual(scene["tags"], ["shared_origin"])
            self.assertEqual(scene["content_rating"], "sfw")
            node, = scene["nodes"]
            self.assertEqual(node["duration_sec"], 4)
            self.assertFalse(node["looping"])
            self.assertEqual([c["role"] for c in node["clips"]], ["initiator", "target"])
            for i, spec in enumerate(node["clips"]):
                clip = control.build_clip(spec["role"])
                self.assertEqual((clip.frame_count, clip.fps, clip.duration_ms), (121, 30, 4000))
                expected = {}
                for (name, parent), track in zip(PARENT.items(), clip.tracks, strict=True):
                    local = Rotation.from_quat(track.rotations)
                    expected[name] = local if parent is None else expected[parent] * local
                    if name != "SKEL_Head":
                        self.assertEqual(len(set(track.rotations)), 1)
                    else:
                        angles = local.as_rotvec(degrees=True)
                        self.assertEqual(abs(angles).sum(axis=1).argmax(), 30 + 60 * i)
                        self.assertAlmostEqual(angles[30 + 60 * i, 2 - 2 * i], 35 - 13 * i)
                        self.assertAlmostEqual(abs(angles[90 - 60 * i]).sum(), 0)
                blob = (out / spec["bclip_path"]).read_bytes()
                report = readback(blob, clip, expected, {})
                self.assertEqual(report["decoded_pelvis_xy_m"], [0, .375 - i])
                self.assertEqual(report["max_pelvis_delta_m"], 0)
                heading = expected["SKEL_Pelvis"][0].apply([0, -1, 0])
                self.assertAlmostEqual(heading[1], 2 * i - 1)


if __name__ == "__main__":
    unittest.main()
