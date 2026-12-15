"""Synthetic safety checks and opt-in local resource round trips."""
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import rsc8_pair as pair


class PairTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name)
        self.template = self.folder / "source.zip"

    def test_name_and_existing_folder_refused_before_read(self):
        for name in ("stock", "bl_../x", "bl_Name", "bl_" + "a"*14):
            with self.assertRaises(ValueError):
                pair.build(self.template, self.folder, name)
        (self.folder/"bl_taken").mkdir()
        with self.assertRaises(ValueError):
            pair.build(self.template, self.folder, "bl_taken")

    def test_bounded_unambiguous_template(self):
        for members in (["a.ydd", "A.YDD"], ["../bad.ydd"], ["a.ydd", "b.ydd"],
                        [f"{i}.ydd" for i in range(65)]):
            with zipfile.ZipFile(self.template, "w") as archive:
                for name in members:
                    archive.writestr(name, bytes(64))
            with patch.object(pair.drawable, "inspect_ydd", return_value={"lods": [{"vertices": 4556}]}):
                with self.assertRaises(ValueError):
                    pair.select_drawable(self.template)

    def test_foot_requires_exactly_one_lower_reference(self):
        for count in (0, 1, 2):
            with zipfile.ZipFile(self.template, "w") as archive:
                archive.writestr("upper.ydd", b"u"*64)
                for i in range(count):
                    archive.writestr(f"lower{i}.ydd", b"l"*64)
            def inspect(raw):
                return {"lods": [{"vertices": 4556 if raw[0] == ord("u") else 2260}]}
            with patch.object(pair.drawable, "inspect_ydd", side_effect=inspect):
                if count == 1:
                    self.assertEqual(pair.select_drawable(self.template, True)[1], b"l"*64)
                else:
                    with self.assertRaisesRegex(ValueError, "2260-vertex"):
                        pair.select_drawable(self.template, True)

    def test_no_fallback_on_mismatched_lod_or_texture(self):
        name, diffuse = "bl_test", "bl_test_ab"
        lods = [([1]*4, [0]*6, [1])] * 3
        model = dict(key=pair.joaat(name), name=name+".#dd", shaders=[diffuse]*2,
                     lods=[dict(vertices=4, indices=6, diffuse=diffuse) for _ in lods])
        image = dict(name=diffuse, joaat=f"{pair.joaat(diffuse):08x}")
        pair.verify_pair(name, lods, model, image)
        for record, key in ((model, "key"), (image, "name"), (image, "joaat"),
                            (model["lods"][1], "diffuse"), (model["lods"][2], "vertices"),
                            (model["lods"][0], "indices")):
            with patch.dict(record, {key: None}), self.assertRaises(ValueError):
                pair.verify_pair(name, lods, model, image)

    @unittest.skipUnless(os.getenv("BACKLOT_RSC8_TEMPLATE") and os.getenv("BACKLOT_PRIVATE_SETS"),
                         "requires private template ZIP and body-set directory")
    def test_private_pairs(self):
        source = Path(os.environ["BACKLOT_RSC8_TEMPLATE"])
        root = Path(os.environ["BACKLOT_PRIVATE_SETS"])
        for name, foot in (("bl_check", None), ("bl_ube", root/"UBE"),
                           ("bl_himbo0", root/"HIMBO0-TNG"), ("bl_himbo1", root/"HIMBO1-TNG")):
            with self.subTest(name=name):
                pair.build(source, self.folder, name, foot)
                out = self.folder / name
                report = json.loads((out/"report.json").read_text(encoding="utf-8"))
                self.assertEqual(report["status"], "offline-only")
                self.assertEqual(report["texture"]["dxgi"], 98 if foot else 77)
                if foot:
                    self.assertEqual(report["placement"], "rest-space estimate only")
                    self.assertEqual(len(report["translation_xyz"]), 3)
                    self.assertAlmostEqual(report["translation_xyz"][2], -1.0, delta=0.03)
                    self.assertAlmostEqual(report["drawable"]["lods"][0]["bounds"][2], -1.006, delta=0.02)
                else:
                    self.assertNotIn("translation_xyz", report)
                self.assertEqual({p.name for p in out.iterdir()},
                                 {name+".ydd", name+"_ab.ytd", "report.json"})


if __name__ == "__main__":
    unittest.main()
