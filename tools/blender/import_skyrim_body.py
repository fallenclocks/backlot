"""Convert one Skyrim SE skinned shape to an offline Backlot .bmesh v1 study."""

import argparse
import json
from pathlib import Path

import numpy as np

import backlot_body_kit as kit
from skyrim_nif import MAX_BYTES, Nif, read_osd, read_tri, require


# Same basis and torso chain as the named HKX importer. No fabricated Spine2 weights.
AXES = np.diag([-1., -1., 1.])
PELVIS = "NPC Pelvis [Pelv]"
BONES = {
    "NPC Root [Root]": "SKEL_ROOT",
    PELVIS: "SKEL_Pelvis",
    "NPC Spine [Spn0]": "SKEL_Spine0",
    "NPC Spine1 [Spn1]": "SKEL_Spine1",
    "NPC Spine2 [Spn2]": "SKEL_Spine3",
    "NPC Neck [Neck]": "SKEL_Neck_1",
    "NPC Head [Head]": "SKEL_Head",
}
# Explicit, lossy projection for known 3BA helpers. Unknown influences still fail.
HELPERS = {
    "NPC Anus Deep2": "SKEL_Pelvis", "VaginaDeep1": "SKEL_Pelvis",
    "NPC Belly": "SKEL_Spine0", "Clitoral1": "SKEL_Pelvis", "VaginaB1": "SKEL_Pelvis",
}
for side in "LR":
    for part, tag in (("Clavicle", "Clv"), ("UpperArm", "Uar"), ("Forearm", "Lar"),
                      ("Hand", "Hnd"), ("Thigh", "Thg"), ("Calf", "Clf"), ("Foot", "ft ")):
        BONES[f"NPC {side} {part} [{side}{tag}]"] = f"SKEL_{side}_{part}"
    for finger in range(5):
        for joint in range(3):
            num = f"{finger}{joint}"
            BONES[f"NPC {side} Finger{num} [{side}F{num}]"] = f"SKEL_{side}_Finger{num}"
    for j in (1, 2):
        HELPERS[f"NPC {side} UpperarmTwist{j} [{side}Ut{j}]"] = f"SKEL_{side}_UpperArm"
        HELPERS[f"NPC {side} ForearmTwist{j} [{side}Lt{j}]"] = f"SKEL_{side}_Forearm"
    for j in (1, 2, 3):
        HELPERS[f"{side} Breast0{j}"] = "SKEL_Spine3"
    for part in ("FrontThigh", "RearThigh"):
        HELPERS[f"NPC {side} {part}"] = f"SKEL_{side}_Thigh"
    HELPERS[f"NPC {side} RearCalf [{side}rClf]"] = f"SKEL_{side}_Calf"
    HELPERS[f"NPC {side} Toe0 [{side}Toe]"] = f"SKEL_{side}_Foot"
    for suffix in (" Butt", " Pussy02", "B Anus2", "T Anus2"):
        HELPERS[f"NPC {side}{suffix}"] = "SKEL_Pelvis"


def bind_palette(pivots, used, skeleton, scale, collapse):
    mapping = dict(BONES)
    if collapse:
        mapping.update(HELPERS)
    unknown = sorted(used - mapping.keys())
    hint = " (use --collapse for known helpers)" if not collapse and used & HELPERS.keys() else ""
    require(not unknown, f"unmapped weighted bones: {unknown}{hint}")
    ids = kit.RAGE9_BIPED_V1_EXTENDED_BONE_IDS
    targets = sorted({mapping[k] for k in used}, key=ids.get)
    primary = {target: src for src, target in BONES.items()}
    wanted = {primary[k] for k in targets}
    external = {}
    if skeleton is not None:
        external = Nif(skeleton).skeleton(wanted | {PELVIS})
        require(wanted <= external.keys(), f"missing XP32 bones: {sorted(wanted - external.keys())}")
    # The mesh's inverse binds remain authoritative, even with an external rig.
    rest = {**external, **pivots}
    if scale is None:
        require(PELVIS in rest and rest[PELVIS][2] > 0,
                "need a positive pelvis height, --skeleton or --meters-per-unit")
        scale = .95 / rest[PELVIS][2]
    require(np.isfinite(scale) and np.finfo(np.float32).tiny <= scale <= np.finfo(np.float32).max,
            "invalid meters per unit")
    palette, errors = [], {}
    for target in targets:
        source = primary[target]
        require(source in rest, f"no bind pivot for {source}")
        pivot = scale * (AXES @ rest[source])
        palette.append((ids[target], kit._translation_inv_bind_col_major(pivot)))
        if source in external and source in pivots:
            errors[target] = float(np.linalg.norm(external[source] - pivots[source]) * scale)
    return mapping, targets, palette, float(scale), errors


def surface(pos, faces, normals, drop_degenerate):
    a, b, c = pos[faces].transpose(1, 0, 2)
    cross = np.cross(b - a, c - a)
    keep = np.any(cross != 0, axis=1)
    dropped = int((~keep).sum())
    if dropped:
        require(drop_degenerate and keep.any(),
                f"{dropped} zero-area faces (use --drop-degenerate if appropriate)")
        # Keep original vertex indices for skinning and TRIP compatibility.
        faces, cross = faces[keep], cross[keep]
    if normals is None:
        normals = np.zeros_like(pos)
        for corner in range(3):
            np.add.at(normals, faces[:, corner], cross)
    lengths = np.linalg.norm(normals, axis=1)
    require((lengths > 0).all(), "undefined vertex normal")
    return faces, normals / lengths[:, None], dropped


def convert(nif_bytes, shape=None, meters_per_unit=None, skeleton=None, tri=None,
            morph_map=None, collapse=False, drop_degenerate=False, osd=None):
    name, world, pivots, geo = Nif(nif_bytes).mesh(shape)
    pos, uv, normals, weights, indices, faces = geo
    bones = list(pivots)
    used = {bones[i] for i in np.unique(indices[weights > 0])}
    mapping, targets, palette, scale, errors = bind_palette(
        pivots, used, skeleton, meters_per_unit, collapse)
    linear = scale * AXES @ world[:3, :3]
    pos = pos @ linear.T + scale * (AXES @ world[:3, 3])
    normal_source = "area weighted" if normals is None else "packed"
    faces, normals, dropped = surface(pos, faces, None if normals is None else normals @ linear.T,
                                      drop_degenerate)

    lookup = {target: i for i, target in enumerate(targets)}
    weights /= weights.sum(axis=1)[:, None]
    vertices = []
    projected = np.zeros(len(pos))
    for i, point in enumerate(pos):
        merged = {}
        for index, weight in zip(indices[i], weights[i]):
            if weight > 0:
                source = bones[index]
                slot = lookup[mapping[source]]
                merged[slot] = merged.get(slot, 0.) + weight
                if source in HELPERS:
                    projected[i] += weight
        slots = sorted(merged, key=lambda k: (-merged[k], k))
        mask = kit.deform_region_mask_for_bone(targets[slots[0]])
        vertices.append(dict(pos=point, normal=normals[i], uv=uv[i], region_mask=mask,
                             material_id=kit.MAT_LIMBS if mask == kit.DEFORM_REGION_LIMB else kit.MAT_SKIN,
                             bone_ids=slots + [0] * (4 - len(slots)),
                             bone_weights=[merged[k] for k in slots] + [0.] * (4 - len(slots))))

    morph_map = morph_map or {}
    channels = set(morph_map.values())
    require(len(channels) == len(morph_map) and channels <= set(kit.MORPH_CHANNELS),
            "expected distinct canonical morph channels")
    require(tri is None or osd is None, "choose only one morph source")
    require(not morph_map or tri is not None or osd is not None, "mapped morphs require --tri or --osd")
    sliders, morphs = [], []
    if tri is not None or osd is not None:
        reader, data = (read_tri, tri) if tri is not None else (read_osd, osd)
        sliders, selected = reader(data, name, len(pos), morph_map)
        for key, (ids, offsets) in selected.items():
            # Position offsets have no authored normal corrections.
            deltas = [(int(i), d, (0., 0., 0.)) for i, d in zip(ids, offsets @ linear.T)]
            morphs.append((morph_map[key], deltas))

    raw = kit.export_bmesh_bytes(palette, vertices, faces.ravel(), morphs)
    require(len(raw) <= MAX_BYTES, "output exceeds .bmesh limit")
    decoded = kit.decode_bmesh_bytes(raw)
    report = {
        "status": "offline-only", "shape": name, "meters_per_unit": scale,
        "vertices": decoded["vertex_count"], "triangles": decoded["index_count"] // 3,
        "dropped_faces": dropped, "unused_vertices": len(pos) - len(np.unique(faces)),
        "max_xp32_pivot_error_mm": max(errors.values()) * 1000 if errors else None,
        "normals": normal_source, "palette": targets, "xp32_pivot_error_m": errors,
        "collapsed_bones": {k: mapping[k] for k in sorted(used & HELPERS.keys())},
        "vertices_with_collapsed_weights": int(np.count_nonzero(projected)),
        "mean_collapsed_weight": float(projected.mean()),
        "mapped_deltas": {key: len(deltas) for key, deltas in morphs},
        "position_sliders": sliders if tri is not None else [],
        "osd_candidates": sliders if osd is not None else [],
        "mapped_morphs": morph_map,
        "missing_channels": [k for k in kit.MORPH_CHANNELS if k not in channels],
    }
    return raw, report


def read_file(path):
    if path is None:
        return None
    with path.open("rb") as stream:
        return stream.read(MAX_BYTES + 1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("nif", type=Path)
    parser.add_argument("--out", type=Path, help="create a new .bmesh (default: report only)")
    parser.add_argument("--shape", help="exact BSTriShape name, required if ambiguous")
    parser.add_argument("--skeleton", type=Path, help="XP32 NIF for bind comparison")
    parser.add_argument("--meters-per-unit", type=float, help="default: scale pelvis to 0.95 m")
    parser.add_argument("--collapse", action="store_true", help="merge known helpers into main bones")
    parser.add_argument("--drop-degenerate", action="store_true",
                        help="omit zero-area faces without renumbering vertices")
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--tri", type=Path, help="matching RaceMenu TRIP morph file")
    source.add_argument("--osd", type=Path, help="matching BodySlide v1 datasets")
    parser.add_argument("--morph", action="append", default=[], metavar="SLIDER=CHANNEL")
    args = parser.parse_args()
    try:
        mapping = dict(item.split("=", 1) for item in args.morph)
        require(len(mapping) == len(args.morph), "duplicate source slider")
        raw, report = convert(
            read_file(args.nif), shape=args.shape, meters_per_unit=args.meters_per_unit,
            skeleton=read_file(args.skeleton), tri=read_file(args.tri), osd=read_file(args.osd),
            morph_map=mapping, collapse=args.collapse, drop_degenerate=args.drop_degenerate,
        )
        output = json.dumps(report, indent=2, allow_nan=False)
        if args.out:
            require(args.out.suffix.lower() == ".bmesh", "expected .bmesh output")
            with args.out.open("xb") as stream:
                stream.write(raw)
        print(output)
    except (OSError, ValueError, OverflowError, np.linalg.LinAlgError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
