"""Check synchronized positional BCLP takes against independent source joint centers."""
import argparse
from itertools import combinations
import json
import math
from pathlib import Path
import sys
from zipfile import BadZipFile
import zlib

import numpy as np
from scipy.spatial.transform import Rotation

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "blender"))
import backlot_export as exporter


# Topological order is independent of both the importer and descriptor order.
PARENT = {
    "SKEL_Pelvis": None,
    "SKEL_Spine0": "SKEL_Pelvis",
    "SKEL_Spine1": "SKEL_Spine0",
    "SKEL_Spine2": "SKEL_Spine1",
    "SKEL_Spine3": "SKEL_Spine2",
    "SKEL_Neck_1": "SKEL_Spine3",
    "SKEL_Head": "SKEL_Neck_1",
}
for side in ("L", "R"):
    for root, chain in (("SKEL_Spine3", ("Clavicle", "UpperArm", "Forearm", "Hand")),
                        ("SKEL_Pelvis", ("Thigh", "Calf", "Foot"))):
        for joint in chain:
            child = f"SKEL_{side}_{joint}"
            PARENT[child] = root
            root = child

IDS = exporter.RAGE9_BIPED_V1_BONE_IDS
JOINTS = tuple(name for name in PARENT if name != "SKEL_Spine2")
INPUT_ERRORS = (OSError, ValueError, BadZipFile, EOFError, zlib.error, FloatingPointError, RuntimeError)


def decode_clip(path, frames, fps):
    raw = path.read_bytes()
    info = exporter.verify_bclip_bytes(raw)
    clock = (info["frame_count"], info["fps"], info["duration_ms"])
    expected = (frames, fps, round((frames - 1) * 1000 / fps))
    if clock != expected:
        raise ValueError(f"(frames, fps, duration_ms) {clock} != {expected}")
    if info["clip_id_hash"] in (0, exporter._fnv1a_64(b"")):
        raise ValueError("anonymous clip")
    if info["source_pelvis_height_mm"] != 950 or info["flags"] or info["marker_count"]:
        raise ValueError("expected unflagged 950 mm positional clip without markers")
    tracks = info["tracks"]
    if len(tracks) != len(PARENT) or {t["bone_id"] for t in tracks} != {IDS[b] for b in PARENT}:
        raise ValueError("expected exactly 21 distinct positional bone IDs")

    offset = exporter._BCLIP_HEADER_STRUCT.size + len(tracks) * exporter._BCLIP_TRACK_DESC_STRUCT.size
    local = {}
    for track in tracks:
        bone = track["bone_id"]
        if track["track_flags"] != 3:
            raise ValueError(f"bone {bone} requires translation and rotation")
        # BCLP stores all half-millimeter translations, then all XYZW rotations.
        data = np.frombuffer(raw, "<i2", frames * 7, offset)
        offset += data.nbytes
        xyz = data[:frames * 3].reshape(frames, 3) / 2000.0
        quat = data[frames * 3:].reshape(frames, 4).astype(np.float64)
        # Rounding four unit components to int16 can change the norm by at most one.
        if np.any(np.abs(np.linalg.norm(quat, axis=1) - 32767) > 1):
            raise ValueError(f"invalid quantized rotation for bone {bone}")
        local[bone] = xyz, Rotation.from_quat(quat)

    centers, orientations = {}, {}
    for name, parent in PARENT.items():
        delta, rotation = local[IDS[name]]
        if parent is None:
            # Match Stage's relative vs absolute pelvis interpretation.
            if np.any((delta[:, 2] <= -1.2) | (delta[:, 2] >= .45)):
                raise ValueError("pelvis outside relative playback range")
            centers[name] = delta + [0, 0, 0.950]
            orientations[name] = rotation
        else:
            centers[name] = centers[parent] + orientations[parent].apply(delta)
            orientations[name] = orientations[parent] * rotation
    return info["clip_id_hash"], centers


def reference(path, frames):
    archive = np.load(path, allow_pickle=False)
    if not isinstance(archive, np.lib.npyio.NpzFile):
        raise ValueError("expected NPZ joint centers")
    with archive:
        joints = tuple(PARENT) if str(IDS["SKEL_Spine2"]) in archive.files else JOINTS
        keys = [str(IDS[joint]) for joint in joints]
        if sorted(archive.files) != sorted(keys):
            raise ValueError("expected 20 distinct source joint IDs and optional Spine2")
        arrays = []
        for name, key in zip(joints, keys):
            xyz = archive[key]
            if (not isinstance(xyz, np.ndarray) or xyz.shape != (frames, 3)
                    or xyz.dtype.kind != "f" or not np.isfinite(xyz).all()):
                raise ValueError(f"{name} requires {frames} finite floating-point XYZ triples")
            arrays.append(xyz.astype(np.float64, copy=False))
    return joints, np.stack(arrays, axis=1)


def worst_sample(take, roles, residual, joints, start=0):
    errors = np.linalg.norm(residual, axis=-1) * 1000
    tick, *indices = np.unravel_index(errors.argmax(), errors.shape)
    return dict(take=take, roles=list(roles), tick=start + int(tick),
                bones=[joints[role][i] for role, i in zip(roles, indices)], error_mm=float(errors.max()))


def worst(samples):
    return max(samples, key=lambda sample: sample["error_mm"])


def relative_errors(name, residuals, joints):
    # Subtracting the two residuals is the error in the directed inter-role
    # vector. Limit the joint cross product to a bounded number of ticks.
    for a, b in combinations(residuals, 2):
        for start in range(0, len(residuals[a]), 256):
            part = slice(start, start + 256)
            delta = residuals[a][part, :, None] - residuals[b][part, None, :]
            yield worst_sample(name, (a, b), delta, joints, start)


def require_fields(obj, *fields):
    if not isinstance(obj, dict) or set(obj) != set(fields):
        raise ValueError(f"expected fields {', '.join(fields)}")


def named(entries, kind, minimum):
    if not isinstance(entries, list) or len(entries) < minimum:
        raise ValueError(f"expected at least {minimum} named {kind} entries")
    names = set()
    for entry in entries:
        name = entry.get("name") if isinstance(entry, dict) else None
        if not isinstance(name, str) or not name.strip() or name.strip() != name or name in names:
            raise ValueError(f"invalid or duplicate {kind} name {name!r}")
        names.add(name)
        yield name, entry


def check_take(base, take, joint_mm, relative_mm):
    require_fields(take, "name", "frames", "fps", "roles")
    name, frames, fps = take["name"], take["frames"], take["fps"]
    if type(frames) is not int or not 1 <= frames <= 18000 or type(fps) is not int or not 1 <= fps <= 240:
        raise ValueError("expected integer frames (1..18000) and fps (1..240)")
    residuals, clip_ids, joints = {}, {}, {}
    clips, sources = set(), set()
    for role, entry in named(take["roles"], "role", 2):
        require_fields(entry, "name", "clip", "centers")
        try:
            if not all(isinstance(entry[k], str) and entry[k].strip() for k in ("clip", "centers")):
                raise ValueError("missing clip or centers path")
            clip = (base / entry["clip"]).resolve()
            source = (base / entry["centers"]).resolve()
            if clip in clips or source in sources:
                raise ValueError("duplicate role clip or reference path")
            clips.add(clip)
            sources.add(source)
            clip_ids[role], actual = decode_clip(clip, frames, fps)
            joints[role], expected = reference(source, frames)
            residuals[role] = np.stack([actual[j] for j in joints[role]], axis=1) - expected
        except INPUT_ERRORS as exc:
            raise ValueError(f"role {role}: {exc}") from exc

    joint = worst(worst_sample(name, (role,), delta, joints) for role, delta in residuals.items())
    relative = worst(relative_errors(name, residuals, joints))
    count = len(residuals)
    coverage = dict(roles=count, ticks=frames, role_ticks=count * frames,
                    joint_samples=frames * sum(map(len, joints.values())),
                    relative_samples=frames * sum(len(a) * len(b) for a, b in combinations(joints.values(), 2)))
    return dict(name=name, fps=fps, frames=frames, coverage=coverage,
                clip_ids={role: f"{value:016x}" for role, value in clip_ids.items()},
                worst_joint=joint, worst_relative=relative,
                passed=joint["error_mm"] <= joint_mm and relative["error_mm"] <= relative_mm)


def unique_fields(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def check_set(manifest, joint_mm=3.0, relative_mm=5.0):
    if not all(math.isfinite(value) and value >= 0 for value in (joint_mm, relative_mm)):
        raise ValueError("tolerances must be finite nonnegative millimeters")
    doc = json.loads(manifest.read_bytes(), object_pairs_hook=unique_fields)
    require_fields(doc, "takes")
    results = []
    with np.errstate(over="raise", invalid="raise"):
        for name, take in named(doc["takes"], "take", 1):
            try:
                results.append(check_take(manifest.parent, take, joint_mm, relative_mm))
            except INPUT_ERRORS as exc:
                raise ValueError(f"take {name}: {exc}") from exc

    coverage = {key: sum(t["coverage"][key] for t in results) for key in results[0]["coverage"]}
    coverage.update(takes=len(results), passed_takes=sum(t["passed"] for t in results))
    return dict(passed=all(t["passed"] for t in results), coverage=coverage,
                limits_mm=dict(joint=joint_mm, relative=relative_mm),
                worst_joint=worst(t["worst_joint"] for t in results),
                worst_relative=worst(t["worst_relative"] for t in results), takes=results)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--joint-mm", type=float, default=3.0)
    parser.add_argument("--relative-mm", type=float, default=5.0)
    parser.add_argument("--out", type=Path, help="also write the report to a JSON file")
    args = parser.parse_args(argv)
    try:
        report = check_set(args.manifest, args.joint_mm, args.relative_mm)
        status = 0 if report["passed"] else 1
    except INPUT_ERRORS as exc:
        report, status = dict(passed=False, error=str(exc)), 2
    output = json.dumps(report, indent=2, allow_nan=False)
    if args.out:
        try:
            if args.out.resolve() == args.manifest.resolve() or args.out.suffix.lower() != ".json":
                raise ValueError("output must be a separate .json file")
            args.out.write_text(output + "\n", encoding="utf-8")
        except INPUT_ERRORS as exc:
            output, status = json.dumps(dict(passed=False, error=str(exc))), 2
    print(output)
    return status


if __name__ == "__main__":
    raise SystemExit(main())
