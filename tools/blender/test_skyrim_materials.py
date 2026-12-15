"""Generated fixtures only. No private source data or GPU required."""

from pathlib import Path
import struct
import numpy as np
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import skyrim_materials as mat
import skyrim_parts_picker as picker
import test_import_skyrim_body as body
import test_skyrim_parts as parts


def dds(value):
    buf = bytearray(128)
    struct.pack_into("<4s7I", buf, 0, b"DDS ", 124, 0x81007, 4, 4, 8, 0, 1)
    struct.pack_into("<II4s", buf, 76, 32, 4, b"DXT1")
    struct.pack_into("<I", buf, 108, 0x1000)
    return bytes(buf) + bytes([value]) * 8


class MaterialsTest(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(TemporaryDirectory())).resolve()

    def test_source_shader_slots_and_bad_reference(self):
        nif = mat.Nif(body.nif())
        self.assertEqual(mat.shader(body.nif(), "Body"), ([], "none"))
        kind, shape = nif.blocks[3]
        shape = bytearray(shape)
        struct.pack_into("<i", shape, 72 + 20, 7)
        nif.blocks[3] = kind, shape
        nif.blocks.append(("BSLightingShaderProperty", body.pack(
            "6I4fI", 5, 0, 0, 0, 4096, 0, 0, 0, 1, 1, 8)))
        with patch.object(mat, "Nif", return_value=nif):
            with self.assertRaisesRegex(ValueError, "bad reference"):
                mat.shader(b"", "Body")
            slots = ["Textures\\Skin.dds"] + [""] * 8
            nif.blocks.append(("BSShaderTextureSet", body.pack("I", 9) +
                               b"".join(body.sized(v.encode()) for v in slots)))
            self.assertEqual(mat.shader(b"", "Body"), (slots, "model"))

    def test_orientation_and_skeleton(self):
        # Four different texels expose both axis flips. The SSE fixture stores
        # the same UV on every corner, so use an asymmetric half-float pair.
        source = body.nif().replace(body.pack("2e", .25, .5), body.pack("2e", .25, .75))
        raw, _ = body.imp.convert(source)
        decoded = mat.decode_bmesh_bytes(raw)
        pattern = np.array([[10, 20], [30, 40]])
        u, v = decoded["vertices"][0]["uv"]
        self.assertEqual(pattern[int(2 * v), int(2 * u)], 30)
        self.assertTrue(all(vertex["normal"][2] > .99 for vertex in decoded["vertices"]))
        for vertex, uv in zip(decoded["vertices"], [(0, 0), (1, 0), (0, 1)]):
            vertex["uv"] = uv
        decoded["indices"] = [0, 1, 2, 0, 2, 1, 1, 1, 1]
        self.assertEqual(mat.surface_metadata(decoded)["tangent_faces"],
                         dict(positive=1, negative=1, degenerate=1))
        with self.assertRaises(ValueError):
            body.imp.convert(body.nif(), skeleton=body.nif(skeleton_only=True, thigh=b"Different"))
        with self.assertRaises(ValueError):
            body.imp.convert(body.nif(), skeleton=body.nif(skeleton_only=True)[:-8])

    def test_malformed_and_ambiguous(self):
        for data in (b"", dds(0)[:-1], dds(1) + b"!", dds(1).replace(b"DXT1", b"DX10")):
            with self.assertRaises(ValueError):
                mat.dds(data)
        for name in ("C:/x.dds", "//server/x.dds", "../a", "x/nul.dds", "a/.//b", "x:stream"):
            with self.assertRaises(ValueError):
                mat.relative(name)
        path = self.root / "skin.zip"
        with ZipFile(path, "w") as archive:
            for name in ("one/textures/a.dds", "two/TEXTURES/A.dds"):
                archive.writestr(name, dds(1))
        with self.assertRaisesRegex(ValueError, "found 2"):
            mat.resolve(path, mat.skin_index(path), "textures/a.dds")

    def test_atomic_replay_and_tampering(self):
        fixture = parts.PartsTest()
        fixture.setUp()
        self.addCleanup(fixture.doCleanups)
        sources = {}
        for role in (*mat.ROLES, "skeleton"):
            path = self.root / f"male{role}_1.nif"
            data = b"rig" if role == "skeleton" else role.encode()
            path.write_bytes(data)
            sources[role] = picker.recipe.source(path, data)
        refs = ["Textures\\D.dds", "Textures\\N.dds"] + [""] * 7
        self.enterContext(patch.object(mat, "shader", return_value=(refs, "tangent")))
        skin = self.root / "skin"
        maps = skin / "textures"
        maps.mkdir(parents=True)
        for index, filename in enumerate(("d.dds", "n.dds")):
            (maps / filename).write_bytes(dds(index))

        def check(source):
            return picker.review(sources, {r: r for r in mat.ROLES}, "", sex="Male", skin=source,
                                 fit_hands=True, collapse=True, drop_degenerate=False)

        neutral, text = check(None)
        self.assertIn("Neutral materials", text)
        mat.verify(picker.export(neutral, self.root, "Neutral", False))
        settings, text = check(skin)
        self.assertIn("4×4 BC1", text)
        self.assertEqual(settings["body_set"]["weight"], 1)
        (maps / "n.dds").write_bytes(dds(2))
        with self.assertRaisesRegex(ValueError, "Materials changed"):
            picker.export(settings, self.root, "Failed", False)
        self.assertFalse((self.root / "Failed").exists())
        (maps / "n.dds").write_bytes(dds(1))
        out = picker.export(settings, self.root, "Complete", True)
        expected = mat.digest(mat.encode(settings["body_set"]))
        self.assertEqual(mat.verify(out, expected), expected)
        diffuse, normal = out / "feet-diffuse.dds", out / "feet-normal.dds"
        moved = diffuse.rename(out / "other.dds")
        with self.assertRaises(FileNotFoundError):
            mat.verify(out, expected)
        normal.rename(diffuse)
        moved.rename(normal)
        with self.assertRaisesRegex(ValueError, "changed"):
            mat.verify(out, expected)


if __name__ == "__main__":
    unittest.main()
