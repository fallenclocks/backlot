"""Offline measurements for the full three-corridor custom body contract."""

import argparse
import json
import math
from collections import Counter, defaultdict
from collections.abc import Iterable
from pathlib import Path

import backlot_body_kit as kit


def measure_body_requirements(
    raw: bytes, triangles: Iterable[tuple[int, int, int, int]] | None = None,
) -> dict:
    """Check .bmesh bytes and authored (a, b, c, material) rows in export order.

    Invalid binary inputs raise ValueError from the kit. Missing or mismatched
    face data leaves clearance unavailable because vertex materials are lossy.
    """
    return _measure(kit.decode_bmesh_bytes(raw), triangles)


def _surface(mesh):
    errors = []
    vertices = mesh["vertices"]
    indices = mesh["indices"]
    faces = list(zip(indices[::3], indices[1::3], indices[2::3], strict=True))
    if not faces or not vertices:
        errors.append("Empty geometry")
    edges = Counter()
    for a, b, c in faces:
        if len({a, b, c}) != 3:
            raise ValueError("Repeated triangle index")
        edges.update((min(i, j), max(i, j)) for i, j in ((a, b), (b, c), (c, a)))
    opened = sum(n == 1 for n in edges.values())
    nonman = sum(n > 2 for n in edges.values())
    if opened or nonman:
        errors.append(f"Found {opened} open and {nonman} nonmanifold edges")

    unweighted = sum(max(v["bone_weights"]) <= 0 for v in vertices)
    if unweighted:
        errors.append(f"{unweighted} vertices lack positive weights")
    if any(min(v["bone_weights"]) < 0 for v in vertices):
        errors.append("Negative skin weights")

    used = set(indices)
    regions = Counter(vertices[i]["material_id"] for i in used)

    morphs = {}
    for name, deltas in mesh["morphs"]:
        if name in morphs:
            raise ValueError(f"Duplicate corrective {name}")
        # Sparse rows can repeat an index. Count only net positional motion
        # on the rendered surface, independent of normal-only corrections.
        grouped = defaultdict(list)
        for i, delta, _ in deltas:
            if i in used:
                grouped[i].append(delta)
        moved = {}
        for i, offsets in grouped.items():
            net = tuple(math.fsum(axis) for axis in zip(*offsets))
            if any(net):
                moved[i] = net
        morphs[name] = moved
    active = {name: moved for name, moved in morphs.items() if moved}
    return {
        "errors": errors,
        "open_edges": opened,
        "nonman_edges": nonman,
        "vertex_count": len(vertices),
        "unweighted_vertices": unweighted,
        "material_vertices": dict(regions),
        "corrective_counts": {n: len(active.get(n, ())) for n in kit.MORPH_CHANNELS},
    }, faces, active


def _measure(mesh, triangles):
    report, faces, active = _surface(mesh)
    errors = report["errors"]
    vertices = mesh["vertices"]
    regions = report["material_vertices"]
    required = set(range(kit.BMESH_MATERIAL_COUNT))
    if set(regions) != required:
        errors.append(f"Expected material IDs {sorted(required)}, found {sorted(regions)}")
    missing = [name for name in kit.MORPH_CHANNELS if name not in active]
    if missing:
        errors.append(f"Missing or inactive correctives: {', '.join(missing)}")

    rows = [] if triangles is None else list(triangles)
    materials = []
    if len(rows) != len(faces) or any(len(row) != 4 or tuple(row[:3]) != face
                                       or any(type(x) is not int for x in row)
                                       for row, face in zip(rows, faces)):
        errors.append("Supply authored material rows matching exported triangle order")
    else:
        materials = [row[3] for row in rows]
    counts = Counter(materials)
    if set(counts) != required:
        errors.append(f"Expected face material IDs {sorted(required)}, found {sorted(counts)}")
        materials = []
    else:
        projected = kit._derive_per_vertex_materials(len(vertices), faces, materials)
        if any(projected[i] != vertices[i]["material_id"] for i in set(mesh["indices"])):
            errors.append("Authored face materials disagree with exported vertex materials")
            materials = []
    canals = kit.septum_canal_vertex_ids(faces, materials)
    targets = {
        "vaginal_dilate": canals[0],
        "anal_dilate": canals[1],
        "vaginal_labia_spread": {
            i for face, mat in zip(faces, materials) if mat == kit.MAT_VAGINAL_RIM for i in face
        },
    }
    dilation = {}
    for name in kit.SEPTUM_DILATION_MORPHS:
        if name in active and materials:
            if active[name].keys().isdisjoint(targets[name]):
                errors.append(f"{name} does not move its required canal or rim surface")
            else:
                dilation[name] = active[name].items()
    rest, dilated = kit.measure_septum_clearance_mm(
        [v["pos"] for v in vertices], *canals, dilation
    )
    try:
        kit.assert_septum_clearance("body", rest, dilated)
    except kit.SeptumClearanceError as exc:
        errors.append(str(exc))

    return {
        **report,
        "passed": not errors,
        "material_faces": dict(counts),
        "septum_rest_mm": rest,
        "septum_dilated_mm": dilated,
    }


def check_export(source: Path, face_materials: Path | None = None) -> dict:
    """Report available evidence even when a file is missing or invalid."""
    separate = source.is_dir()
    errors = []
    parts = {}
    rows = None
    if face_materials is not None:
        try:
            rows = json.loads(face_materials.read_text(encoding="utf-8-sig"))
            if not isinstance(rows, list) or not all(isinstance(row, list) for row in rows):
                raise ValueError("Expected a JSON array of triangle rows")
        except (OSError, ValueError, RecursionError) as exc:
            errors.append(f"Face materials: {exc}")
            rows = None

    if separate:
        errors.append("Separate meshes cannot establish watertight topology for the assembled body")
    for role in (("body", "hands", "feet") if separate else ("body",)):
        path = source / f"{role}.bmesh" if separate else source
        try:
            raw = path.read_bytes()
            if role == "body":
                part = measure_body_requirements(raw, rows)
            else:
                part, _, _ = _surface(kit.decode_bmesh_bytes(raw))
            parts[role] = part
            errors.extend(f"{role}: {error}" for error in part["errors"])
        except (OSError, ValueError) as exc:
            parts[role] = None
            errors.append(f"{role}: {exc}")
    return {"status": "offline-only", "passed": not errors, "errors": errors, "parts": parts}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="one .bmesh or a skyrim_parts output directory")
    parser.add_argument("--face-materials", type=Path,
                        help="authored body triangle rows [a,b,c,material] in JSON, required to pass")
    args = parser.parse_args(argv)
    report = check_export(args.source, args.face_materials)
    print(json.dumps(report, indent=2, allow_nan=False))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
