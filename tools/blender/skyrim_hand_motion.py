"""Offline two-hand motion diagnostic for fitted Skyrim SE .bmesh studies."""

import argparse
import hashlib
import json
from pathlib import Path

import numpy as np

import import_skyrim_body as importer
from skyrim_nif import require


# Additional joint angles relative to the fitted bind, in degrees. Each sweep
# starts at rest. The thumb additionally swings across the palm on closure.
GESTURES = {
    #         thumb          index          middle through little
    "palm":  ((0, -5, -5), (-10, -15, -10), (-10, -15, -10)),
    "fist":  ((0, 20, 25), (50, 65, 40), (55, 70, 40)),
    "pinch": ((0, 10, 15), (10, 25, 20), (0, 0, 0)),
}
STEPS = 10


def unit(vector):
    length = np.linalg.norm(vector)
    require(length > 1e-10, "undefined hand axis")
    return vector / length


def rotation(axis, angle):
    x, y, z = unit(axis)
    skew = np.array([[0, -z, y], [z, 0, -x], [-y, x, 0]])
    return np.eye(3) + np.sin(angle) * skew + (1 - np.cos(angle)) * (skew @ skew)


def chain(pivots, axis, angles, amount, parent):
    """Compose rest-space hinge rotations from knuckle to tip."""
    for pivot, degrees in zip(pivots, angles, strict=True):
        turn = np.eye(4)
        turn[:3, :3] = rotation(axis, amount * np.deg2rad(degrees))
        turn[:3, 3] = pivot - turn[:3, :3] @ pivot
        parent = parent @ turn
        yield parent


def fingertip(pivots, transform):
    # Use one more distal segment as a directional proxy, not a contact point.
    return transform[:3] @ np.r_[2 * pivots[2] - pivots[1], 1.]


def pose(pivots, fingers, wrist, side, gesture, amount):
    """Return transforms indexed by palette slot. Wrist and forearm stay fixed."""
    transforms = np.tile(np.eye(4), (len(pivots), 1, 1))
    points = pivots[fingers]
    across = points[4, 0] - points[1, 0]
    forward = points[2, 0] - pivots[wrist]
    inward = unit(np.cross(across, forward)) * (1 if side == "L" else -1)
    thumb, index, others = GESTURES[gesture]
    for digit in range(1, 5):
        axis = np.cross(points[digit, 1] - points[digit, 0], inward)
        transforms[fingers[digit]] = list(chain(
            points[digit], axis, index if digit == 1 else others, amount, np.eye(4)))

    base = points[0, 0]
    axis = np.cross(points[0, 1] - base, across)
    curled = np.array(list(chain(points[0], axis, thumb, amount, np.eye(4))))
    opposition = np.eye(4)
    if gesture != "palm":
        target = (fingertip(points[1], transforms[fingers[1, 2]]) if gesture == "pinch"
                  else points[2, 0] + inward * np.linalg.norm(forward) * .4)
        start = unit(fingertip(points[0], curled[2]) - base)
        end = unit(target - base)
        angle = np.arccos(np.clip(start @ end, -1., 1.))
        if angle > 1e-10:
            opposition[:3, :3] = rotation(np.cross(start, end), angle * amount)
            opposition[:3, 3] = base - opposition[:3, :3] @ base
    transforms[fingers[0]] = opposition @ curled
    return transforms[:, :3]


def signed_ratios(rest, posed, linear, faces):
    """Signed projected area relative to rigid or uniformly blended motion."""
    a, b, c = rest[faces].transpose(1, 0, 2)
    mean = linear[faces].mean(axis=1)
    reference = np.cross(np.einsum("fij,fj->fi", mean, b - a),
                         np.einsum("fij,fj->fi", mean, c - a))
    norm2 = np.sum(reference ** 2, axis=1)
    require((norm2 > 0).all(), "undefined reference face orientation")
    a, b, c = posed[faces].transpose(1, 0, 2)
    ratios = np.sum(np.cross(b - a, c - a) * reference, axis=1) / norm2
    require(np.isfinite(ratios).all(), "invalid projected area")
    return ratios


def replay(mesh, out, preview=None):
    ids = importer.kit.RAGE9_BIPED_V1_EXTENDED_BONE_IDS
    slots = {bone: i for i, (bone, _) in enumerate(mesh["bones"])}
    pivots = -np.array([matrix[12:15] for _, matrix in mesh["bones"]])
    vertices = mesh["vertices"]
    rest = np.array([v["pos"] for v in vertices])
    indices = np.array([v["bone_ids"] for v in vertices])
    weights = np.array([v["bone_weights"] for v in vertices])
    require((weights >= 0).all() and (weights.sum(axis=1) > 0).all(), "invalid hand weights")
    weights /= weights.sum(axis=1, keepdims=True)
    faces = np.array(mesh["indices"]).reshape(-1, 3)
    results = {}
    total = 0
    for side in "LR":
        prefix = f"SKEL_{side}_"
        names = ["Hand"] + [f"Finger{d}{j}" for d in range(5) for j in range(3)]
        missing = [name for name in names if ids[prefix + name] not in slots]
        require(not missing, f"missing {side} hand joints: {missing}")
        wrist, *digits = [slots[ids[prefix + name]] for name in names]
        fingers = np.array(digits).reshape(5, 3)
        side_slots = [wrist, *digits, slots.get(ids[prefix + "Forearm"], -1)]
        belongs = ((weights == 0) | np.isin(indices, side_slots)).all(axis=1)
        face_ids = np.flatnonzero(belongs[faces].all(axis=1))
        subset = faces[face_ids]
        if preview is not None:
            preview[side] = dict(face_ids=face_ids, wrist=pivots[wrist], joints=pivots[fingers])
        used = indices[subset]
        require(set(digits) <= set(used[weights[subset] > 0]), f"incomplete {side} finger coverage")
        total += len(subset)
        for gesture in GESTURES:
            frames = []
            worst = None
            for step in range(STEPS + 1):
                palette = pose(pivots, fingers, wrist, side, gesture, step / STEPS)
                blend = np.einsum("vk,vkij->vij", weights, palette[indices])
                linear = blend[:, :, :3]
                posed = np.einsum("vij,vj->vi", linear, rest) + blend[:, :, 3]
                ratios = signed_ratios(rest, posed, linear, subset)
                reversed_ids = face_ids[ratios < 0]
                flat_ids = face_ids[ratios == 0]
                thumb, index = [fingertip(pivots[d], palette[d[2]]) for d in fingers[:2]]
                frames.append(dict(step=step, reversed=len(reversed_ids), zero=len(flat_ids),
                                   tip_proxy_gap_mm=float(np.linalg.norm(thumb - index) * 1000),
                                   min_ratio=float(ratios.min()), face=int(face_ids[ratios.argmin()])))
                rank = (len(reversed_ids), len(flat_ids), -float(ratios.min()))
                if worst is None or rank > worst:
                    worst = rank
                    worst_step = step
                    snapshot = dict(posed=posed, faces=faces, reversed_ids=reversed_ids,
                                    zero_ids=flat_ids, step=step)
            name = f"{side}-{gesture}"
            if preview is not None:
                preview[side][gesture] = snapshot
            np.savez_compressed(out / f"{name}.npz", **snapshot)
            results[name] = dict(face_count=len(subset), worst=frames[worst_step], frames=frames)
    require(total == len(faces), "expected a hands-only shape with no mixed-side faces")
    return results


def run_case(hand, skeleton, out, shape=None, preview=False):
    source = importer.read_file(hand)
    rig = importer.read_file(skeleton)
    study = {} if preview else None
    raw, report = importer.convert(source, shape=shape, skeleton=rig, collapse=True,
                                   hand_preview=study)
    out.mkdir(parents=True, exist_ok=False)
    (out / "hands.bmesh").write_bytes(raw)
    mesh = importer.kit.decode_bmesh_bytes(raw)
    results = replay(mesh, out, study)
    evidence = dict(status="offline-only", hand=hand.name, skeleton=skeleton.name,
                    hand_sha256=hashlib.sha256(source).hexdigest(),
                    skeleton_sha256=hashlib.sha256(rig).hexdigest(),
                    mesh_sha256=hashlib.sha256(raw).hexdigest(), fit=report, sweeps=results)
    (out / "report.json").write_text(json.dumps(evidence, indent=2, allow_nan=False), encoding="utf8")
    if preview:
        from skyrim_hand_preview import write_preview
        write_preview(out, mesh, study, evidence)
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("hand", type=Path)
    parser.add_argument("skeleton", type=Path)
    parser.add_argument("--shape")
    parser.add_argument("--preview", action="store_true", help="also write private preview.html")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    try:
        results = run_case(args.hand, args.skeleton, args.out, args.shape, args.preview)
    except (ValueError, OSError) as exc:
        parser.error(str(exc))
    for name, sweep in results.items():
        print(name, sweep["worst"])


if __name__ == "__main__":
    main()
