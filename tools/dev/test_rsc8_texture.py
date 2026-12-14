"""Private cases are opt-in. Other cases construct all inputs in temporary storage."""
import hashlib
import os
from pathlib import Path
import struct
import tempfile
import unittest
import zipfile
import zlib

import rsc8_texture as tool


def encode(body):
    z = zlib.compressobj(wbits=-15)
    return struct.pack("<4sIII", b"RSC8", 2, 336, 393218) + z.compress(body) + z.flush()


def fixture(name="sample"):
    data = bytearray(336 + 393216)
    for i, word in ((8, 0x500000f0), (24, 1), (32, 0x50000140), (40, 65537),
                    (48, 0x50000130), (56, 65537), (64, 0x100001000),
                    (104, 0x50000110), (112, 0x500000a8), (120, 0x60000000),
                    (168, 0x100001008), (184, 1025), (192, 5), (248, 257),
                    (304, 0x50000040), (320, tool.joaat(name))):
        struct.pack_into("<Q", data, i, word)
    struct.pack_into("<4IHHHBB4H", data, 72, 22016, 16, 0x18008002, 0,
                     512, 512, 1, 1, 77, 13, 8, 0, 1)
    data[272:272+len(name)] = name.encode()
    offset = 336
    for n in (128, 64, 32, 16, 8, 4, 2, 1):
        for y in range(n):
            for x in range(n):
                rgb = (int((x + 0.5) * 31/n) << 11) | int((y + 0.5) * 31/n)
                struct.pack_into("<QHHI", data, offset, 255, rgb, rgb, 0)
                offset += 16
    return data


def dds(fmt=99):
    header = [0] * 37
    header[:8] = [0x20534444, 124, 0xa1007, 512, 512, 512**2, 1, 10]
    header[19:22] = [32, 4, 0x30315844]
    header[27] = 0x401008
    header[32:] = [fmt, 3, 0, 1, 0]
    return struct.pack("<37I", *header) + b"".join(
        bytes([64]) * max(4, 512 >> level)**2 for level in range(10))


class Tests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name)
        self.source = self.folder / "template.ytd"
        self.body = fixture()
        self.raw = encode(self.body)
        self.source.write_bytes(self.raw)

    def test_checker_roundtrip_and_preserved_metadata(self):
        self.assertEqual(tool.joaat("adder"), 0xb779a091)
        result = tool.build(self.source, "bl_check", self.folder)
        output = Path(result["output"])
        raw = output.read_bytes()
        self.assertEqual(raw[:16], self.raw[:16])
        data = zlib.decompress(raw[16:], -15)
        self.assertEqual(data[:272], self.body[:272])
        self.assertEqual(data[304:320], self.body[304:320])
        self.assertEqual(data[324:336], self.body[324:336])
        self.assertEqual(data[336+349520:], self.body[336+349520:])
        self.assertNotEqual(data[336:352], data[336+96*16:336+97*16])
        self.assertEqual(result["resource"]["name"], "bl_check")
        self.assertEqual(result["resource"]["dxgi"], 77)
        self.assertEqual(len(result["resource"]["mips"]), 8)
        self.assertEqual(self.source.read_bytes(), self.raw)
        self.assertEqual(tool.inspect(output), result["resource"])

    def test_dds_srgb_and_mip_offsets(self):
        path = self.folder / "color.dds"
        path.write_bytes(dds())
        out = tool.build(self.source, "bl_color", self.folder, path)
        data = zlib.decompress(Path(out["output"]).read_bytes()[16:], -15)
        self.assertEqual(data[95], 99)
        self.assertEqual(data[336:336+349520], dds()[148:-32])
        self.assertEqual(out["sources"]["dds_sha256"], hashlib.sha256(dds()).hexdigest())
        for invalid in (dds(77), dds()[:-1], dds() + b"x", dds()[:148] + bytes(len(dds())-148)):
            path.write_bytes(invalid)
            with self.assertRaises(ValueError):
                tool.dds_chain(path)

    def test_no_overwrite_or_stock_output(self):
        for name in ("sample", "../bl_bad", "bl_...", "bl_A", "bl_" + "a"*29):
            with self.assertRaises(ValueError):
                tool.build(self.source, name, self.folder)
        other = self.folder / "BL_OTHER.YTD"
        other.write_bytes(b"occupied")
        with self.assertRaises(ValueError):
            tool.build(self.source, "bl_other", self.folder)
        self.assertEqual(other.read_bytes(), b"occupied")
        self.source.write_bytes(encode(fixture("bl_stock")))
        with self.assertRaises(ValueError):
            tool.build(self.source, "bl_stock", self.folder)

    def test_corrupt_metadata_and_deflate(self):
        for i in (8, 24, 32, 40, 48, 56, 72, 76, 88, 90, 95, 98, 104, 112,
                  120, 248, 272, 304, 320, 336+349520):
            data = self.body.copy()
            data[i] ^= 1
            with self.subTest(offset=i), self.assertRaises(ValueError):
                tool.parse(encode(data))
        for raw in (self.raw[:-2], self.raw+b"x", encode(bytes(4 << 20)), b"RSC8",
                    self.raw[:8] + bytes(8) + self.raw[16:]):
            with self.assertRaises((ValueError, zlib.error)):
                tool.parse(raw)

    def test_zip_rejects_traversal_collisions_bombs_and_different_ytds(self):
        path = self.folder / "source.zip"
        for name, data in (("../bad.ytd", self.raw), ("A.YTD", self.raw),
                           ("unrelated.ytd", self.raw[:-1]), ("bad.ytd", bytes(600000))):
            with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
                z.writestr("a.ytd", self.raw)
                z.writestr(name, data)
            with self.assertRaises(ValueError):
                tool.inspect(path)
        with zipfile.ZipFile(path, "w") as z:
            z.writestr("a.ytd", self.raw)
            z.writestr("optional/a+hi.ytd", self.raw)
        self.assertEqual(tool.inspect(path)["identical_members"], 2)


@unittest.skipUnless(os.getenv("BACKLOT_RSC8_TEMPLATE") and os.getenv("BACKLOT_PRIVATE_SETS"),
                     "requires private template ZIP and body-set directory")
class PrivateTests(unittest.TestCase):
    def test_private_sets(self):
        template = Path(os.environ["BACKLOT_RSC8_TEMPLATE"])
        sets = Path(os.environ["BACKLOT_PRIVATE_SETS"])
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            tool.build(template, "bl_private_check", folder)
            report = tool.build(template, "bl_private_ube", folder, sets/"UBE"/"hands-diffuse.dds")
            self.assertEqual(report["resource"]["dxgi"], 98)
            self.assertEqual(report["resource"]["mips"][0]["width"], 512)
            for i in (0, 1):
                root = sets / f"HIMBO{i}-TNG"
                result = tool.build(template, f"bl_private_foot{i}", folder, root / "feet-diffuse.dds")
                self.assertEqual(result["sources"]["dds_width"], 4096)
                self.assertEqual(result["resource"]["dxgi"], 98)
                path = root / "hands-diffuse.dds"
                with self.assertRaisesRegex(ValueError, "Unsupported 2048x1024"):
                    tool.build(template, f"bl_private_himbo{i}", folder, path)
                self.assertFalse((folder / f"bl_private_himbo{i}.ytd").exists())


if __name__ == "__main__":
    unittest.main()
