"""Generated sets only. No reference archives or display required."""

import json
import runpy
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import Mock, patch
from zipfile import ZipFile

import skyrim_parts_picker as picker
import import_skyrim_body as importer
import test_skyrim_parts as parts


class DiscoveryTest(unittest.TestCase):
    def setUp(self):
        folder = self.enterContext(TemporaryDirectory())
        self.root = Path(folder).resolve()

    def archive(self, names):
        path = self.root / "inputs.zip"
        with ZipFile(path, "w") as z:
            for name in names:
                z.writestr(name, b"data")
        return path

    def test_build_sex_weight_and_folder_are_independent(self):
        names = [f"{folder}/{sex}{role}_{weight}.nif"
                 for folder in ("Base", "Patch", "1stPerson", "collision")
                 for sex in ("Male", "Female") for role in picker.ROLES for weight in "01"]
        path = self.archive(names + ["Base/1stpersonmalehands_0.nif"])
        for sex in ("Male", "Female"):
            sets = picker.discover(path, sex)
            self.assertEqual(len(sets), 4)
            for key, group in sets.items():
                folder = key.split(" / ")[-1].strip()
                self.assertIn(folder, {"Base", "Patch"})
                weight = key.split("Weight ")[1][0]
                for role in picker.ROLES:
                    self.assertEqual(group[role], (path, f"{folder}/{sex}{role}_{weight}.nif"))

    def test_reject_partial_or_ambiguous_build(self):
        path = self.archive(["HP/MaleBody_0.nif", "Core/MaleFeet_0.nif", "Core/MaleHands_0.nif",
                             "HP/MaleHands_1.nif", "HP/MaleFeet_0.nif", "HP/1stpersonMaleHands_0.nif"])
        with self.assertRaisesRegex(ValueError, "No complete"):
            picker.discover(path, "Male")
        path = self.archive(["MaleBody_0.nif", "malebody_0.nif", "malehands_0.nif", "malefeet_0.nif"])
        with self.assertRaisesRegex(ValueError, "Duplicate"):
            picker.discover(path, "Male")

    def test_release_role_folders_and_sse_rigs(self):
        names = [f"base/UBE SE 2.0 Release {role}/UBE SE 2.0 Release {role}.nif"
                 for role in ("Body", "Hands", "Feet", "Preview")]
        path = self.archive(names + ["skeleton_male_sse.nif", "skeleton_male_sf.nif",
                                     "skeleton_female_sse.nif", "1stperson/skeleton.nif", "rig/skeleton.nif"])
        self.assertEqual(len(picker.discover(path, "Female")), 1)
        with self.assertRaisesRegex(ValueError, "No complete"):
            picker.discover(path, "Male")
        self.assertCountEqual(picker.skeletons(path, "Male"), ["skeleton_male_sse.nif", "rig/skeleton.nif"])
        self.assertEqual(picker.skeletons(path, "Female"), ["skeleton_female_sse.nif"])

    def test_loose_body_determines_matching_endpoint(self):
        self.root = self.root / "21stCentury" / "mods"
        self.root.mkdir(parents=True)
        for weight in "01":
            for role in picker.ROLES:
                (self.root / f"male{role}_{weight}.nif").touch()
        body = self.root / "malebody_1.nif"
        group, = picker.discover(body, "Male").values()
        self.assertEqual(group["feet"][0], self.root / "malefeet_1.nif")
        with self.assertRaisesRegex(ValueError, "No complete"):
            picker.discover(body, "Female")

    def test_collision_exclusion_and_explicit_shape(self):
        path = self.archive(["body.nif"])
        with patch.object(picker, "Nif") as nif:
            nif.return_value.objects.return_value = [(1, "collision"), (2, "A"), (3, "B")]
            _, choices = picker.inspect_set({"body": (path, "body.nif")})
            self.assertEqual(choices["body"], ["A", "B"])
            with self.assertRaisesRegex(ValueError, "Choose the body shape"):
                picker.review(dict.fromkeys((*picker.ROLES, "skeleton")), {}, "")
            nif.return_value.objects.return_value = [(1, "A"), (2, "A")]
            with self.assertRaisesRegex(ValueError, "uniquely named"):
                picker.inspect_set({"body": (path, "body.nif")})

    def test_reject_nonlocal_and_first_person_before_io(self):
        self.enterContext(patch.object(Path, "iterdir", side_effect=AssertionError))
        self.enterContext(patch.object(picker, "members", side_effect=AssertionError))
        self.enterContext(patch.object(picker, "read_member", side_effect=AssertionError))
        for path in (Path("//server/share/mesh.zip"), Path(r"\\server\share\body.nif"),
                     self.root / "First Person" / "body.nif", self.root / "1stperson" / "skeleton.nif"):
            with self.subTest(path=path):
                for action in (picker.discover, picker.skeletons):
                    with self.assertRaises(ValueError):
                        action(path, "Male")
                with self.assertRaises(ValueError):
                    picker.inspect_set({"body": (self.root / "local.zip", "body.nif"),
                                        "hands": (path, "hands.nif")})
                view, callback = Mock(), Mock()
                picker.PartsPicker.accept_path(view, str(path), callback)
                callback.assert_not_called()
                view.invalidate.assert_called_once()

    def test_failed_or_racing_publish(self):
        target = self.root / "Build"

        def write(settings, staged):
            self.assertFalse(target.exists())
            staged.mkdir()
            (staged / "body.bmesh").write_bytes(b"partial")

        with patch.object(picker.recipe, "replay", write):
            with patch.object(picker.recipe, "save", side_effect=OSError("full")):
                with self.assertRaisesRegex(OSError, "full"):
                    picker.export({"fake": True}, self.root, target.name, True)
            self.assertEqual(list(self.root.iterdir()), [])
            with patch.object(picker.recipe, "save", side_effect=lambda *_: target.mkdir()):
                with self.assertRaises(OSError):
                    picker.export({"fake": True}, self.root, target.name, True)
            self.assertEqual(list(self.root.iterdir()), [target])
            self.assertEqual(list(target.iterdir()), [])

    def test_dangling_destination(self):
        target = self.root / "Dangling"
        try:
            target.symlink_to(self.root / "Missing", target_is_directory=True)
        except OSError:
            # Windows without developer mode may deny symlink creation.
            self.enterContext(patch.object(picker.os.path, "lexists", return_value=True))
        with self.assertRaisesRegex(ValueError, "already exists"):
            picker.destination(self.root, target.name)

    def test_direct_launcher_and_dependency_error(self):
        main = runpy.run_path(str(Path(__file__).with_name("import_skyrim_parts.pyw")))["main"]
        with patch.object(picker, "PartsPicker") as start:
            self.assertEqual(main(), 0)
            start.assert_called_once_with()
            start.return_value.window.mainloop.assert_called_once()
        with patch.dict(sys.modules, {"skyrim_parts_picker": None}), \
                patch.object(sys, "platform", "linux"), patch.object(sys, "stderr") as stderr:
            self.assertEqual(main(), 1)
            message = stderr.write.call_args_list[0].args[0]
            self.assertIn("Tcl/Tk", message)
            self.assertIn("pip install", message)

    def test_local_name_only(self):
        for name in ("", "..", "a/b", "a\\b", "D:escape", "CON", "a ", "x" * 65):
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "letter"):
                picker.export({"fake": True}, self.root, name, False)


class MaleConversionTest(unittest.TestCase):
    def test_exported_rest_gap_warns_without_blocking(self):
        fixture = parts.PartsTest()
        fixture.setUp()
        self.addCleanup(fixture.doCleanups)
        _, _, binds, (_, _, _, weights, slots, _) = fixture.inputs[b"hands"]
        hand = "NPC L Hand [LHnd]"
        binds[hand][0, 3] = .5
        # Only the second copy of vertex 0 moves in the exported mesh.
        weights[4, :2] = .5
        slots[4, 1] = list(binds).index(hand)
        root = Path(self.enterContext(TemporaryDirectory())).resolve()
        sources = {}
        for role in (*picker.ROLES, "skeleton"):
            path = root / (role + ".nif")
            data = b"rig" if role == "skeleton" else role.encode()
            path.write_bytes(data)
            sources[role] = picker.recipe.source(path, data)
        settings, text = picker.review(sources, {r: r for r in picker.ROLES}, "",
                                       fit_hands=True, collapse=True, drop_degenerate=False)
        self.assertIn("Source rest boundary pairs", text)
        self.assertIn("hands  7 / 7", text)
        self.assertIn("Left wrist    2.5 mm  WARNING", text)
        self.assertEqual(text.count("WARNING"), 1)
        self.assertTrue((picker.export(settings, root, "Checked", False) / "hands.bmesh").is_file())

    def test_preview_replay_and_changed_input(self):
        # Reuse the generated paired rings, mocking only the NIF decoder.
        fixture = parts.PartsTest()
        fixture.setUp()
        self.addCleanup(fixture.doCleanups)
        self.enterContext(patch.object(picker.Nif, "objects", lambda obj, _: [(0, obj.data.decode())]))
        root = Path(self.enterContext(TemporaryDirectory())).resolve()
        path = root / "prebuilt.zip"
        with ZipFile(path, "w") as z:
            for role in picker.ROLES:
                z.writestr(f"base/male{role}_0.nif", role.encode())
        rig = root / "skeleton.nif"
        rig.write_bytes(b"rig")
        group, = picker.discover(path, "Male").values()
        sources, choices = picker.inspect_set(group)
        sources["skeleton"] = picker.recipe.source(rig, b"rig")
        shapes = {role: values[0] for role, values in choices.items()}
        settings, text = picker.review(sources, shapes, ".009", fit_hands=False,
                                       collapse=True, drop_degenerate=False)
        self.assertIn("0.009 meters per unit", text)
        self.assertIn("helper weights merged", text)
        for private in (False, True):
            target = picker.export(settings, root, f"Build-{private}", private)
            self.assertEqual((target / "settings.json").exists(), private)
            if private:
                self.assertEqual(json.loads((target / "settings.json").read_text()), settings)
            with self.assertRaisesRegex(ValueError, "already exists"):
                picker.export(settings, root, target.name, private)
            for role in picker.ROLES:
                expected, _ = importer.convert(
                    role.encode(), shape=role, skeleton=b"rig", **settings["options"])
                self.assertEqual((target / f"{role}.bmesh").read_bytes(), expected)
        with patch.object(Path, "resolve", side_effect=AssertionError):
            picker.recipe.replay(settings, root / "Lexical")
            with self.assertRaises(FileExistsError):
                picker.recipe.replay(settings, root / "Lexical")
        rig.write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "changed"):
            picker.export(settings, root, "Invalid", False)
        self.assertFalse((root / "Invalid").exists())
        rig.write_bytes(b"rig")
        settings["output_sha256"]["body"] = "bad"
        with self.assertRaisesRegex(ValueError, "Output changed"):
            picker.export(settings, root, "Invalid", False)
        self.assertFalse((root / "Invalid").exists())


if __name__ == "__main__":
    unittest.main()
