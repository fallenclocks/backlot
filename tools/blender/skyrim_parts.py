"""Check and convert matching Skyrim SE body, hands and feet together (offline-only)."""

import argparse
import json
from pathlib import Path

import numpy as np

import import_skyrim_body as importer
import skyrim_wrist_seams as seams
from skyrim_nif import require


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
    gaps = {}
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
        gaps[role] = {}
        for side, rows in pairs.items():
            a = np.array([base["vertices"][i]["pos"] for i, _ in rows])
            b = np.array([part["vertices"][j]["pos"] for _, j in rows])
            gaps[role][side] = float(np.linalg.norm(a - b, axis=1).max() * 1000)

    return meshes, dict(status="offline-only", meters_per_unit=scale, parts=reports,
                        match_mm=seams.MATCH_MM, boundary_pairs=matches, exported_rest_max_mm=gaps)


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
