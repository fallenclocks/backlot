"""Generate the original left sleeve control without Blender or game files."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import struct
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "blender"))
import backlot_body_kit as kit


def sleeve():
    heads = {name: head for name, _, head, _, _ in kit.RAGE9_BIPED_V1_SPEC}
    bones = ("SKEL_L_UpperArm", "SKEL_L_Forearm")
    palette = [(kit.resolve_bmesh_bone_id(name), kit._translation_inv_bind_col_major(heads[name]))
               for name in bones]
    shoulder, elbow, wrist = (heads[name] for name in (*bones, "SKEL_L_Hand"))
    vertices, indices = [], []
    sides = 16
    # Signed fraction of each segment from elbow, radius, forearm influence.
    rings = [(-1, .074, 0), (-.3, .066, 0), (0, .066, .5),
             (.3, .061, 1), (.8, .053, 1), (.86, .078, 1), (1, .078, 1)]
    for row, (t, radius, weight) in enumerate(rings):
        end = shoulder if t < 0 else wrist
        x, y, z = (a + abs(t) * (b - a) for a, b in zip(elbow, end))
        for col in range(sides + 1):
            angle = math.tau * (col % sides) / sides
            c, s = math.cos(angle), math.sin(angle)
            # Prominent dorsal tab on the flared cuff.
            r = radius + (.036 if t >= .86 and col == 4 else 0)
            i = len(vertices)
            vertices.append(dict(pos=(x, y + r*c, z + r*s), normal=(0, c, s),
                                 uv=(col / sides, (t + 1) / 2), bone_ids=(0, 1, 0, 0),
                                 bone_weights=(1 - weight, weight, 0, 0),
                                 region_mask=kit.DEFORM_REGION_LIMB, material_id=0))
            if row and col:
                j = i - sides - 1
                indices.extend((j - 1, j, i, j - 1, i, i - 1))
    return kit.export_bmesh_bytes(palette, vertices, indices, material_count=1)


def checker():
    # One solid RGB565 endpoint per 4x4 BC1 block, all selectors zero.
    blocks = b"".join(struct.pack("<HHI", 0x07FF if (x+y) % 2 else 0xF800, 0, 0)
                      for y in range(8) for x in range(8))
    header = bytearray(128)
    struct.pack_into("<4s7I", header, 0, b"DDS ", 124, 0x81007, 32, 32, len(blocks), 0, 1)
    struct.pack_into("<II4s", header, 76, 32, 4, b"DXT1")
    struct.pack_into("<I", header, 108, 0x1000)
    return bytes(header) + blocks


def build(directory):
    files = {"sleeve.bmesh": sleeve(), "checker.dds": checker()}
    manifest = dict(id="backlot.left-sleeve", version=1, mesh="sleeve.bmesh",
                    material_id=0, diffuse="checker.dds",
                    sha256={k: hashlib.sha256(v).hexdigest() for k, v in files.items()})
    directory.mkdir(parents=True, exist_ok=False)
    for name, data in files.items():
        (directory / name).write_bytes(data)
    (directory / "control.json").write_bytes((json.dumps(manifest, indent=2) + "\n").encode())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    build(parser.parse_args().directory)
