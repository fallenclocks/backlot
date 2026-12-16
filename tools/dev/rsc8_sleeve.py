"""Private offline layout experiment. Output retains template metadata and
must not be distributed. It references a separate diffuse texture by name.
"""
import argparse
import json
import math
from pathlib import Path
import re
import struct
import zipfile
import zlib

from rsc8_drawable import FIELDS, LIMIT, Reader, check, inflate, inspect_file, inspect_ydd


def joaat(name):
    value = 0
    for x in name.lower().encode("ascii"):
        value = ((value + x) * 1025) & 0xffffffff
        value ^= value >> 6
    value = (value * 9) & 0xffffffff
    return ((value ^ (value >> 11)) * 32769) & 0xffffffff


def packed(vec, w):
    check(len(vec) == 3 and abs(math.hypot(*vec)-1) < .01, "unit vector")
    return (w << 30) | sum(round((max(-1, min(1, x))+1)*511.5) << (10*i)
                            for i, x in enumerate(vec))


def encode_lod(vertices, indices, palette):
    n = len(vertices)
    check(n >= 3 and len(indices) >= 3 and len(indices) % 3 == 0
          and all(0 <= i < n for i in indices), "triangle topology")
    check(palette and len(set(palette)) == len(palette), "bone palette")
    streams = bytearray(n*60)
    for i, (pos, normal, tangent, uv, weights, joints) in enumerate(vertices):
        check(len(tangent) == 4 and tangent[3] in (-1, 1)
              and abs(sum(a*b for a,b in zip(normal, tangent[:3]))) < .02, "tangent")
        check(1 <= len(weights) == len(joints) <= 8 and sum(weights) == 255
              and all(0 <= j < len(palette) for j in joints), "skin")
        weights, joints = bytes(weights).ljust(8, b"\0"), bytes(joints).ljust(8, b"\0")
        fields = {0: struct.pack("<3f", *pos),
                  4: struct.pack("<I", packed(normal, 0)),
                  8: struct.pack("<I", packed(tangent[:3], 1 if tangent[3] > 0 else 3)),
                  16: weights[:4], 17: weights[4:], 20: joints[:4], 21: joints[4:],
                  24: b"\xff"*4, 25: b"\xff"*4,
                  28: struct.pack("<2f", *uv), 29: struct.pack("<2f", 1, 0)}
        for semantic, data in fields.items():
            off, size, _ = FIELDS[semantic]
            start = n*off+i*size
            streams[start:start+size] = data
    coords = list(zip(*struct.iter_unpack("<3f", streams[:12*n])))
    bounds = [min(x) for x in coords]+[0]+[max(x) for x in coords]+[0]
    return streams, struct.pack(f"<{len(indices)}H", *indices), bounds


def build(template_bytes, name, diffuse, lods):
    """Replace all three LODs with (vertices, flat indices, u16 palette) tuples.

    Vertices are (xyz, unit normal, signed tangent xyzw, uv, byte weights,
    local joint indices). No geometry, indices or palette padding is inherited.
    """
    check(re.fullmatch(r"[a-z0-9_]{1,17}", name) and
          re.fullmatch(r"[a-z0-9_]{1,22}", diffuse), "resource identifiers")
    check(len(lods) == 3, "three LODs required")
    r = Reader(inflate(template_bytes))
    original = r.report()
    check(joaat(name) != original["key"] and diffuse not in original["shaders"], "fresh keys")
    out = bytearray(r.raw)
    draw = r.ptr(r.ptr(48, 8), 176)
    writes = {}

    def write(at, data):
        end = at + len(data)
        if at in writes and writes[at] == data:
            return
        check(end <= len(out) and all(at >= p+len(v) or end <= p for p,v in writes.items()),
              "overlapping template fields")
        writes[at] = data
        out[at:end] = data

    def rename(at, text):
        size = len(r.string(at))
        check(len(text) <= size, "name capacity")
        write(r.ptr(at, size+1, 1), text.encode("ascii").ljust(size+1, b"\0"))

    write(r.ptr(32, 4, 4), struct.pack("<I", joaat(name)))
    rename(draw+168, name+".#dd")
    shaders = r.ptr(r.ptr(draw+16, 32)+16, 16)
    for j in range(2):
        shader = r.ptr(shaders+8*j, 64)
        rename(r.ptr(r.ptr(shader+16, 88), 48)+40, diffuse)
    for j, (verts, idx, palette) in enumerate(lods):
        old = original["lods"][j]
        n = len(verts)
        check(n <= old["vertices"] and len(idx) <= old["indices"]
              and len(palette) <= len(old["palette"]), f"LOD {j} capacity")
        streams, triangles, bounds = encode_lod(verts, idx, palette)
        model = r.ptr(r.ptr(r.ptr(draw+80+j*8, 16), 8), 56)
        geom = r.ptr(r.ptr(model+8, 8), 48)
        vb, ib = r.ptr(geom+8, 64), r.ptr(geom+16, 64)
        layout = r.ptr(vb+56, 316)
        for obj, count, data, capacity in [(vb, n, streams, old["vertices"]*60),
                                            (ib, len(idx), triangles, old["indices"]*2)]:
            write(obj+8, struct.pack("<I", count))
            write(r.ptr(obj+24, capacity, 4), data.ljust(capacity, b"\0"))
        for k, (off, _, _) in FIELDS.items():
            write(layout+4*k, struct.pack("<I", off*n))
        write(layout+312, struct.pack("<I", (n << 10) | 241))
        write(model+48, bytes([len(palette)]))
        write(geom+44, struct.pack("<I", len(palette)))
        cap = len(old["palette"])*2
        write(r.ptr(model+40, cap, 2), struct.pack(f"<{len(palette)}H", *palette).ljust(cap,b"\0"))
        write(r.ptr(model+24, 32), struct.pack("<8f", *bounds))
        if j == 0:
            write(draw+48, struct.pack("<8f", *bounds))
            center = [(bounds[k]+bounds[k+4])/2 for k in range(3)]
            write(draw+32, struct.pack("<4f", *center, math.dist(bounds[:3], bounds[4:7])/2))
    compressor = zlib.compressobj(wbits=-15)
    result = template_bytes[:16] + compressor.compress(out) + compressor.flush()
    report = inspect_ydd(result)
    check(report["key"] == joaat(name) and report["shaders"] == [diffuse]*2, "key readback")
    decoded = inflate(result)
    check(all(decoded[p:p+len(data)] == data for p,data in writes.items()), "payload readback")
    return result


def convert_bmesh(data, anchor, target, basis, bone_map):
    """Rigidly place a static skinned mesh and derive tangents from its UVs."""
    # The body exporter also uses the pair writer, which imports this module.
    import rsc8_body

    points, skins, faces = rsc8_body.parse(data, bone_map)

    def rotate(vector):
        return tuple(sum(a*b for a, b in zip(vector, row)) for row in zip(*basis))

    for i, (pos, normal, uv, tag) in points.items():
        offset = rotate(tuple(x-y for x, y in zip(pos, anchor)))
        points[i] = tuple(x+y for x, y in zip(target, offset)), rotate(normal), uv, tag
    # Preserve full resolution here. Only build() knows the template capacities.
    return rsc8_body.pack(points, skins, faces, (len(points), len(faces)*3, len(bone_map)))


def sleeve():
    """Place the control wrist at the distal end of the diagonal forearm frame."""
    import sleeve_control

    axis = (1/math.sqrt(3), -1/math.sqrt(3), -1/math.sqrt(3))
    across = (1/math.sqrt(2), 1/math.sqrt(2), 0)
    up = (1/math.sqrt(6), -1/math.sqrt(6), 2/math.sqrt(6))
    wrist = next(head for name, _, head, _, _ in sleeve_control.kit.RAGE9_BIPED_V1_SPEC
                 if name == "SKEL_L_Hand")
    target = tuple(x + .118*a for x, a in zip((.366, -.005, .188), axis))
    bone_map = {45509: 37873, 61163: 53675}  # Left upper arm and forearm
    return convert_bmesh(sleeve_control.sleeve(), wrist, target, (axis, across, up), bone_map)


def supports_sleeve(report, lods):
    return len(report["lods"]) == len(lods) == 3 and all(
        set(tags).issubset(record["palette"])
        for record, (_, _, tags) in zip(report["lods"], lods))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    args = parser.parse_args()
    reports = inspect_file(args.source)
    lods = [sleeve()] * 3
    selected = [x for x in reports if supports_sleeve(x, lods)]
    check(len(selected) == 1, "expected exactly one arm template")
    if "entry" in selected[0]:
        with zipfile.ZipFile(args.source) as archive, archive.open(selected[0]["entry"]) as stream:
            source = stream.read(LIMIT+1)
    else:
        with args.source.open("rb") as stream:
            source = stream.read(LIMIT+1)
    result = build(source, "bl_sleeve", "bl_checker", lods)
    folder = Path(".cache/rsc8-sleeve")
    folder.mkdir(parents=True, exist_ok=True)
    output = folder/"bl_sleeve.ydd"
    with output.open("xb") as stream:
        stream.write(result)
    print(json.dumps(dict(output=str(output), **inspect_ydd(result))))


if __name__ == "__main__":
    main()
