"""Convert one Skyrim SE skinned shape to an offline Backlot .bmesh v1 study."""

import argparse
import hashlib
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
# Explicit, lossy projection for known secondary bones. Unknown influences still fail.
HELPERS = {
    "NPC GenitalsBase [GenBase]": "SKEL_Pelvis",
    "NPC Genitals01 [Gen01]": "SKEL_Pelvis",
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


HAND_BONES = {name for name, target in BONES.items()
              if target.endswith("_Hand") or "_Finger" in target}


def bind_palette(binds, used, skeleton, scale, collapse, fit_hands):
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
    rest = {**external, **binds}
    corrections = {}
    if fit_hands:
        for source in used & HAND_BONES & external.keys():
            # Carry the vertex from mesh rest through the local joint into target rest.
            corrections[source] = external[source] @ np.linalg.inv(binds[source])
            rest[source] = external[source]
    if scale is None:
        require(PELVIS in rest and rest[PELVIS][2, 3] > 0,
                "need a positive pelvis height, --skeleton or --meters-per-unit")
        scale = .95 / rest[PELVIS][2, 3]
    require(np.isfinite(scale) and np.finfo(np.float32).tiny <= scale <= np.finfo(np.float32).max,
            "invalid meters per unit")
    palette, errors, reference = [], {}, {}
    for target in targets:
        source = primary[target]
        require(source in rest, f"no bind pivot for {source}")
        pivot = scale * (AXES @ rest[source][:3, 3])
        palette.append((ids[target], kit._translation_inv_bind_col_major(pivot)))
        if source in external and source in binds:
            reference[target] = scale * (AXES @ external[source][:3, 3])
            gap = external[source][:3, 3] - binds[source][:3, 3]
            errors[target] = float(np.linalg.norm(gap) * scale)
    return mapping, targets, palette, float(scale), errors, reference, corrections


def fit_vertices(bones, indices, weights, corrections, pos, normals):
    # Blend the per-joint bind changes before collapsing helper weights. Unaffected
    # joints contribute identity, including forearms at a mixed wrist seam.
    table = np.repeat(np.eye(4)[None, :3], len(bones), axis=0)
    for source, change in corrections.items():
        table[bones.index(source)] = change[:3]
    # Zero-weight padding can contain arbitrary indices in SSE.
    slots = np.where(weights > 0, indices, 0)
    affine = np.einsum("vk,vkij->vij", weights, table[slots])
    linear = affine[:, :, :3]
    require(np.isfinite(affine).all() and (np.linalg.det(linear) > 1e-10).all(),
            "singular or reflected hand bind correction")
    fitted = np.einsum("vij,vj->vi", linear, pos) + affine[:, :, 3]
    if normals is not None:
        normals = np.einsum("vji,vj->vi", np.linalg.inv(linear), normals)
    return fitted, normals, linear


def guard_hand_faces(source, fitted, linear, faces, preview=None):
    """Limit folds caused by different bind corrections at adjacent vertices.

    Compare signed area to the face transformed with constant (mean) weights,
    so ordinary hand rotation and uniform scale never trigger the guard.
    """
    mean = (linear[faces[:, 0]] + linear[faces[:, 1]] + linear[faces[:, 2]]) / 3
    a, b, c = source[faces].transpose(1, 0, 2)
    ref = np.cross(np.einsum("fij,fj->fi", mean, b - a),
                   np.einsum("fij,fj->fi", mean, c - a))
    area = np.linalg.norm(ref, axis=1)
    direction = ref / np.maximum(area[:, None], 1e-20)
    moved = np.zeros(len(source), dtype=bool)
    adjusted = fitted.copy()
    # Project only faces below 8% of reference area toward 12%. The margin
    # lets neighboring constraints settle without changing weights or topology.
    for iteration in range(65):
        a, b, c = adjusted[faces].transpose(1, 0, 2)
        signed = np.sum(np.cross(b - a, c - a) * direction, axis=1)
        bad = signed < .08 * area
        if not iteration:
            initial = int(bad.sum())
            if preview is not None:
                preview["guarded"] = np.flatnonzero(bad)
        if not bad.any():
            return adjusted, moved, initial
        require(iteration < 64, "hand fitting could not preserve face orientation")
        if not iteration:
            # UV seam duplicates receive the same displacement.
            group = np.unique(source, axis=0, return_inverse=True)[1].ravel()
        corners = faces[bad]
        points = adjusted[corners]
        gradient = np.cross(points[:, [1, 2, 0]] - points[:, [2, 0, 1]], direction[bad, None])
        denom = np.sum(gradient ** 2, axis=(1, 2))
        require((denom > 0).all(), "collapsed hand face")
        step = (.12 * area[bad] - signed[bad]) / denom
        delta = np.zeros_like(source)
        np.add.at(delta, group[corners], gradient * step[:, None, None])
        count = np.bincount(group[corners].ravel(), minlength=len(source))
        adjusted += (delta / np.maximum(1, count[:, None]))[group]
        moved |= count[group] > 0


def surface(pos, faces, normals, drop_degenerate, subset=None):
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
    checked = lengths if subset is None else lengths[subset]
    require((checked > 0).all(), "undefined vertex normal")
    return faces, normals / np.where(lengths > 0, lengths, 1.)[:, None], dropped


def convert(nif_bytes, shape=None, meters_per_unit=None, skeleton=None, tri=None,
            morph_map=None, collapse=False, drop_degenerate=False, osd=None, fit_hands=True,
            expect_slider_pair=None, hand_preview=None):
    name, world, binds, geo = Nif(nif_bytes).mesh(shape)
    pos, uv, normals, weights, indices, faces = geo
    bones = list(binds)
    used = {bones[i] for i in np.unique(indices[weights > 0])}
    mapping, targets, palette, scale, errors, reference, corrections = bind_palette(
        binds, used, skeleton, meters_per_unit, collapse, fit_hands)
    weights /= weights.sum(axis=1)[:, None]
    pos = pos @ world[:3, :3].T + world[:3, 3]
    if normals is not None:
        normals = normals @ world[:3, :3].T
    hand_linear = None
    guarded_faces = 0
    adjustment_mm = 0.
    if corrections:
        fitted, normals, hand_linear = fit_vertices(bones, indices, weights, corrections, pos, normals)
        if hand_preview is not None:
            require(not drop_degenerate, "preview requires stable face IDs")
            hand_preview.update(source=pos @ AXES.T * scale, weighted=fitted @ AXES.T * scale)
        pos, moved, guarded_faces = guard_hand_faces(pos, fitted, hand_linear, faces, hand_preview)
        if guarded_faces:
            adjustment_mm = float(np.linalg.norm(pos - fitted, axis=1).max() * scale * 1000)
            if normals is not None:
                # Refresh the local normal field where the surface changed.
                changed = np.unique(faces[moved[faces].any(axis=1)])
                _, geometric, _ = surface(pos, faces, None, drop_degenerate, changed)
                normals[changed] = geometric[changed]
    pos = pos @ AXES.T * scale
    normal_source = "area weighted" if normals is None else "packed"
    faces, normals, dropped = surface(pos, faces, None if normals is None else normals @ AXES.T,
                                      drop_degenerate)

    lookup = {target: i for i, target in enumerate(targets)}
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
    require(expect_slider_pair is None or tri is not None or osd is not None,
            "--expect-slider-pair requires --tri or --osd")
    pair = None
    sliders, morphs = [], []
    if tri is not None or osd is not None:
        reader, data = (read_tri, tri) if tri is not None else (read_osd, osd)
        sliders, selected = reader(data, name, len(pos), morph_map)
        # Pin the exact reviewed inputs. Neither sparse format identifies its base geometry.
        digest = hashlib.sha256(b"TRIP" if tri is not None else b"OSD1")
        digest.update(hashlib.sha256(nif_bytes).digest())
        digest.update(hashlib.sha256(data).digest())
        digest.update(name.encode("utf-8"))
        pair = digest.hexdigest()
        require(expect_slider_pair is None or pair == expect_slider_pair.lower(),
                "slider pair mismatch: check NIF, shape and slider file against the reviewed pair")
        for key, (ids, offsets) in selected.items():
            # Position offsets have no authored normal corrections.
            vectors = offsets @ world[:3, :3].T
            if hand_linear is not None:
                vectors = np.einsum("vij,vj->vi", hand_linear[ids], vectors)
            vectors = vectors @ AXES.T * scale
            deltas = [(int(i), d, (0., 0., 0.)) for i, d in zip(ids, vectors)]
            morphs.append((morph_map[key], deltas))

    raw = kit.export_bmesh_bytes(palette, vertices, faces.ravel(), morphs)
    require(len(raw) <= MAX_BYTES, "output exceeds .bmesh limit")
    decoded = kit.decode_bmesh_bytes(raw)
    # Measure what the reader actually sees, including f32 quantization.
    exported = {bone_id: -np.array(matrix[12:15]) for bone_id, matrix in decoded["bones"]}
    canonical = kit.RAGE9_BIPED_V1_EXTENDED_BONE_IDS
    residual = {k: float(np.linalg.norm(exported[canonical[k]] - point))
                for k, point in reference.items()}
    report = {
        "status": "offline-only", "shape": name, "meters_per_unit": scale,
        "vertices": decoded["vertex_count"], "triangles": decoded["index_count"] // 3,
        "dropped_faces": dropped, "unused_vertices": len(pos) - len(np.unique(faces)),
        "hand_faces_guarded": guarded_faces, "max_hand_adjustment_mm": adjustment_mm,
        "fitted_hand_bones": sorted(BONES[k] for k in corrections),
        "source_pivot_error_m": errors,
        "max_source_pivot_error_mm": max(errors.values()) * 1000 if errors else None,
        "max_xp32_pivot_error_mm": max(residual.values()) * 1000 if residual else None,
        "normals": normal_source, "palette": targets, "xp32_pivot_error_m": residual,
        "collapsed_bones": {k: mapping[k] for k in sorted(used & HELPERS.keys())},
        "vertices_with_collapsed_weights": int(np.count_nonzero(projected)),
        "mean_collapsed_weight": float(projected.mean()),
        "mapped_deltas": {key: len(deltas) for key, deltas in morphs},
        "position_sliders": sliders if tri is not None else [],
        "osd_candidates": sliders if osd is not None else [],
        "mapped_morphs": morph_map,
        "slider_pair_sha256": pair,
        "slider_pair_checked": expect_slider_pair is not None,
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
    parser.add_argument("--skeleton", type=Path, help="fit hands and compare pivots against a skeleton NIF")
    parser.add_argument("--keep-source-hands", action="store_true", help="compare without fitting hands")
    parser.add_argument("--meters-per-unit", type=float, help="default: scale pelvis to 0.95 m")
    parser.add_argument("--collapse", action="store_true", help="merge known helpers into main bones")
    parser.add_argument("--drop-degenerate", action="store_true",
                        help="omit zero-area faces without renumbering vertices")
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--tri", type=Path, help="matching RaceMenu TRIP morph file")
    source.add_argument("--osd", type=Path, help="matching BodySlide v1 datasets")
    parser.add_argument("--morph", action="append", default=[], metavar="SLIDER=CHANNEL")
    parser.add_argument("--expect-slider-pair", metavar="SHA256",
                        help="require the exact NIF, shape and slider source reviewed earlier")
    parser.add_argument("--save-settings", type=Path, help="new private JSON file for skyrim_recipe.py")
    args = parser.parse_args()
    try:
        mapping = dict(item.split("=", 1) for item in args.morph)
        require(len(mapping) == len(args.morph), "duplicate source slider")
        paths = dict(mesh=args.nif, skeleton=args.skeleton, tri=args.tri, osd=args.osd)
        inputs = {role: read_file(path) for role, path in paths.items() if path}
        flags = dict(collapse=args.collapse, drop_degenerate=args.drop_degenerate,
                     fit_hands=not args.keep_source_hands)
        mesh = inputs.pop("mesh")
        raw, report = convert(
            mesh, shape=args.shape, meters_per_unit=args.meters_per_unit,
            expect_slider_pair=args.expect_slider_pair, morph_map=mapping, **inputs, **flags,
        )
        output = json.dumps(report, indent=2, allow_nan=False)
        if args.save_settings:
            import skyrim_recipe as recipe
            sources = {role: recipe.source(paths[role], data) for role, data in inputs.items()}
            sources["mesh"] = recipe.source(args.nif, mesh)
            recipe.save(args.save_settings, recipe.settings(sources, report, {"mesh": raw}, **flags))
        if args.out:
            require(args.out.suffix.lower() == ".bmesh", "expected .bmesh output")
            with args.out.open("xb") as stream:
                stream.write(raw)
        print(output)
    except (OSError, ValueError, OverflowError, np.linalg.LinAlgError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
