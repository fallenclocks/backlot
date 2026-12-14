"""In-memory SSE skin and BodySlide fixtures. No Blender installation or game files required."""

import json
import struct
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import backlot_body_kit as kit  # noqa: E402
import import_skyrim_body as imp  # noqa: E402
import skyrim_picker as picker  # noqa: E402
import skyrim_recipe as recipe  # noqa: E402


IDENTITY = (1, 0, 0, 0, 1, 0, 0, 0, 1)
QUARTER_TURN = (0, -1, 0, 1, 0, 0, 0, 0, 1)
DESC = 0x5B0007065040A
THIGH = b"NPC L Thigh [LThg]"
CHANNEL = kit.MORPH_CHANNELS[0]


def pack(fmt, *args):
    return struct.pack("<" + fmt, *args)


def sized(data, fmt="I"):
    return pack(fmt, len(data)) + data


def av_object(name, translation):
    return pack("iIiI3f9ffi", name, 0, -1, 14, *translation, *IDENTITY, 1, -1)


def node(name, translation, children=()):
    return (av_object(name, translation) + pack("I", len(children))
            + b"".join(pack("i", i) for i in children) + pack("I", 0))


def skin_transform(translation, rotation=IDENTITY):
    return pack("9f3ff", *rotation, *translation, 1)


def partition(last_index, bone_index, x, compact, weights):
    positions = [(x, 5, 95), (10, 5, 95), (0, 15, 95)]
    desc = 0x4300050000408 if compact else DESC
    shading = b"" if compact else bytes([128, 128, 255, 128, 255, 128, 128, 128])
    verts = b"".join(pack("4f2e", *pos, 0, .25, .5) + shading
                     + pack("4e4B", *weights, 0, bone_index, 0, 0) for pos in positions)
    # One partition, two palette bones, four slots per vertex.
    data = pack("IIIQ", 1, len(verts), 32 if compact else 40, desc) + verts
    data += pack("5H2H", 3, 1, 2, 0, 4, 0, 1)
    data += pack("B3H", 1, 0, 1, 2)
    data += pack("B", 1) + pack("4f", .25, .75, 0, 0) * 3
    data += pack("B3H", 1, 0, 1, 2)
    data += pack("B", 1) + pack("4B", 0, 1, 0, 0) * 3
    return data + pack("BBQ3H", 0, 0, desc, 0, 1, last_index)


def nif(*, thigh=THIGH, last_index=2, bone_index=1, x=-10, stream=100, skeleton_only=False,
        detached=False, rotated=False, compact=False, weights=(.25, .75, 0, 0)):
    names = [b"Scene Root", b"NPC Pelvis [Pelv]", thigh, b"Body"]
    blocks = [
        (b"NiNode", node(0, (0, 0, 0), (1,) if skeleton_only else (1, 3))),
        (b"NiNode", node(1, (0, 0, 95), () if detached else (2,))),
        (b"NiNode", node(2, (-10, 0, -2))),
    ]
    if rotated:
        # Rotate the pelvis and its child around Z, leaving the scene root fixed.
        blocks[1] = (b"NiNode", blocks[1][1].replace(pack("9f", *IDENTITY), pack("9f", *QUARTER_TURN)))
    if not skeleton_only:
        shape = av_object(3, (0, 0, 0))
        shape += pack("4f3iQHHII", 0, 10, 95, 20, 4, -1, -1,
                      0x4300050000408 if compact else DESC, 0, 0, 0, 0)
        skin = skin_transform((0, 0, 0), QUARTER_TURN if rotated else IDENTITY) + pack("IB", 2, 0)
        for translation in [(0, 0, -95), (10, 0, -93)]:
            skin += skin_transform(translation) + pack("4fH", 0, 0, 0, 30, 0)
        blocks.extend([
            (b"BSTriShape", shape),
            (b"NiSkinInstance", pack("iiiIii", 5, 6, 0, 2, 1, 2)),
            (b"NiSkinData", skin),
            (b"NiSkinPartition", partition(last_index, bone_index, x, compact, weights)),
        ])

    types = list(dict.fromkeys(t for t, _ in blocks))
    header = b"Gamebryo File Format, Version 20.2.0.7\n"
    header += pack("IBIII", 0x14020007, 1, 12, len(blocks), stream)
    header += b"\x01\x00" * 3  # author and two export strings
    header += pack("H", len(types)) + b"".join(sized(t) for t in types)
    header += b"".join(pack("H", types.index(t)) for t, _ in blocks)
    header += b"".join(pack("I", len(data)) for _, data in blocks)
    header += pack("II", len(names), max(map(len, names)))
    header += b"".join(sized(name) for name in names) + pack("I", 0)
    return header + b"".join(data for _, data in blocks) + pack("Ii", 1, 0)


def trip(vertex=1, delta=(-4, 8, 12)):
    return (b"PIRT" + pack("H", 1) + sized(b"Body", "B")
            + pack("H", 1) + sized(b"TestSlider", "B")
            + pack("fHH3hH", .25, 1, vertex, *delta, 0))


class TestSkyrimBody(unittest.TestCase):
    def decode(self, **options):
        raw, report = imp.convert(nif(), **options)
        self.assertIsInstance(report, dict)
        return kit.decode_bmesh_bytes(raw)

    def assert_vector(self, actual, expected):
        self.assertEqual(len(actual), len(expected))
        for a, b in zip(actual, expected):
            self.assertAlmostEqual(a, b, places=6)

    def test_rest_pose_and_palette(self):
        mesh = self.decode()
        self.assertEqual(mesh["indices"], [0, 1, 2])
        self.assertEqual(mesh["vertex_count"], 3)
        vertex = mesh["vertices"][0]
        self.assert_vector(vertex["pos"], (.10, -.05, .95))
        self.assert_vector(vertex["uv"], (.25, .5))
        self.assert_vector(vertex["bone_weights"], (.75, .25, 0, 0))
        pelvis = kit.RAGE9_BIPED_V1_BONE_IDS["SKEL_Pelvis"]
        left = kit.RAGE9_BIPED_V1_BONE_IDS["SKEL_L_Thigh"]
        self.assertEqual([mesh["bones"][i][0] for i in vertex["bone_ids"][:2]], [left, pelvis])
        for bone, pivot in [(pelvis, (0, 0, .95)), (left, (.10, 0, .93))]:
            inv = dict(mesh["bones"])[bone]
            self.assert_vector(inv[:12], (1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0))
            self.assert_vector(inv[12:], (*(-p for p in pivot), 1))

    def test_explicit_units(self):
        mesh = self.decode(shape="Body", meters_per_unit=.012)
        self.assert_vector(mesh["vertices"][0]["pos"], (.12, -.06, 1.14))
        self.assertAlmostEqual(dict(mesh["bones"])[11816][14], -1.14, places=6)

    def test_matching_external_skeleton(self):
        mesh = self.decode(skeleton=nif(skeleton_only=True))
        self.assert_vector(mesh["vertices"][0]["pos"], (.10, -.05, .95))

    def test_sparse_slider(self):
        mesh = self.decode(tri=trip(), morph_map={"TestSlider": CHANNEL})
        deltas = dict(mesh["morphs"])[CHANNEL]
        self.assertEqual([v for v, _, _ in deltas], [1])
        self.assert_vector(deltas[0][1], (.01, -.02, .03))
        self.assert_vector(mesh["vertices"][1]["pos"], (-.10, -.05, .95))

    def test_rotated_skin_and_external_parent(self):
        raw, report = imp.convert(nif(rotated=True), skeleton=nif(skeleton_only=True, rotated=True),
                                  tri=trip(), morph_map={"TestSlider": CHANNEL})
        mesh = kit.decode_bmesh_bytes(raw)
        self.assert_vector(mesh["vertices"][0]["pos"], (-.05, -.10, .95))
        self.assert_vector(mesh["morphs"][0][1][0][1], (-.02, -.01, .03))
        # Inverse skin and external parent rotate in opposite directions.
        self.assertAlmostEqual(report["max_source_pivot_error_mm"], 200.)
        self.assertAlmostEqual(report["max_xp32_pivot_error_mm"], 200., places=4)

    def test_finger_fit_moves_geometry_and_morph_with_joint(self):
        # A displaced finger has a new local offset, rotation and scale. Its parent
        # (the other weighted joint) remains fixed, so scaling all points cannot pass.
        for side in "LR":
            with self.subTest(side=side):
                finger = f"NPC {side} Finger12 [{side}F12]".encode()
                source = nif(thigh=finger)
                skeleton = nif(thigh=finger, skeleton_only=True).replace(
                    pack("3f9ff", -10, 0, -2, *IDENTITY, 1),
                    pack("3f9ff", -7, 2, -1, *QUARTER_TURN, .75))
                opts = dict(tri=trip(), morph_map={"TestSlider": CHANNEL})
                raw, report = imp.convert(source, skeleton=skeleton, **opts)
                mesh = kit.decode_bmesh_bytes(raw)
                bone = f"SKEL_{side}_Finger12"
                self.assertEqual(report["fitted_hand_bones"], [bone])
                self.assertAlmostEqual(report["max_source_pivot_error_mm"], 10 * 14 ** .5)
                self.assertLess(report["max_xp32_pivot_error_mm"], .001)
                index = kit.RAGE9_BIPED_V1_EXTENDED_BONE_IDS[bone]
                self.assert_vector(dict(mesh["bones"])[index][12:15], (-.07, .02, -.94))
                # (-10,5,95) relative to (-10,0,93) becomes (-10.75,2,95.5).
                self.assert_vector(mesh["vertices"][0]["pos"], (.105625, -.0275, .95375))
                self.assert_vector(mesh["morphs"][0][1][0][1], (.01375, .000625, .024375))
                original, before = imp.convert(source, skeleton=skeleton, fit_hands=False, **opts)
                self.assertEqual(original, imp.convert(source, **opts)[0])
                self.assertGreater(before["max_xp32_pivot_error_mm"], 37.)
                self.assertEqual(mesh["indices"], kit.decode_bmesh_bytes(original)["indices"])

    def test_wrist_scale_and_mixed_normal(self):
        import numpy as np
        name = b"NPC L Hand [LHnd]"
        skeleton = nif(thigh=name, skeleton_only=True).replace(
            pack("3f9ff", -10, 0, -2, *IDENTITY, 1),
            pack("3f9ff", -10, 0, -2, *QUARTER_TURN, .5))
        source = nif(thigh=name).replace(bytes([128, 128, 255, 128]), bytes([255, 128, 255, 128]))
        raw, _ = imp.convert(source, skeleton=skeleton)
        vertex = kit.decode_bmesh_bytes(raw)["vertices"][0]
        linear = .25 * np.eye(3) + .375 * np.array(QUARTER_TURN).reshape(3, 3)
        normal = np.linalg.solve(linear.T, [1, 1 / 255, 1]) * [-1, -1, 1]
        self.assert_vector(vertex["normal"], normal / np.linalg.norm(normal))
        self.assert_vector(vertex["bone_weights"], (.75, .25, 0, 0))
        self.assert_vector(vertex["pos"], (.11875, -.0125, .9425))

    def test_collapse_is_explicit_and_merges_slots(self):
        data = nif(thigh=b"NPC L Butt")
        with self.assertRaises(ValueError):
            imp.convert(data)
        raw, report = imp.convert(data, collapse=True)
        mesh = kit.decode_bmesh_bytes(raw)
        self.assertEqual(mesh["bone_count"], 1)
        self.assert_vector(mesh["vertices"][0]["bone_weights"], (1, 0, 0, 0))
        self.assertAlmostEqual(report["mean_collapsed_weight"], .75)
        with self.assertRaises(ValueError):
            imp.convert(nif(thigh=b"unknown"), collapse=True)

    def test_report_does_not_infer_morphs(self):
        raw, report = imp.convert(nif(), tri=trip())
        self.assertEqual(report["position_sliders"], ["TestSlider"])
        self.assertEqual(report["missing_channels"], list(kit.MORPH_CHANNELS))
        self.assertFalse(kit.decode_bmesh_bytes(raw)["morphs"])

    def test_pin_slider_pair(self):
        osd = b"\0DSO" + pack("II", 1, 1) + sized(b"BodyTest", "B") + pack("HH3f", 1, 2, 1, 2, 3)
        for key, opts in [("TestSlider", dict(tri=trip())), ("BodyTest", dict(osd=osd))]:
            with self.subTest(key=key):
                _, report = imp.convert(nif(), **opts)
                self.assertFalse(report["slider_pair_checked"])
                pin = report["slider_pair_sha256"]
                mapped = dict(morph_map={key: CHANNEL}, **opts)
                raw, checked = imp.convert(nif(), expect_slider_pair=pin, **mapped)
                self.assertTrue(checked["slider_pair_checked"])
                self.assertEqual(raw, imp.convert(nif(), **mapped)[0])
                # Same shape, same vertex count and valid sparse indices, different geometry.
                with self.assertRaisesRegex(ValueError, "slider pair mismatch"):
                    imp.convert(nif(x=-9), expect_slider_pair=pin, **mapped)
        with self.assertRaisesRegex(ValueError, "slider pair mismatch"):
            imp.convert(nif(), tri=trip(vertex=2), expect_slider_pair=imp.convert(
                nif(), tri=trip())[1]["slider_pair_sha256"])
        with self.assertRaisesRegex(ValueError, "requires"):
            imp.convert(nif(), expect_slider_pair=pin)

    def test_cli_mismatch_writes_nothing(self):
        with tempfile.TemporaryDirectory() as tmp:
            source, tri, out = [Path(tmp) / p for p in ("source.nif", "body.tri", "out.bmesh")]
            source.write_bytes(nif())
            tri.write_bytes(trip())
            cmd = [sys.executable, "-B", imp.__file__, str(source), "--tri", str(tri)]
            report = json.loads(subprocess.check_output(cmd))
            source.write_bytes(nif(x=-8))
            result = subprocess.run(cmd + ["--expect-slider-pair", report["slider_pair_sha256"],
                                           "--morph", f"TestSlider={CHANNEL}", "--out", str(out)],
                                    capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(b"slider pair mismatch", result.stderr)
            self.assertFalse(out.exists())

    def test_saved_settings_check_inputs_and_output_before_writing(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            source, rig = root / "mesh.nif", root / "rig.nif"
            source.write_bytes(nif())
            rig.write_bytes(nif(skeleton_only=True))
            path = root / "settings.json"
            cmd = [sys.executable, "-B", imp.__file__, source, "--skeleton", rig,
                   "--meters-per-unit", ".02", "--save-settings", path]
            subprocess.check_output(cmd)
            saved = json.loads(path.read_text())
            with self.assertRaises(FileExistsError):
                recipe.save(path, saved)
            out = root / "result.bmesh"
            replay = [sys.executable, "-B", recipe.__file__, path, "--out", out]
            subprocess.check_output(replay)
            self.assertEqual(out.read_bytes(), imp.convert(nif(), skeleton=rig.read_bytes(),
                                                           meters_per_unit=.02)[0])
            with self.assertRaises(FileExistsError):
                recipe.replay(saved, out)
            saved["options"]["meters_per_unit"] = .03
            with self.assertRaisesRegex(ValueError, "Output changed"):
                recipe.replay(saved, root / "reject.bmesh")
            self.assertFalse((root / "reject.bmesh").exists())
            source.write_bytes(nif(x=-8))
            failed = subprocess.run(replay[:-1] + [root / "reject.bmesh"], capture_output=True)
            self.assertEqual(failed.returncode, 2)
            self.assertIn(b"mesh changed", failed.stderr)
            self.assertFalse((root / "reject.bmesh").exists())

    def test_tar_replay_checks_exact_unique_name_before_extracting(self):
        raw, report = imp.convert(nif())
        for ext in (".rar", ".7z"):
            path = Path("source" + ext).absolute()
            saved = recipe.settings({"mesh": recipe.source(path, nif(), "mesh.nif")}, report,
                                    {"mesh": raw}, collapse=False, drop_degenerate=False, fit_hands=True)
            for listing in (b"mesh.nif/abc.nif\n", b"mesh.nif\nmesh.nif\n",
                            b"mesh.nif/abc.nif\nmesh.nif\n", b"./mesh.nif\nmesh.nif\n"):
                with patch.object(picker, "_tar", return_value=listing) as tar:
                    with self.assertRaisesRegex(ValueError, "mesh changed.*missing or ambiguous"):
                        recipe.replay(saved)
                    tar.assert_called_once_with(path, "mesh.nif")
            with patch.object(picker, "_tar", side_effect=[b"mesh.nif\r\n", nif()]) as tar:
                self.assertEqual(recipe.replay(saved)["shape"], "Body")
                tar.assert_called_with(path, "mesh.nif", extract=True, max_bytes=picker.MAX_BYTES)

    def test_corrupt_zip_member_warns_before_replay(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            path = root / "source.zip"
            name = "body.nif"
            with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
                archive.writestr(name, nif())
            raw, report = imp.convert(picker.read_member(path, name))
            saved = recipe.settings({"mesh": recipe.source(path, nif(), name)}, report, {"mesh": raw},
                                    collapse=False, drop_degenerate=False, fit_hands=True)
            # Local ZIP header without extra fields, then a reserved DEFLATE block type.
            data = bytearray(path.read_bytes())
            data[30 + len(name)] |= 0b110
            path.write_bytes(data)
            with self.assertRaisesRegex(ValueError, "Cannot decompress"):
                picker.read_member(path, name)
            with self.assertRaisesRegex(ValueError, "mesh changed or unavailable.*Cannot decompress"):
                recipe.replay(saved, root / "reject.bmesh")
            self.assertFalse((root / "reject.bmesh").exists())

    def test_cli_never_overwrites(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "source.nif"
            output = Path(tmp) / "result.bmesh"
            source.write_bytes(nif())
            command = [sys.executable, "-B", imp.__file__, str(source), "--out", str(output)]
            subprocess.run(command, check=True, capture_output=True)
            self.assertEqual(output.read_bytes(), imp.convert(nif())[0])
            output.write_bytes(b"existing")
            self.assertNotEqual(subprocess.run(command, capture_output=True).returncode, 0)
            self.assertEqual(output.read_bytes(), b"existing")
            self.assertEqual(source.read_bytes(), nif())

    def test_compact_vertices_and_weight_normalization(self):
        raw, report = imp.convert(nif(compact=True, weights=(.125, .375, 0, 0)))
        self.assertEqual(report["normals"], "area weighted")
        for vertex in kit.decode_bmesh_bytes(raw)["vertices"]:
            self.assert_vector(vertex["normal"], (0, 0, 1))
            self.assert_vector(vertex["bone_weights"], (.75, .25, 0, 0))

    def test_drop_preserves_indices_and_requires_some_surface(self):
        import numpy as np
        pos = np.array([[0., 0., 0.], [0., 0., 0.], [0., 1., 0.], [1., 0., 0.]])
        faces = np.array([[0, 1, 2], [1, 2, 3]])
        normals = np.tile([0., 0., -1.], (4, 1))
        valid, _, count = imp.surface(pos, faces, normals, True)
        self.assertEqual(valid.tolist(), [[1, 2, 3]])
        self.assertEqual(count, 1)
        with self.assertRaises(ValueError):
            imp.convert(nif(x=10), drop_degenerate=True)

    def test_osd_position_dataset(self):
        header = b"\0DSO" + pack("II", 1, 1) + sized(b"BodyTest", "B")
        mapping = {"BodyTest": CHANNEL}
        data = header + pack("HH3f", 1, 2, 1, 2, 3)
        mesh = self.decode(osd=data, morph_map=mapping)
        index, offset, _ = dict(mesh["morphs"])[CHANNEL][0]
        self.assertEqual(index, 2)
        self.assert_vector(offset, (-.01, -.02, .03))
        for bad in [data[:-1], data.replace(b"Body", b"Head"), header + pack("HH3f", 1, 3, 1, 2, 3),
                    header + pack("HH3f", 1, 0, float("nan"), 0, 0)]:
            with self.assertRaises(ValueError):
                imp.convert(nif(), osd=bad, morph_map=mapping)
        with self.assertRaises(ValueError):
            imp.convert(nif(), tri=trip(), osd=data)

    def test_hand_guard_repairs_fold_and_keeps_uv_seam(self):
        import numpy as np
        src = np.array([[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 1., 0.], [3., 0., 0.]])
        raw = src.copy()
        raw[2:4, 1] = -.05
        linear = np.repeat(np.eye(3)[None], len(src), axis=0)
        faces = np.array([[0, 1, 2]])
        fitted, moved, count = imp.guard_hand_faces(src, raw, linear, faces)
        self.assertEqual(count, 1)
        self.assertTrue(moved[3])
        self.assert_vector(fitted[2], fitted[3])
        self.assert_vector(fitted[4], src[4])
        a, b, c = fitted[:3]
        self.assertGreater(np.cross(b - a, c - a)[2], 0.)
        with self.assertRaises(ValueError):
            imp.guard_hand_faces(src, np.zeros_like(src), linear, faces)

    def test_guard_accepts_uniform_rotation_and_scale(self):
        import numpy as np
        src = np.array([[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]])
        rotation = np.diag([.2, -.2, -.2])
        target = src @ rotation.T + 1
        result, moved, count = imp.guard_hand_faces(
            src, target, np.repeat(rotation[None], 3, axis=0), np.array([[0, 1, 2]]))
        self.assertEqual(count, 0)
        self.assertFalse(moved.any())
        np.testing.assert_array_equal(result, target)

    def test_picker_reads_only_selected_member_and_saves_new_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            path = folder / "local.zip"
            body = "base/character assets/femalebody_0.nif"
            rig = "skeleton_female.nif"
            with zipfile.ZipFile(path, "w") as archive:
                archive.writestr("unrelated.nif", b"bad")
                archive.writestr("program.exe", b"ignored")
                archive.writestr(body, nif())
                archive.writestr(rig, nif(skeleton_only=True))
            self.assertEqual(picker.members(path)[0], body)
            self.assertEqual(picker.members(path, skeleton=True), [rig])
            raw, report = imp.convert(picker.read_member(path, body),
                                      skeleton=picker.read_member(path, rig))
            self.assertIn("Maximum pivot gap", picker.summary(report))
            self.assertEqual(list(folder.iterdir()), [path])
            dest = folder / "result.bmesh"
            picker.save_mesh(dest, raw)
            with self.assertRaises(FileExistsError):
                picker.save_mesh(dest, b"changed")
            with self.assertRaises(ValueError):
                picker.save_mesh(path, raw)
            self.assertEqual(dest.read_bytes(), raw)

    def test_picker_requires_unique_explicit_mappings(self):
        mapping = {}
        sources = ["TestSlider", "Other"]
        picker.add_mapping(mapping, sources, sources[0], CHANNEL)
        for source, channel in [("", CHANNEL), ("missing", CHANNEL), (sources[1], "Unknown"),
                                (sources[0], kit.MORPH_CHANNELS[1]), (sources[1], CHANNEL)]:
            with self.assertRaises(ValueError):
                picker.add_mapping(mapping, sources, source, channel)
        self.assertEqual(mapping, {"TestSlider": CHANNEL})

    def test_picker_archive_preview_and_cli_parity(self):
        osd = b"\0DSO" + pack("II", 1, 1) + sized(b"BodyTest", "B") + pack("HH3f", 1, 1, -1, 2, 3)
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            path = folder / "source.zip"
            with zipfile.ZipFile(path, "w") as archive:
                archive.writestr("body.nif", nif())
                archive.writestr("a/body.TRI", trip())
                archive.writestr("b/body.osd", osd)
            names = picker.members(path, sliders=True)
            self.assertEqual(names, ["a/body.TRI", "b/body.osd"])
            self.assertEqual(list(folder.iterdir()), [path])
            source = folder / "source.nif"
            source.write_bytes(nif())
            for name, key, field in zip(names, ["TestSlider", "BodyTest"], ["position_sliders", "osd_candidates"]):
                opts = picker.slider_options(path, name)
                _, report = imp.convert(nif(), **opts)
                self.assertEqual(report[field], [key])
                pin = report["slider_pair_sha256"]
                with self.assertRaises(ValueError):
                    picker.MorphSelection(path, name, {}, pin).options()
                selection = picker.MorphSelection(path, name, {key: CHANNEL}, pin)
                selection, effects = selection.preview(nif())
                raw, checked = selection.checked_convert(nif())
                self.assertTrue(checked["slider_pair_checked"])
                count, peak, vertex, low, high = effects[CHANNEL]
                self.assertEqual((count, vertex), (1, 1))
                self.assertAlmostEqual(peak, 1400 ** .5, places=5)
                for axis in (low, high):
                    expected = struct.unpack("<3f", pack("3f", .01, -.02, .03))
                    self.assertEqual(tuple(axis), tuple(v * 1000 for v in expected))
                side = folder / Path(name).name
                side.write_bytes(picker.read_member(path, name))
                self.assertEqual(picker.slider_options(side, side.name), opts)
                output = folder / (side.name + ".bmesh")
                cmd = [sys.executable, "-B", imp.__file__, str(source), "--" + side.suffix[1:].lower(),
                       str(side), "--expect-slider-pair", pin, "--morph", f"{key}={CHANNEL}", "--out", str(output)]
                self.assertTrue(json.loads(subprocess.check_output(cmd))["slider_pair_checked"])
                self.assertEqual(raw, output.read_bytes())
                role = side.suffix[1:].lower()
                records = {"mesh": recipe.source(path, nif(), "body.nif"),
                           role: recipe.source(path, side.read_bytes(), name)}
                saved = recipe.settings(records, checked, {"mesh": raw}, collapse=False,
                                        drop_degenerate=False, fit_hands=True)
                repeat = folder / (role + ".bmesh")
                self.assertTrue(recipe.replay(saved, repeat)["slider_pair_checked"])
                self.assertEqual(repeat.read_bytes(), raw)
                with self.assertRaisesRegex(ValueError, "slider pair mismatch"):
                    imp.convert(nif(x=-9), **selection.options())
            with zipfile.ZipFile(path, "w") as archive:
                archive.writestr("body.nif", nif())
                archive.writestr(names[1], osd[:-4] + pack("f", 4))
            with self.assertRaisesRegex(ValueError, "osd changed"):
                recipe.replay(saved, folder / "reject.bmesh")
            self.assertFalse((folder / "reject.bmesh").exists())
            with self.assertRaisesRegex(ValueError, "slider pair mismatch"):
                imp.convert(nif(), **selection.options())
            with self.assertRaisesRegex(ValueError, "Slider file changed"):
                picker.slider_options(path, names[0])

            with self.assertRaisesRegex(ValueError, "member missing"):
                picker.read_member(path, "missing.nif")

    def test_picker_checks_actual_preview_after_rig_or_option_change(self):
        finger = b"NPC L Finger12 [LF12]"
        mesh = nif(thigh=finger)
        original = nif(thigh=finger, skeleton_only=True)
        fitted = original.replace(pack("3f9ff", -10, 0, -2, *IDENTITY, 1),
                                  pack("3f9ff", -7, 2, -1, *QUARTER_TURN, .75))
        pin = imp.convert(mesh, tri=trip())[1]["slider_pair_sha256"]
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "source.tri"
            path.write_bytes(trip())
            draft = picker.MorphSelection(path, path.name, {"TestSlider": CHANNEL}, pin)
            with self.assertRaisesRegex(ValueError, "morph preview"):
                draft.checked_convert(mesh)
            reviewed, _ = draft.preview(mesh, skeleton=fitted)
            raw, _ = reviewed.checked_convert(mesh, skeleton=fitted)
            for options in (dict(skeleton=fitted, fit_hands=False), dict(skeleton=original),
                            dict(skeleton=fitted, meters_per_unit=.02)):
                with self.assertRaisesRegex(ValueError, "morph preview"):
                    reviewed.checked_convert(mesh, **options)
                updated, _ = reviewed.preview(mesh, **options)
                self.assertNotEqual(updated.checked_convert(mesh, **options)[0], raw)

    def test_invalid_input(self):
        for label, data in [
            ("negative", nif(weights=(-.25, 1, 0, 0))), ("unweighted", nif(weights=(0, 0, 0, 0))),
            ("bad magic", b"invalid"), ("truncated partition", nif()[:-12]),
            ("unsupported stream", nif(stream=83)), ("unknown bone", nif(thigh=b"Unmapped")),
            ("degenerate", nif(last_index=1)), ("coincident", nif(x=10)),
            ("triangle bounds", nif(last_index=3)), ("bone bounds", nif(bone_index=2)),
            ("nonfinite position", nif(x=float("nan"))),
        ]:
            with self.subTest(label=label), self.assertRaises(ValueError):
                imp.convert(data)

    def test_invalid_options(self):
        for opts in [
            dict(shape="Missing"), dict(meters_per_unit=-1), dict(meters_per_unit=float("nan")),
            dict(skeleton=nif(skeleton_only=True, detached=True)),
            dict(tri=trip(delta=(0, 0, 0)), morph_map={"TestSlider": CHANNEL}),
            dict(skeleton=b"broken"), dict(tri=trip(3), morph_map={"TestSlider": CHANNEL}),
            dict(tri=trip()[:-6], morph_map={"TestSlider": CHANNEL}),
            dict(tri=trip(), morph_map={"TestSlider": "UnknownChannel"}),
        ]:
            with self.subTest(opts=opts), self.assertRaises(ValueError):
                imp.convert(nif(), **opts)


if __name__ == "__main__":
    unittest.main()
