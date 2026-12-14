"""Check and convert matching Skyrim SE body, hands and feet together (offline-only)."""

import argparse
import json
from pathlib import Path

import numpy as np

import import_skyrim_body as importer
import skyrim_wrist_seams as seams
from skyrim_nif import require


def neck_boundary(mesh):
    """Probe the highest upper-torso rim. Some builds weight the neck to Spine3."""
    ids = importer.kit.RAGE9_BIPED_V1_EXTENDED_BONE_IDS
    palette = np.array([bone for bone, _ in mesh["bones"]])
    vertices = mesh["vertices"]
    influences = palette[[v["bone_ids"] for v in vertices]]
    weights = np.array([v["bone_weights"] for v in vertices])
    upper = np.isin(influences, [ids["SKEL_Spine3"], ids["SKEL_Neck_1"], ids["SKEL_Head"]])
    neck = (weights * upper).sum(axis=1) >= 0.5
    if not neck.any():
        return dict(vertices=0, closed_loops=False)
    points = np.array([v["pos"] for v in vertices])
    unique, group = np.unique(points, axis=0, return_inverse=True)
    group = group.ravel()
    faces = np.array(mesh["indices"]).reshape(-1, 3)
    neighbors, _ = seams._boundary_neighbors(group, faces)
    candidates = set(group[neck]).intersection(neighbors)
    if not candidates:
        return dict(vertices=0, closed_loops=False)
    todo = [max(candidates, key=lambda i: unique[i, 2])]
    rim = set()
    while todo:
        point = todo.pop()
        if point not in rim:
            rim.add(point)
            todo.extend(neighbors[point])
    x = unique[list(rim), 0]
    return dict(vertices=len(rim), closed_loops=bool(x.min() < 0 < x.max())
                and all(len(neighbors[i]) == 2 for i in rim))


def seam_motion(mesh, indices, side, joint):
    """Pose each ring from its own exported bind. Hold the proximal bone still."""
    ids = importer.kit.RAGE9_BIPED_V1_EXTENDED_BONE_IDS
    target = ids[f"SKEL_{side}_{joint}"]
    palette = np.array([bone for bone, _ in mesh["bones"]])
    rows = [mesh["vertices"][i] for i in indices]
    points = np.array([v["pos"] for v in rows])
    weights = np.array([v["bone_weights"] for v in rows])
    influences = palette[[v["bone_ids"] for v in rows]]
    moving = (weights * (influences == target)).sum(axis=1, keepdims=True)
    pivot = next((-np.array(m[12:15]) for bone, m in mesh["bones"] if bone == target), None)
    if pivot is None:
        return np.broadcast_to(points, (2, *points.shape))
    axis = np.array([0., 1., 0.] if joint == "Hand" else [1., 0., 0.])
    return np.stack([points + moving * ((points - pivot) @ seams.rotation(axis, angle).T + pivot - points)
                     for angle in np.deg2rad([-15., 15.])])


def convert_parts(body, hands, feet, skeleton, *, body_shape=None, hand_shape=None,
                  foot_shape=None, meters_per_unit=None, collapse=False,
                  drop_degenerate=False, fit_hands=True):
    """Convert four NIF byte strings to ({role: bmesh_bytes}, report)."""
    require(skeleton is not None, "a shared skeleton NIF is required")
    options = dict(skeleton=skeleton, collapse=collapse, drop_degenerate=drop_degenerate,
                   fit_hands=fit_hands)
    meshes, reports, matches = {}, {}, {}

    def convert(role, data, shape, scale):
        try:
            meshes[role], reports[role] = importer.convert(
                data, shape=shape, meters_per_unit=scale, **options)
        except ValueError as error:
            flag = {"body": "--body-shape", "hands": "--hand-shape", "feet": "--foot-shape"}[role]
            raise ValueError(f"{role}: {str(error).replace('--shape', flag)}") from error
        return importer.kit.decode_bmesh_bytes(meshes[role])

    base = convert("body", body, body_shape, meters_per_unit)
    gaps, posed = {}, {}
    scale = reports["body"]["meters_per_unit"]
    for role, data, shape, joints in (
        ("hands", hands, hand_shape, seams.WRIST),
        ("feet", feet, foot_shape, ("Calf", "Foot")),
    ):
        part = convert(role, data, shape, scale)
        try:
            pairs = seams.match_boundaries(
                body, data, scale, body_shape, shape, joints=joints,
                body_faces=base["indices"], part_faces=part["indices"])
        except ValueError as error:
            raise ValueError(f"body and {role}: {error}. Check build and weight endpoint.") from error
        matches[role] = {side: len(rows) for side, rows in pairs.items()}
        # match_boundaries includes every combination of split vertex copies.
        gaps[role], posed[role] = {}, {}
        for side, rows in pairs.items():
            a = np.array([base["vertices"][i]["pos"] for i, _ in rows])
            b = np.array([part["vertices"][j]["pos"] for _, j in rows])
            gaps[role][side] = float(np.linalg.norm(a - b, axis=1).max() * 1000)
            bi, pi = zip(*rows)
            motion = seam_motion(base, bi, side, joints[1]) - seam_motion(part, pi, side, joints[1])
            require(np.isfinite(motion).all(), "Non-finite posed seam")
            posed[role][side] = float(np.linalg.norm(motion, axis=2).max() * 1000)

    return meshes, dict(status="offline-only", meters_per_unit=scale, parts=reports,
                        match_mm=seams.MATCH_MM, boundary_pairs=matches, exported_rest_max_mm=gaps,
                        exported_pose_max_mm=posed, neck=neck_boundary(base))


def save_parts(directory, meshes):
    """Write a validated result into a new directory. Never replace existing files."""
    roles = ("body", "hands", "feet")
    require(set(meshes) == set(roles), "expected body, hands and feet")
    directory.mkdir()
    for role in roles:
        with (directory / f"{role}.bmesh").open("xb") as stream:
            stream.write(meshes[role])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("body", type=Path)
    parser.add_argument("hands", type=Path)
    parser.add_argument("feet", type=Path)
    parser.add_argument("--skeleton", type=Path, required=True, help="shared skeleton NIF")
    for role in ("body", "hand", "foot"):
        parser.add_argument(f"--{role}-shape", help="exact BSTriShape name if ambiguous")
    parser.add_argument("--meters-per-unit", type=float, help="default: normalize body pelvis to 0.95 m")
    parser.add_argument("--collapse", action="store_true", help="merge known helper weights")
    parser.add_argument("--drop-degenerate", action="store_true", help="omit zero-area faces")
    parser.add_argument("--keep-source-hands", action="store_true", help="skip hand fitting")
    parser.add_argument("--out", type=Path, help="new directory for three meshes (default: report only)")
    parser.add_argument("--save-settings", type=Path, help="new private JSON file for skyrim_recipe.py")
    args = parser.parse_args()
    try:
        paths = dict(body=args.body, hands=args.hands, feet=args.feet, skeleton=args.skeleton)
        inputs = {role: importer.read_file(path) for role, path in paths.items()}
        flags = dict(collapse=args.collapse, drop_degenerate=args.drop_degenerate,
                     fit_hands=not args.keep_source_hands)
        meshes, report = convert_parts(
            body_shape=args.body_shape, hand_shape=args.hand_shape, foot_shape=args.foot_shape,
            meters_per_unit=args.meters_per_unit, **inputs, **flags)
        output = json.dumps(report, indent=2, allow_nan=False)
        if args.save_settings:
            import skyrim_recipe as recipe
            sources = {role: recipe.source(paths[role], data) for role, data in inputs.items()}
            recipe.save(args.save_settings, recipe.settings(sources, report, meshes, **flags))
        if args.out:
            save_parts(args.out, meshes)
        print(output)
    except (OSError, ValueError, OverflowError, np.linalg.LinAlgError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
