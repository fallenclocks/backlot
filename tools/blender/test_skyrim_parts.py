"""Generated wrist and ankle rings exercise real conversion after NIF decoding."""

import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import numpy as np

import skyrim_parts as parts
import skyrim_recipe as recipe
from test_skyrim_wrist_seams import source


def fixture(role):
    # Combine the two body fixtures, remapping the ankle palette and indices.
    _, world, binds, geo = source(ankles=role == b"feet", part=role != b"body")
    pos, _, _, weights, slots, faces = geo
    if role in (b"body", b"combined"):
        _, _, ankle_binds, ankle_geo = source(ankles=True, part=role == b"combined")
        binds.update(ankle_binds)
        if role == b"body":
            binds[parts.importer.PELVIS][2, 3] = 95.
        remap = np.array([list(binds).index(name) for name in ankle_binds])
        points, _, _, w, ids, triangles = ankle_geo
        faces = np.vstack((faces, triangles + len(pos)))
        pos = np.vstack((pos, points + (0., 0., -10.)))
        slots = np.vstack((slots, remap[ids]))
        weights = np.vstack((weights, w))
    if role == b"feet":
        pos[:, 2] -= 10.
    return role.decode(), world, binds, (pos, np.zeros((len(pos), 2)), None, weights, slots, faces)


class PartsTest(unittest.TestCase):
    def setUp(self):
        self.inputs = {role: fixture(role) for role in (b"body", b"hands", b"feet")}

        def mesh(reader, shape):
            data = self.inputs[reader.data]
            if shape is not None and shape != data[0]:
                raise ValueError("select --shape")
            return data

        def skeleton(reader, wanted):
            self.assertEqual(reader.data, b"rig")
            # A different skeleton pelvis height catches independent normalization.
            result = {name: np.eye(4) for name in wanted}
            result[parts.importer.PELVIS][2, 3] = 100.
            return result

        nif = parts.importer.Nif
        self.enterContext(patch.object(nif, "__init__", lambda obj, data: setattr(obj, "data", data)))
        self.enterContext(patch.object(nif, "mesh", mesh))
        self.enterContext(patch.object(nif, "skeleton", skeleton))

    def test_shared_scale_and_independent_exports(self):
        for override in (None, .009):
            options = dict(collapse=True, fit_hands=override is None)
            meshes, report = parts.convert_parts(
                *self.inputs, b"rig", body_shape="body", hand_shape="hands", foot_shape="feet",
                meters_per_unit=override, **options)
            scale = override or .01
            self.assertEqual(report["meters_per_unit"], scale)
            for key in ("hands", "feet"):
                self.assertEqual(report["boundary_pairs"][key], dict(L=7, R=7))
            with TemporaryDirectory() as tmp:
                target = Path(tmp).resolve() / "new"
                parts.save_parts(target, meshes)
                with self.assertRaises(FileExistsError):
                    parts.save_parts(target, meshes)
                for role in meshes:
                    raw, stats = parts.importer.convert(
                        role.encode(), shape=role, skeleton=b"rig", meters_per_unit=scale, **options)
                    self.assertEqual(report["parts"][role], stats)
                    self.assertEqual((target / f"{role}.bmesh").read_bytes(), raw)

    def test_replay_all_parts_or_none(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            paths = [root / (role + ".nif") for role in ("body", "hands", "feet", "rig")]
            for path in paths:
                path.write_bytes(path.stem.encode())
            settings = root / "local.json"
            argv = ["skyrim_parts.py", *map(str, paths[:3]), "--skeleton", str(paths[3]),
                    "--collapse", "--keep-source-hands", "--save-settings", str(settings),
                    "--out", str(root / "first")]
            with patch("sys.argv", argv), patch("sys.stdout"):
                parts.main()
            saved = json.loads(settings.read_text())
            self.assertEqual(saved["options"], dict(meters_per_unit=.01, collapse=True,
                                                    drop_degenerate=False, fit_hands=False))
            self.assertEqual(saved["shapes"], dict(body="body", hands="hands", feet="feet"))
            recipe.replay(saved, root / "again")
            for role in saved["shapes"]:
                name = role + ".bmesh"
                self.assertEqual((root / "first" / name).read_bytes(), (root / "again" / name).read_bytes())
            for path in paths:
                before = path.read_bytes()
                path.write_bytes(before + b"!")
                with self.assertRaisesRegex(ValueError, "changed or unavailable"):
                    recipe.replay(saved, root / "reject")
                self.assertFalse((root / "reject").exists())
                path.write_bytes(before)

    def test_swapped_roles(self):
        with self.assertRaisesRegex(ValueError, "body and hands: part missing weighted joints"):
            parts.convert_parts(b"body", b"feet", b"hands", b"rig", collapse=True)

    def test_combined_shape_in_either_role(self):
        self.inputs[b"combined"] = fixture(b"combined")
        for hands, feet, role in ((b"combined", b"combined", "hands"),
                                  (b"hands", b"combined", "feet")):
            with self.assertRaisesRegex(ValueError, f"body and {role}: part has opposite limb weights"):
                parts.convert_parts(b"body", hands, feet, b"rig", collapse=True)

        # Removing the entire opposite surface leaves unused weights and
        # palette entries. Only vertices on retained faces should count.
        wrists, ankles = np.split(self.inputs[b"combined"][-1][-1], 2)
        for faces, joints in ((wrists, parts.seams.WRIST), (ankles, ("Calf", "Foot"))):
            pairs = parts.seams.match_boundaries(
                b"body", b"combined", .01, joints=joints, part_faces=faces)
            self.assertEqual([len(pairs[side]) for side in "LR"], [7, 7])

    def test_crossed_endpoint_on_either_side(self):
        for name, side, index in ((b"hands", "R Hand", 7), (b"feet", "L Foot", 1)):
            points = self.inputs[name][-1][0]
            points[index, 0] += .05
            with self.assertRaisesRegex(ValueError, f"{side} boundary.*unmatched"):
                parts.convert_parts(*self.inputs, b"rig", collapse=True)
            points[index, 0] -= .05

    def test_dropped_faces_drive_both_matches(self):
        for role, apex in ((b"body", 5), (b"body", 17), (b"hands", 5), (b"feet", 5)):
            geo = self.inputs[role][-1]
            geo[0][apex] = (geo[0][apex - 4] + geo[0][apex - 3]) / 2
            expected = "L Foot boundary count mismatch: 4 vs 5" if role == b"feet" else "mixed influences"
            with self.assertRaisesRegex(ValueError, expected):
                parts.convert_parts(*self.inputs, b"rig", collapse=True, drop_degenerate=True)
            self.inputs[role] = fixture(role)

    def test_cli_mismatch_creates_no_output(self):
        self.inputs[b"feet"][-1][0][7, 0] += .05
        with TemporaryDirectory() as tmp:
            target = Path(tmp).resolve() / "crossed"
            argv = ["skyrim_parts.py", "body", "hands", "feet", "--skeleton", "rig",
                    "--collapse", "--out", str(target)]
            with patch("sys.argv", argv), patch("sys.stderr") as stderr, \
                    patch.object(parts.importer, "read_file", lambda path: path.name.encode()):
                with self.assertRaises(SystemExit) as failure:
                    parts.main()
                self.assertEqual(failure.exception.code, 2)
                self.assertIn("R Foot boundary", str(stderr.write.call_args))
                self.assertFalse(target.exists())

    def test_explicit_choices(self):
        with self.assertRaisesRegex(ValueError, "shared skeleton"):
            parts.convert_parts(*self.inputs, None)
        with self.assertRaisesRegex(ValueError, "--collapse"):
            parts.convert_parts(*self.inputs, b"rig")
        with self.assertRaisesRegex(ValueError, "--foot-shape"):
            parts.convert_parts(*self.inputs, b"rig", collapse=True, foot_shape="wrong")


if __name__ == "__main__":
    unittest.main()
