"""Bounded, offline reader for single-drawable A2 YDDs with three skinned SoA LODs.

Only the documented subset decoded here is validated. Opaque engine metadata
is never executed. A successful report does not certify game compatibility.
"""
import argparse
import json
import math
from pathlib import Path
import struct
import sys
import zipfile
import zlib

LIMIT = 16 << 20
BASE = 0x50000000
# Semantic: byte offset per vertex, element width, DXGI format.
FIELDS = {0: (0, 12, 6), 4: (12, 4, 24), 8: (16, 4, 24),
          16: (20, 4, 28), 17: (24, 4, 28), 20: (28, 4, 30),
          21: (32, 4, 30), 24: (36, 4, 28), 25: (40, 4, 28),
          28: (44, 8, 16), 29: (52, 8, 16)}


def check(condition, message):
    if not condition:
        raise ValueError(message)


def inflate(data):
    check(16 < len(data) <= LIMIT, "file size")
    magic, version, flags, physical = struct.unpack_from("<4sIII", data)
    size = flags & ~0xF
    check((magic, version, flags & 15, physical) == (b"RSC8", 162, 10, 2),
          "unsupported RSC8 profile")
    check(0 < size <= LIMIT and size % 4096 == 0, "virtual size")
    stream = zlib.decompressobj(-15)
    raw = stream.decompress(data[16:], size + 1)
    check(stream.eof and not stream.unused_data and len(raw) == size, "deflate extent")
    return raw


class Reader:
    def __init__(self, raw):
        self.raw = raw
        self.ranges = []

    def read(self, pos, fmt="I"):
        check(0 <= pos <= len(self.raw) - struct.calcsize("<" + fmt), "read extent")
        return struct.unpack_from("<" + fmt, self.raw, pos)

    def ptr(self, at, size, align=8):
        pos = self.read(at, "Q")[0] - BASE
        check(64 <= pos <= len(self.raw) - size and pos % align == 0,
              f"pointer at {at:#x}")
        return pos

    def array(self, at, count, stride=8):
        check(self.read(at + 8, "HH") == (count, count), f"array at {at:#x}")
        return self.ptr(at, count * stride, stride)

    def string(self, at):
        start = self.ptr(at, 1, 1)
        end = self.raw.find(b"\0", start, start + 128)
        check(end > start and all(32 <= x < 127 for x in self.raw[start:end]), "resource name")
        return self.raw[start:end].decode("ascii")

    def shader(self, sh):
        self.ptr(sh + 8, 16)
        textures = self.ptr(sh + 16, 88)
        self.ptr(sh + 24, 8)
        header = self.ptr(sh + 32, 8 + 61 * 8)
        check(self.read(header, "4BI") == (2, 11, 0, 12, 61), "shader header")
        slots = {}
        for k in range(61):
            key, info = self.read(header + 8 + 8*k, "II")
            if info & 3:
                continue
            slot = (info >> 2) & 255
            check(slot < 11 and slot not in slots, "texture slot")
            at = textures + slot*8
            slots[slot] = None
            if self.read(at, "Q")[0]:
                slots[slot] = self.string(self.ptr(at, 48) + 40)
            if not slot:
                check(key == 0xc8e8c282, "diffuse parameter")
        check(len(slots) == 11 and slots[0], "diffuse reference")
        return slots[0]

    def buffer(self, obj, stride, limit):
        count, actual = self.read(obj + 8, "IH")
        check(3 <= count <= limit and actual == stride, "buffer count/stride")
        start = self.ptr(obj + 24, count * stride, 4)
        end = start + count * stride
        check(all(end <= a or start >= b for a, b in self.ranges), "buffer overlap")
        self.ranges.append((start, end))
        self.ptr(obj + 48, 16)
        return start, count

    def lod(self, at, shaders):
        model = self.ptr(self.array(self.ptr(at, 16), 1), 56)
        geom = self.ptr(self.array(model + 8, 1), 48)
        bounds = self.read(self.ptr(model + 24, 32), "8f")
        shader = self.read(self.ptr(model + 32, 2, 2), "H")[0]
        check(shader < len(shaders), "shader index")
        tags, skinned = self.read(model + 48, "BB")
        check(skinned == 1 and tags and self.read(geom + 44)[0] == tags, "palette count")
        palette = self.read(self.ptr(model + 40, tags*2, 2), f"{tags}H")
        check(len(set(palette)) == tags, "duplicate bone tag")
        vb, ib = self.ptr(geom + 8, 64), self.ptr(geom + 16, 64)
        v, n = self.buffer(vb, 60, 65535)
        i, count = self.buffer(ib, 2, 1000000)
        check(count % 3 == 0 and all(x < n for x, in struct.iter_unpack("<H", self.raw[i:i+2*count])),
              "triangle indices")
        layout = self.ptr(vb + 56, 316)
        check(self.read(layout + 312)[0] == (n << 10 | 241), "layout descriptor")
        for k in range(52):
            off, size, fmt = FIELDS.get(k, (0, 0, 0))
            check(self.read(layout + k*4)[0] == off*n and self.raw[layout+208+k] == size
                  and self.raw[layout+260+k] == fmt, f"semantic {k}")
        low, high = [math.inf]*3, [-math.inf]*3
        for j in range(n):
            for axis, x in enumerate(self.read(v + 12*j, "3f")):
                check(math.isfinite(x) and abs(x) <= 100, "position")
                low[axis], high[axis] = min(low[axis], x), max(high[axis], x)
            for off in (44, 52):
                check(all(math.isfinite(x) for x in self.read(v + off*n + j*8, "2f")), "uv")
            total = 0
            for off in (20, 24):
                total += sum(self.read(v + off*n + j*4, "4B"))
                check(max(self.read(v + (off+8)*n + j*4, "4B")) < tags, "palette index")
            check(total == 255, "skin weights")
        check(all(abs(a-b) < 1e-5 for a,b in zip(bounds, low+[0]+high+[0])), "model bounds")
        return dict(vertices=n, indices=count, bounds=bounds, palette=palette,
                    shader=shader, diffuse=shaders[shader], stride=60)

    def report(self):
        self.ptr(8, 16)
        key = self.read(self.array(32, 1, 4))[0]
        draw = self.ptr(self.array(48, 1), 176)
        group = self.ptr(draw + 16, 32)
        check(not self.read(draw + 24, "Q")[0] and not self.read(draw + 104, "Q")[0],
              "unsupported skeleton/LOD")
        table = self.array(group + 16, 2)
        shaders = [self.shader(self.ptr(table + j*8, 64)) for j in range(2)]
        lods = [self.lod(draw + offset, shaders) for offset in (80, 88, 96)]
        check(self.read(draw + 48, "8f") == lods[0]["bounds"], "drawable bounds")
        sphere = self.read(draw + 32, "4f")
        box = lods[0]["bounds"]
        expected = [(box[k] + box[k+4])/2 for k in range(3)] + [math.dist(box[:3], box[4:7])/2]
        check(sphere[3] > 0 and all(abs(x-y) < 1e-5 for x,y in zip(sphere, expected)), "sphere")
        return dict(name=self.string(draw + 168), key=key, sphere=sphere,
                    shaders=shaders, lods=lods)


def inspect_ydd(data):
    return Reader(inflate(data)).report()


def inspect_file(path):
    if path.suffix.lower() != ".zip":
        with path.open("rb") as stream:
            return [inspect_ydd(stream.read(LIMIT + 1))]
    check(path.stat().st_size <= LIMIT, "archive size")
    with zipfile.ZipFile(path) as archive:
        members = archive.infolist()
        check(len(members) <= 128 and len({x.filename.casefold() for x in members}) == len(members),
              "archive members")
        check(all(not x.flag_bits & 1 and x.compress_type in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED)
                  for x in members), "archive encoding")
        entries = [x for x in members if x.filename.lower().endswith(".ydd")]
        check(1 <= len(entries) <= 16 and sum(x.file_size for x in entries) <= LIMIT,
              "archive YDD count/size")
        reports = []
        for entry in entries:
            with archive.open(entry) as stream:
                reports.append(dict(entry=entry.filename, **inspect_ydd(stream.read(LIMIT+1))))
        return reports


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["inspect"])
    parser.add_argument("source", type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps({"drawables": inspect_file(args.source)}, allow_nan=False))
    except (ValueError, OSError, zipfile.BadZipFile, RuntimeError, zlib.error) as error:
        print(json.dumps({"error": str(error)}), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
