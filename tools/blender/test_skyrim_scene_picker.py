"""Synthetic, offline scene picker checks. No external reader or retail paths."""

import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import skyrim_scene_picker as picker
import test_skyrim_scene as fixtures


class PickerTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.packs = self.root / "Backlot" / "packs"
        self.packs.mkdir(parents=True)

    def test_export_and_copy(self):
        case = fixtures.SceneTests()
        case.setUp()
        self.addCleanup(case.doCleanups)
        case.clock["max_pelvis_delta_m"] = .5205
        case.write()
        rows, fingerprint = picker.scan(case.archive)
        reader = self.root / "anim_skyrim.py"
        reader.write_text("raise AssertionError()")
        paths = dict(ZIP=case.archive, Reader=self.root, Output=self.root)
        with patch.object(picker, "rigs", return_value=("M", "F")), \
                patch.object(fixtures.scene, "import_files", side_effect=case.decode):
            bundle = picker.export(paths, rows[0], fingerprint, True, True)
            self.assertEqual([call[1] for call in case.calls], ["F", "M"])
            self.assertTrue(all(call[2]["bake_affine"] for call in case.calls))
            self.assertIs(json.loads((bundle[0] / "report.json").read_text())["temporary_coats"], False)
            for adult, coats in [(False, True), (True, 1)]:
                with self.assertRaises(ValueError):
                    picker.export(paths, rows[0], fingerprint, adult, True, temporary_coats=coats)
            case.calls.clear()
            enabled = picker.export(paths, rows[0], fingerprint, True, True, temporary_coats=True)
            self.assertNotEqual(bundle[1], enabled[1])
            self.assertIn('"temporary_coats"', (enabled[0] / "pack/manifest.toml").read_text())
            self.assertIs(json.loads((enabled[0] / "report.json").read_text())["temporary_coats"], True)
            case.archive.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "Archive changed"):
                picker.export(paths, rows[0], fingerprint, False, False)
        out, scene, hashes, warnings = bundle
        self.assertEqual(len(warnings), 2)
        self.assertIn("initiator", warnings[0])
        self.assertTrue((out / "report.json").is_file())
        (out / "pack" / "extra").touch()
        with self.assertRaises(ValueError):
            picker.install(bundle, self.root)
        dest = picker.install(bundle, self.packs)
        self.assertEqual(dest.name, scene)
        self.assertEqual({p.relative_to(dest).as_posix() for p in dest.rglob("*") if p.is_file()},
                         set(hashes))
        self.assertIn('content_rating = "mature"', (dest / "manifest.toml").read_text())
        with self.assertRaisesRegex(ValueError, "already exists"):
            picker.install(bundle, self.packs)
        (out / "pack" / "manifest.toml").write_text("edited")
        other = self.root / "other" / "Backlot" / "packs"
        other.mkdir(parents=True)
        with self.assertRaisesRegex(ValueError, "Pack changed"):
            picker.install(bundle, other)
        self.assertFalse(list(other.iterdir()))

    def test_duplicate_rig(self):
        archive = self.root / "test.7z"
        archive.touch()
        with patch.object(picker, "tar_bytes", return_value=(picker.MEMBERS[0] + "\n").encode() * 2):
            with self.assertRaisesRegex(ValueError, "exactly one"):
                picker.rigs({"XP32": archive}, self.root)

    def test_hidden_selection_and_search(self):
        try:
            root = picker.tk.Tk()
        except picker.tk.TclError as exc:
            self.skipTest(str(exc))
        root.withdraw()
        self.addCleanup(root.destroy)
        ui = picker.Picker(root)
        row = dict(member="test.json", speed=1, name="Test", sexes=["female", "male"])
        ui.scanned(([dict(row, animation=take) for take in ("one", "two")], b"hash"))
        ui.tree.selection_set("0")
        root.update()
        self.assertEqual(ui.selection, 0)
        self.assertFalse(ui.temporary_coats.get())
        self.assertTrue(ui.coats_check.instate(["disabled"]))
        ui.adult.set(True)
        ui.coats_check.invoke()
        self.assertTrue(ui.temporary_coats.get())
        ui.bake.set(True)
        self.assertFalse(ui.temporary_coats.get())
        ui.coats_check.invoke()
        with patch.object(picker.filedialog, "askdirectory", return_value=str(self.root)):
            ui.choose("Reader", None)
        self.assertFalse(ui.temporary_coats.get())
        ui.coats_check.invoke()
        ui.adult.set(False)
        self.assertFalse(ui.temporary_coats.get())
        self.assertTrue(ui.coats_check.instate(["disabled"]))
        ui.adult.set(True)
        ui.coats_check.invoke()
        with patch.object(picker.messagebox, "showwarning") as warn:
            ui.built((self.root, "pair", {}, ["target needs scale 0.9"]))
            warn.assert_called_once()
            self.assertIn("target needs scale 0.9", warn.call_args.args[1])
        ui.tree.selection_set("1")
        root.update()
        self.assertFalse(ui.adult.get())
        self.assertIsNone(ui.bundle)
        self.assertFalse(ui.temporary_coats.get())
        ui.adult.set(True)
        ui.query.set("OnE")
        self.assertEqual(ui.tree.get_children(), ("0",))
        self.assertIsNone(ui.selection)
        self.assertFalse(ui.adult.get())


if __name__ == "__main__":
    unittest.main()
