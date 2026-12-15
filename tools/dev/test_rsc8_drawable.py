"""Synthetic fixtures only. Run with python -B tools/dev/test_rsc8_drawable.py."""
from pathlib import Path
import struct
import tempfile
import unittest
import zipfile
import zlib

import rsc8_drawable as ydd
import rsc8_sleeve as sleeve


def encode(raw):
    stream = zlib.compressobj(wbits=-15)
    return (struct.pack("<4sIII", b"RSC8", 162, len(raw) | 10, 2)
            + stream.compress(raw) + stream.flush())


def fixture():
    raw = bytearray(8192)
    refs = {}

    def put(pos, fmt, *values):
        struct.pack_into("<" + fmt, raw, pos, *values)

    def ptr(pos, target):
        put(pos, "Q", ydd.BASE + target)

    def array(pos, target, count=1):
        ptr(pos, target)
        put(pos+8, "HH", count, count)

    ptr(8, 64)
    array(32, 80)
    put(80, "I", 987)
    array(48, 88)
    ptr(88, 96)
    ptr(112, 272)
    ptr(264, 304)
    put(304, "16s", b"fixture.#dd")
    put(128, "4f", .5, .5, 0, .5**.5)
    bounds = (0, 0, 0, 0, 1, 1, 0, 0)
    put(144, "8f", *bounds)
    array(288, 320, 2)
    for j in range(2):
        sh = 336 + j*800
        ptr(320 + j*8, sh)
        ptr(sh+8, sh+64)
        ptr(sh+16, sh+80)
        ptr(sh+24, sh+168)
        ptr(sh+32, sh+176)
        put(sh+176, "4BI", 2, 11, 0, 12, 61)
        for k in range(61):
            put(sh+184+8*k, "II", 0xc8e8c282 if not k else k, k*4 if k < 11 else 1)
        ptr(sh+80, sh+672)
        ptr(sh+712, sh+720)
        put(sh+720, "16s", b"test_check")
    for j in range(3):
        base = 2048 + j*1024
        ptr(176 + 8*j, base)
        array(base, base+16)
        m, g = base+24, base+128
        ptr(base+16, m)
        array(m+8, base+80)
        ptr(base+80, g)
        ptr(m+24, base+88)
        put(base+88, "8f", *bounds)
        ptr(m+32, base+120)
        put(base+120, "H", int(j != 0))
        ptr(m+40, base+122)
        put(base+122, "H", 1)
        put(m+48, "BB", 1, 1)
        put(g+44, "I", 1)
        vb, ib, layout = base+176, base+240, base+304
        data, idx = base+624, base+808
        for offset, buffer, start, stride in [(8, vb, data, 60), (16, ib, idx, 2)]:
            ptr(g+offset, buffer)
            put(buffer+8, "IH", 3, stride)
            ptr(buffer+24, start)
            ptr(buffer+48, base+816)
        ptr(vb+56, layout)
        for k, (off, width, fmt) in ydd.FIELDS.items():
            put(layout+k*4, "I", off*3)
            put(layout+208+k, "B", width)
            put(layout+260+k, "B", fmt)
        put(layout+312, "I", (3 << 10) | 241)
        put(data, "9f", 0,0,0, 1,0,0, 0,1,0)
        put(idx, "3H", 0,1,2)
        for k in range(3):
            put(data+60+4*k, "B", 255)
        refs[j] = (vb, data, idx, layout, m)
    return raw, refs


class TestDrawable(unittest.TestCase):
    def test_all_lods(self):
        result = ydd.inspect_ydd(encode(fixture()[0]))
        self.assertEqual(result["shaders"], ["test_check"]*2)
        self.assertEqual([x["shader"] for x in result["lods"]], [0, 1, 1])

    def test_bad_references_and_streams(self):
        raw, refs = fixture()
        for vb, data, idx, layout, m in refs.values():
            for offset, fmt, value in [
                (vb+24, "Q", 0x60000000), (vb+8, "I", 0xffffffff),
                (vb+12, "H", 59), (idx+4, "H", 3), (layout+312, "I", 0),
                (layout+260+29, "B", 0), (data+60, "B", 254), (data+84, "B", 1),
                (data, "f", float("nan")), (data+132, "f", float("inf")),
                (m+48, "B", 0), (m+96, "H", 2), (336+712, "Q", 1),
                (336+176, "B", 0), (336+188, "I", 100), (40, "H", 2), (128, "f", 5),
            ]:
                with self.subTest(offset=offset):
                    bad = raw.copy()
                    struct.pack_into("<"+fmt, bad, offset, value)
                    with self.assertRaises(ValueError):
                        ydd.inspect_ydd(encode(bad))

    def test_alternate_geometry_roundtrip(self):
        data = encode(fixture()[0])
        verts = [(xyz, (0, 0, 1), (1, 0, 0, -1), (0, 1), [255], [0])
                 for xyz in [(0, 0, 1), (1, 0, 1), (0, 1, 1)]]
        lods = [(verts, [1, 2, 0], [123])]*3
        new = sleeve.build(data, "s", "check", lods)
        report = ydd.inspect_ydd(new)
        self.assertEqual(report["key"], sleeve.joaat("s"))
        self.assertEqual(report["shaders"], ["check", "check"])
        for lod in report["lods"]:
            self.assertEqual(lod["palette"], (123,))
            self.assertEqual(lod["bounds"][2], 1)
        with self.assertRaises(ValueError):
            sleeve.build(data, "s", "check", lods[:2])
        with self.assertRaises(ValueError):
            sleeve.build(data, "s", "check", [(verts, [1, 2, 0]*2, [123])]*3)

    def test_container(self):
        data = encode(fixture()[0])
        for bad in (data[:-1], data+b"!", b"BAD!"+data[4:], data[:8]+b"\xff"*4+data[12:]):
            with self.assertRaises(ValueError):
                ydd.inspect_ydd(bad)
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)/"fixture.zip"
            with zipfile.ZipFile(path, "w") as archive:
                archive.writestr("../sample.ydd", data)
            self.assertEqual(len(ydd.inspect_file(path)), 1)
            self.assertEqual(list(path.parent.iterdir()), [path])


if __name__ == "__main__":
    unittest.main()
