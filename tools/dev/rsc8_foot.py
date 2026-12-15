"""Offline left-foot diagnostic only. No writer, game access or full-body output.

Lower levels collapse short connected edges to existing samples. UV and skin
discontinuities increase cost. This does not guarantee seam continuity, manifold
topology or production rig fidelity. Detached nail islands are intentionally lost.
"""
import math
from pathlib import Path
import struct

CAPS = ((4556, 23904, 110), (1001, 4494, 63), (385, 1368, 24))
TAGS = {14201: 45454, 63931: 55120}
BOX = ((.055, .34), (-.24, .21), (-.055, .31))


def _require(ok, message):
    if not ok:
        raise ValueError(message)


def _fnv(data):
    h = 0xcbf29ce484222325
    for byte in data:
        h = ((h ^ byte) * 0x100000001b3) & 0xffffffffffffffff
    return h


def _sub(a, b):
    return tuple(x-y for x, y in zip(a, b))


def _dot(a, b):
    return sum(x*y for x, y in zip(a, b))


def _cross(a, b):
    x, y, z = a
    u, v, w = b
    return y*w-z*v, z*u-x*w, x*v-y*u


def _unit(a):
    length = math.hypot(*a)
    return tuple(x/length for x in a)


def _face(points, tri):
    a, b, c = (points[i][0] for i in tri)
    return _cross(_sub(b, a), _sub(c, a))


def _read(path):
    with path.open("rb") as f:
        data = f.read((8 << 20) + 1)
    _require(32 <= len(data) <= 8 << 20, "file size")
    magic, ver, flags, nv, ni, nb, nm, mats, reserved = struct.unpack_from("<4sHHII4H", data)
    _require((magic, ver, flags, nm, reserved) == (b"BMES", 1, 0, 0, 0), "expected static v1 feet")
    _require(0 < nv <= 64000 and 0 < ni <= 350000 and ni % 3 == 0 and 0 < nb <= 512, "counts")
    _require(len(data) == 32 + nb*68 + nv*64 + ni*4, "extents")
    _require(_fnv(memoryview(data)[:-8]) == int.from_bytes(data[-8:], "little"), "checksum")
    tags = []
    offset = 24
    for _ in range(nb):
        tag, *matrix = struct.unpack_from("<H2x16f", data, offset)
        _require(tag not in tags and tag and all(map(math.isfinite, matrix)), "palette")
        tags.append(tag)
        offset += 68
    points = {}
    for i in range(nv):
        row = struct.unpack_from("<8f4H4fIB3x", data, offset)
        offset += 64
        p, n, uv, ids, weights = row[:3], row[3:6], row[6:8], row[8:12], row[12:16]
        _require(all(map(math.isfinite, row)) and max(map(abs, p)) <= 4 and row[-1] < mats, "vertex")
        _require(.95 <= math.hypot(*n) <= 1.05, "normal")
        _require(max(ids) < nb and min(weights) >= 0 and abs(sum(weights)-1) <= .01, "skin")
        if not all(lo <= v <= hi for v, (lo, hi) in zip(p, BOX)):
            continue
        skin = [(tags[j], w) for j, w in zip(ids, weights) if w > 0]
        if all(tag in TAGS for tag, _ in skin):
            foot = sum(w for tag, w in skin if tag == 14201) / sum(weights)
            points[i] = p, _unit(n), uv, round(255*foot)
    faces = []
    parent = {}

    def root(i):
        while i != parent[i]:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i

    for tri in struct.iter_unpack("<3I", memoryview(data)[offset:-8]):
        _require(max(tri) < nv, "index")
        if all(i in points for i in tri) and math.hypot(*_face(points, tri)) > 1e-14:
            for i in tri:
                parent.setdefault(i, i)
                parent[root(i)] = root(tri[0])
            faces.append(tri)
    _require(faces, "no left foot")
    groups = {}
    for tri in faces:
        groups.setdefault(root(tri[0]), []).append(tri)
    return points, max(groups.values(), key=len)


def _reduce(points, faces, cap, locked=frozenset()):
    def cost(edge):
        (p, n, uv, w), (q, m, st, v) = (points[i] for i in edge)
        return math.dist(p, q) + .02*math.dist(uv, st) + .002*math.dist(n, m) + min(abs(w-v), 255)*.00002

    while True:
        used = {i for tri in faces for i in tri}
        over = max(len(used)-cap[0], (len(faces)-cap[1]//3+1)//2)
        if over <= 0:
            return faces
        edges = {tuple(sorted((a, b))) for t in faces for a, b in zip(t, t[1:]+t[:1])}
        # Validate both directions against the evolving one-ring, including
        # earlier collapses in this batch. Never discard an inverted face.
        incident = {i: set() for i in used}
        for k, tri in enumerate(faces):
            for i in tri:
                incident[i].add(k)
        paired = set(locked)
        removed = 0
        for a, b in sorted(edges, key=lambda e: (cost(e), e)):
            if a in paired or b in paired or incident[a].isdisjoint(incident[b]):
                continue
            for keep, drop in ((a, b), (b, a)):
                changes = {}
                for k in sorted(incident[drop]):
                    tri = faces[k]
                    if keep in tri:
                        changes[k] = None
                        continue
                    new = tuple(keep if i == drop else i for i in tri)
                    normal = _face(points, new)
                    avg = tuple(map(sum, zip(*(points[i][1] for i in new))))
                    if (math.hypot(*normal) <= 1e-14 or _dot(normal, avg) <= 0
                            or _dot(normal, _face(points, tri)) <= 0):
                        break
                    changes[k] = new
                else:
                    vanished = {k for k, new in changes.items() if new is None}
                    if any(i in locked and incident[i] <= vanished for k in vanished for i in faces[k]):
                        continue
                    for k, new in changes.items():
                        for i in faces[k]:
                            incident[i].discard(k)
                        faces[k] = new
                        for i in new or ():
                            incident[i].add(k)
                    paired.update((a, b))
                    removed += 1
                    break
            if removed >= min(over, max(1, len(used)//4)):
                break
        result, seen = [], set()
        for tri in faces:
            if tri and tuple(sorted(tri)) not in seen:
                result.append(tri)
                seen.add(tuple(sorted(tri)))
        _require(0 < len(result) < len(faces), "cannot simplify")
        faces = result


def _pack(points, faces, cap):
    ids = sorted({i for tri in faces for i in tri})
    lookup = {i: j for j, i in enumerate(ids)}
    indices = [lookup[i] for tri in faces for i in tri]
    palette = list(TAGS.values())
    _require(all(a <= b for a, b in zip((len(ids), len(indices), len(palette)), cap)), "LOD capacity")
    frames = {i: [0.]*6 for i in ids}
    for a, b, c in faces:
        e, f = (_sub(points[i][0], points[a][0]) for i in (b, c))
        (u, v), (s, t) = (_sub(points[i][2], points[a][2]) for i in (b, c))
        det = u*t-v*s
        if abs(det) < 1e-15:
            continue
        for i in (a, b, c):
            for k in range(3):
                frames[i][k] += (e[k]*t-f[k]*v)/det
                frames[i][k+3] += (f[k]*u-e[k]*s)/det
    vertices = []
    for i in ids:
        p, n, uv, foot = points[i]
        tangent, bitangent = frames[i][:3], frames[i][3:]
        projection = _dot(n, tangent)
        tangent = _sub(tangent, [x*projection for x in n])
        if math.hypot(*tangent) < 1e-10:
            tangent = _cross(n, (1, 0, 0) if abs(n[0]) < .9 else (0, 1, 0))
        tangent = _unit(tangent)
        sign = -1 if _dot(_cross(n, tangent), bitangent) < 0 else 1
        weights, joints = zip(*((w, j) for j, w in enumerate((foot, 255-foot)) if w))
        vertices.append((p, n, (*tangent, sign), uv, weights, joints))
    return vertices, indices, palette


def foot_lods(path: Path) -> list:
    """Return high, mid and low (vertices, triangle indices, local palette)."""
    points, faces = _read(path)
    levels = [_pack(points, faces, CAPS[0])]
    for cap in CAPS[1:]:
        faces = _reduce(points, faces, cap)
        levels.append(_pack(points, faces, cap))
    return levels


def _anchor(points):
    _require(len(points) >= 3 and all(len(p) == 3 and all(map(math.isfinite, p)) for p in points),
             "foot positions")
    x, y, z = zip(*points)
    return (min(x)+max(x))/2, (min(y)+max(y))/2, min(z)


def reference_anchor(ydd_bytes):
    """Measure the positive-X foot in a validated original lower template."""
    from rsc8_drawable import Reader, inflate

    reader = Reader(inflate(ydd_bytes))
    high = reader.report()["lods"][0]
    _require(high["vertices"] == 2260, "expected original lower template")
    # Reader records the validated buffers in high VB, high IB, mid VB, ... order.
    # The position plane is the first tightly packed float3 array in each VB.
    start, end = reader.ranges[0]
    _require(end-start == 2260*60, "high vertex buffer")
    floor = high["bounds"][2]
    points = [p for p in struct.iter_unpack("<3f", reader.raw[start:start+2260*12])
              if p[0] > 0 and p[2] <= floor + .146]
    anchor = _anchor(points)
    x, y, z = zip(*points)
    _require(len(points) >= 12 and .03 <= max(x)-min(x) <= .28
             and .09 <= max(y)-min(y) <= .48 and max(z)-min(z) >= .02
             and abs(anchor[2]-floor) < .02, "implausible foot extent")
    _check_target(anchor)
    return anchor


def _check_target(target):
    _require(len(target) == 3 and all(map(math.isfinite, target))
             and .04 <= target[0] <= .32 and abs(target[1]) <= .25
             and -1.5 <= target[2] <= -.5, "implausible foot target")


def translate_foot(lods, target):
    """One rigid sole alignment for all levels. This is not a skeleton bind."""
    _check_target(target)
    _require(len(lods) == 3, "expected three LODs")
    origin = _anchor([v[0] for v in lods[0][0]])
    delta = _sub(target, origin)
    result = []
    for vertices, indices, palette in lods:
        moved = []
        for vertex in vertices:
            p = vertex[0]
            _require(len(p) == 3 and all(lo <= x <= hi for x, (lo, hi) in zip(p, BOX)),
                     "expected source left foot")
            moved.append((tuple(x+d for x, d in zip(p, delta)), *vertex[1:]))
        result.append((moved, indices, palette))
    return result, delta
