"""Offline measurements for the full three-corridor custom body contract."""

from collections import Counter
from collections.abc import Iterable

import backlot_body_kit as kit


def measure_body_requirements(
    raw: bytes, triangles: Iterable[tuple[int, int, int, int]] | None = None,
) -> dict:
    """Check .bmesh bytes and authored (a, b, c, material) rows in export order.

    Invalid binary inputs raise ValueError from the kit. Missing or mismatched
    face data leaves clearance unavailable because vertex materials are lossy.
    """
    return _measure(kit.decode_bmesh_bytes(raw), triangles)


def _measure(mesh, triangles):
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
    required = set(range(kit.BMESH_MATERIAL_COUNT))
    if set(regions) != required:
        errors.append(f"Expected material IDs {sorted(required)}, found {sorted(regions)}")

    morphs = {}
    for name, deltas in mesh["morphs"]:
        if name in morphs:
            raise ValueError(f"Duplicate corrective {name}")
        morphs[name] = deltas
    active = {name: rows for name, rows in morphs.items() if any(
        i in used and any(delta) for i, delta, _ in rows
    )}
    missing = [name for name in kit.MORPH_CHANNELS if name not in active]
    if missing:
        errors.append(f"Missing or inactive correctives: {', '.join(missing)}")

    rows = [] if triangles is None else list(triangles)
    materials = []
    if len(rows) != len(faces) or any(tuple(row[:3]) != face or len(row) != 4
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
        if any(projected[i] != vertices[i]["material_id"] for i in used):
            errors.append("Authored face materials disagree with exported vertex materials")
            materials = []
    canals = kit.septum_canal_vertex_ids(faces, materials)
    rest, dilated = kit.measure_septum_clearance_mm(
        [v["pos"] for v in vertices], *canals, active
    )
    try:
        kit.assert_septum_clearance("body", rest, dilated)
    except kit.SeptumClearanceError as exc:
        errors.append(str(exc))

    return {
        "passed": not errors,
        "errors": errors,
        "open_edges": opened,
        "nonman_edges": nonman,
        "vertex_count": len(vertices),
        "unweighted_vertices": unweighted,
        "material_vertices": dict(regions),
        "material_faces": dict(counts),
        "corrective_counts": {n: len(active.get(n, ())) for n in kit.MORPH_CHANNELS},
        "septum_rest_mm": rest,
        "septum_dilated_mm": dilated,
    }
