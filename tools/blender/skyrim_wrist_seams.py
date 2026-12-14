"""Offline wrist seam replay for separate Skyrim SE body and hand NIFs."""

import argparse
import hashlib
import json
from itertools import product
from pathlib import Path

import numpy as np

import import_skyrim_body as importer
from skyrim_hand_motion import rotation, unit
from skyrim_nif import Nif, require


# Correspondence and numerical noise are separate diagnostic tolerances in mm.
MATCH_MM = 0.25
NOISE_MM = 0.001
WRIST = ("Forearm", "Hand")


def _boundary_neighbors(group, faces):
    triangles = group[faces]
    edges = np.concatenate([triangles[:, [0, 1]], triangles[:, [1, 2]], triangles[:, [2, 0]]])
    _, first, counts = np.unique(np.sort(edges, axis=1), axis=0, return_index=True,
                                 return_counts=True)
    directed = set()
    neighbors = {}
    for a, b in edges[first[counts == 1]]:
        directed.add((a, b))
        neighbors.setdefault(a, set()).add(b)
        neighbors.setdefault(b, set()).add(a)
    return neighbors, directed


def _boundary_groups(points, uv, weights, slots, faces):
    # Some exporters round the two copies of a split vertex differently.
    # Reconcile only opposing boundary edges with a shared tip, for incidence
    # alone. Never move a vertex or coalesce adjacent points of a seam.
    referenced = np.unique(faces)
    _, first, inverse = np.unique(points[referenced], axis=0, return_index=True, return_inverse=True)
    first = referenced[first]
    group = np.full(len(points), -1, dtype=int)
    group[referenced] = inverse.ravel()
    neighbors, directed = _boundary_neighbors(group, faces)
    mates = {}
    for ends in neighbors.values():
        if len(ends) != 2:
            continue
        a, b = sorted(ends)
        if b in neighbors[a] or len(neighbors[a]) != 2 or len(neighbors[b]) != 2:
            continue
        if any(((end, a) in directed) == ((end, b) in directed)
               for end in neighbors[a] & neighbors[b]):
            continue
        i, j = first[a], first[b]
        gap = np.linalg.norm(points[i] - points[j]) * 1000
        # A doubled interior edge strip can have larger rounding errors.
        # It must close on both ends and carry the same UV and skin data.
        interior = (neighbors[a] == neighbors[b] and uv is not None
                    and np.array_equal(uv[i], uv[j]) and gap <= 0.015)
        if ((gap <= NOISE_MM or interior) and np.array_equal(weights[i], weights[j])
                and np.array_equal(slots[i], slots[j])):
            require(mates.get(a, b) == b and mates.get(b, a) == a, "ambiguous split edges")
            mates[a], mates[b] = b, a
    if mates:
        merged = np.arange(len(first))
        for a, b in mates.items():
            merged[a] = min(a, b)
        group[referenced] = merged[group[referenced]]
        require((np.diff(np.sort(group[faces], axis=1), axis=1) != 0).all(),
                "collapsed split edge")
        neighbors, _ = _boundary_neighbors(group, faces)
    return group, neighbors


def _source(data, shape, scale, joints, retained, *, body):
    _, world, binds, (pos, uv, _, weights, slots, faces) = Nif(data).mesh(shape)
    if retained is not None:
        # The exporter preserves vertex numbering but may drop triangles.
        faces = np.asarray(retained)
        require(faces.ndim in (1, 2) and (faces.ndim == 1 or faces.shape[1] == 3)
                and faces.dtype.kind in "iu" and faces.size and faces.size % 3 == 0
                and faces.min() >= 0 and faces.max() < len(pos), "invalid retained triangles")
        faces = faces.reshape(-1, 3)
    points = (pos @ world[:3, :3].T + world[:3, 3]) @ importer.AXES.T * scale
    require(np.isfinite(points).all(), "invalid source rest position")
    group, neighbors = _boundary_groups(points, uv, weights, slots, faces)

    copies = {key: [] for key in neighbors}
    referenced = np.unique(faces)
    for i in referenced:
        if group[i] in copies:
            copies[group[i]].append(int(i))

    mapping = importer.BONES | importer.HELPERS
    names = list(binds)
    targets = [mapping.get(name) for name in names]
    used_slots = np.unique(slots[referenced][weights[referenced] > 0])
    sources = {names[i] for i in used_slots}
    if body:
        require(importer.PELVIS in sources, "body must have a weighted pelvis")
    else:
        require(importer.PELVIS not in sources, "separate part cannot have weighted pelvis")
        required = ("Hand", "Finger10", "Finger40") if joints == WRIST else (joints[1],)
        missing = {f"SKEL_{side}_{name}" for side in "LR" for name in required}
        weighted_targets = {targets[i] for i in used_slots if targets[i] is not None}
        missing.difference_update(weighted_targets)
        require(not missing, f"part missing weighted joints: {sorted(missing)}")
        # A combined hand/foot shape may contain both valid pairs of rings.
        # Inspect positive weights on retained vertices, including mapped helpers.
        opposite = (("Thigh", "Calf", "Foot") if joints == WRIST else
                    ("Clavicle", "UpperArm", "Forearm", "Hand", "Finger"))
        mixed = sorted(name for name in weighted_targets if name.split("_")[-1].startswith(opposite))
        require(not mixed, f"part has opposite limb weights: {mixed}")
    rings = {}
    for side in "LR":
        proximal, distal = (f"SKEL_{side}_{joint}" for joint in joints)
        label = f"{side} {joints[1]} boundary"
        # A ring needs some proximal influence. This excludes detached
        # distal details such as toenails, including those mapped to Foot.
        proximal_slots = [i for i, name in enumerate(targets) if name == proximal]
        weighted = ((weights > 0) & np.isin(slots, proximal_slots)).any(axis=1)
        seeds = set(group[referenced[weighted[referenced]]]) & neighbors.keys()
        require(seeds, f"missing {label}")
        ring = []
        current, previous = min(seeds), None
        while True:
            require(len(neighbors[current]) == 2 and current not in neighbors[current],
                    f"branched or degenerate {label}")
            ring.append(copies[current])
            require(len(ring) <= 1024, f"oversized {label}")
            seeds.discard(current)
            previous, current = current, min(neighbors[current] - {previous})
            if current == group[ring[0][0]]:
                break
        require(not seeds and len(ring) >= 3, f"expected one closed {label}")
        indices = np.concatenate(ring)
        used = np.unique(slots[indices][weights[indices] > 0])
        require(all(targets[i] in (proximal, distal) for i in used), f"mixed influences on {label}")
        rings[side] = ring
    return points, rings


def _ring_positions(points, rows):
    # Exact duplicates already belong to one incidence group. Keep each
    # distinct rounded position so any copy can expose a competing match.
    positions, first = np.unique(points[np.concatenate(rows)], axis=0, return_index=True)
    groups = np.repeat(np.arange(len(rows)), [len(row) for row in rows])
    return positions, groups[first]


def _match(body, part, joints):
    a, body_rings = body
    b, part_rings = part
    result = {}
    for side in "LR":
        left, right = body_rings[side], part_rings[side]
        label = f"{side} {joints[1]} boundary"
        n = len(left)
        require(n == len(right), f"{label} count mismatch: {n} vs {len(right)}")
        p, body_group = _ring_positions(a, left)
        q, part_group = _ring_positions(b, right)
        # A group is a candidate if ANY pair is close. Check uniqueness
        # both ways here, then require ALL matched pairs to fit below.
        candidates = np.zeros((n, n), dtype=bool)
        for i in range(0, len(p), 128):
            for j in range(0, len(q), 512):
                delta = p[i:i+128, None] - q[j:j+512]
                u, v = np.nonzero(np.linalg.norm(delta, axis=2) * 1000 <= MATCH_MM)
                candidates[body_group[i + u], part_group[j + v]] = True
        for name, counts in (("body", candidates.sum(1)), ("part", candidates.sum(0))):
            missing, ambiguous = int((counts == 0).sum()), int((counts > 1).sum())
            require(not (missing or ambiguous),
                    f"{label} {name}: {missing} unmatched, {ambiguous} ambiguous within {MATCH_MM} mm")
        match = candidates.argmax(axis=1)
        steps = (np.roll(match, -1) - match) % n
        require((steps == 1).all() or (steps == n - 1).all(), f"{label} edge mismatch")
        pairs = []
        for row, j in zip(left, match, strict=True):
            require(len(pairs) + len(row) * len(right[j]) <= 65535, f"too many {label} duplicates")
            pairs.extend(product(row, right[j]))
        src, dst = np.asarray(pairs).T
        require((np.linalg.norm(a[src] - b[dst], axis=1) * 1000 <= MATCH_MM).all(),
                f"{label} split copy outside {MATCH_MM} mm")
        result[side] = pairs
    return result


def match_boundaries(body_bytes, part_bytes, meters_per_unit, body_shape=None, part_shape=None,
                     *, joints=WRIST, body_faces=None, part_faces=None):
    """Return original (body, part) vertex pairs per side or raise ValueError.

    Pass joints=("Calf", "Foot") for separate feet. Both inputs must use the
    same source frame. Matching uses source rest positions. Pass each decoded
    mesh's indices as body_faces and part_faces when triangles may be dropped.
    """
    require(np.isfinite(meters_per_unit) and meters_per_unit > 0, "invalid meters per unit")
    return _match(_source(body_bytes, body_shape, meters_per_unit, joints, body_faces, body=True),
                  _source(part_bytes, part_shape, meters_per_unit, joints, part_faces, body=False),
                  joints)


def _seam(mesh, indices, side):
    ids = importer.kit.RAGE9_BIPED_V1_EXTENDED_BONE_IDS
    bones = np.array([bone for bone, _ in mesh["bones"]])
    rows = [mesh["vertices"][i] for i in indices]
    pos = np.array([v["pos"] for v in rows])
    influences = bones[[v["bone_ids"] for v in rows]]
    weights = np.array([v["bone_weights"] for v in rows], dtype=float)
    require((weights >= 0).all() and (weights.sum(1) > 0).all(), "invalid seam weights")
    weights /= weights.sum(1, keepdims=True)
    hand = ids[f"SKEL_{side}_Hand"]
    forearm = ids[f"SKEL_{side}_Forearm"]
    require(((weights == 0) | (influences == hand) | (influences == forearm)).all(),
            "unexpected seam bone")
    return pos, (weights * (influences == hand)).sum(1)[:, None]


def _skin(seam, pivot, turn):
    # Forearm fixed. The only moving influence on either ring is Hand.
    pos, weight = seam
    return pos + weight * ((pos - pivot) @ turn.T + pivot - pos)


def _measure(side, pairs, source, body, hands):
    ids = importer.kit.RAGE9_BIPED_V1_EXTENDED_BONE_IDS
    pivots = {bone: -np.array(matrix[12:15]) for bone, matrix in hands["bones"]}

    def joint(name):
        bone = ids[f"SKEL_{side}_{name}"]
        require(bone in pivots, f"missing {side} {name} pivot")
        return pivots[bone]

    wrist = joint("Hand")
    twist = unit(wrist - joint("Forearm"))
    across = joint("Finger40") - joint("Finger10")
    bend = unit(across - twist * (across @ twist))
    bi, hi = np.array(pairs).T
    a, b = _seam(body, bi, side), _seam(hands, hi, side)
    source_mm = np.linalg.norm(source[0][bi] - source[1][hi], axis=1) * 1000
    fitted_mm = np.linalg.norm(a[0] - b[0], axis=1) * 1000
    frames = [("rest", 0)]
    gaps = [fitted_mm]
    displacement = 0.
    for motion, axis in (("bend", bend), ("twist", twist)):
        for degrees in (-45, -30, -15, 15, 30, 45):
            turn = rotation(axis, np.deg2rad(degrees))
            pa, pb = _skin(a, wrist, turn), _skin(b, wrist, turn)
            displacement = max(displacement, np.linalg.norm(pa - a[0], axis=1).max(),
                               np.linalg.norm(pb - b[0], axis=1).max())
            frames.append((motion, degrees))
            gaps.append(np.linalg.norm(pa - pb, axis=1) * 1000)
    require(np.isfinite(gaps).all(), "non-finite seam measurement")
    gaps = np.stack(gaps)
    rows = []
    for i, (body_id, hand_id) in enumerate(pairs):
        k = int(np.argmax(gaps[:, i]))
        worst = float(gaps[k][i])
        rows.append(dict(body=body_id, hand=hand_id, source_mm=float(source_mm[i]),
                         fitted_mm=float(fitted_mm[i]), worst_mm=worst,
                         motion=frames[k][0], degrees=frames[k][1],
                         fit_opened=bool(fitted_mm[i] > source_mm[i] + NOISE_MM),
                         motion_opened=bool(worst > fitted_mm[i] + NOISE_MM),
                         opened_from_source=bool(worst > source_mm[i] + NOISE_MM)))
    return dict(body_vertices=len(np.unique(bi)), hand_vertices=len(np.unique(hi)),
                max_displacement_mm=float(displacement * 1000),
                frames=[dict(motion=name, degrees=angle, worst_mm=float(gap.max()),
                             motion_openings=int((gap > fitted_mm + NOISE_MM).sum()))
                        for (name, angle), gap in zip(frames, gaps, strict=True)],
                worst=max(rows, key=lambda row: row["worst_mm"]),
                fit_openings=sum(row["fit_opened"] for row in rows),
                motion_openings=sum(row["motion_opened"] for row in rows),
                openings_from_source=sum(row["opened_from_source"] for row in rows),
                pairs=rows)


def analyze(body, hands, skeleton, body_shape=None, hand_shape=None, drop_degenerate=False):
    options = dict(skeleton=skeleton, collapse=True, drop_degenerate=drop_degenerate)
    raw_body, body_fit = importer.convert(body, shape=body_shape, **options)
    scale = body_fit["meters_per_unit"]
    raw_hands, hand_fit = importer.convert(hands, shape=hand_shape, meters_per_unit=scale, **options)
    meshes = [importer.kit.decode_bmesh_bytes(raw) for raw in (raw_body, raw_hands)]
    a = _source(body, body_shape, scale, WRIST, meshes[0]["indices"], body=True)
    b = _source(hands, hand_shape, scale, WRIST, meshes[1]["indices"], body=False)
    pairs = _match(a, b, WRIST)
    sides = {side: _measure(side, pairs[side], (a[0], b[0]), *meshes) for side in "LR"}
    inputs = dict(body=body, hands=hands, skeleton=skeleton, body_bmesh=raw_body, hands_bmesh=raw_hands)
    return dict(status="offline-only", match_mm=MATCH_MM, noise_mm=NOISE_MM,
                sha256={key: hashlib.sha256(data).hexdigest() for key, data in inputs.items()},
                body_fit=body_fit, hand_fit=hand_fit, sides=sides)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("body", type=Path)
    parser.add_argument("hands", type=Path)
    parser.add_argument("skeleton", type=Path)
    parser.add_argument("--body-shape")
    parser.add_argument("--hand-shape")
    parser.add_argument("--drop-degenerate", action="store_true")
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    try:
        report = analyze(importer.read_file(args.body), importer.read_file(args.hands),
                         importer.read_file(args.skeleton), args.body_shape, args.hand_shape,
                         args.drop_degenerate)
        text = json.dumps(report, indent=2, allow_nan=False)
        args.out.parent.mkdir(parents=True, exist_ok=True)
        with args.out.open("x", encoding="utf8") as output:
            output.write(text)
    except (ValueError, OSError) as exc:
        parser.error(str(exc))
    for side, result in report["sides"].items():
        print(side, result["worst"], "fit openings", result["fit_openings"],
              "motion openings", result["motion_openings"])


if __name__ == "__main__":
    main()
