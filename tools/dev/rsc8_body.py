"""Private offline diagnostic: fit imported body surfaces under existing clothing.
No head, separate hands or feet, wardrobe edits, deployment or render path.
Template bounds estimate rest space only. They do not recover a native bind pose.
"""
import argparse
import json
import math
from pathlib import Path
import struct
import tempfile

import rsc8_foot as geom
import rsc8_pair as pair
from rsc8_texture import require, read, sha

# backlot-bridge/bones.rs -> backlot-native/bone_map.rs core RDR2 pairs
BONES = {0: 0, 11816: 56200, 23553: 14410, 24816: 14411, 24817: 14412,
         24818: 14413, 39317: 14284, 31086: 21030, 64729: 30226, 45509: 37873,
         61163: 53675, 18905: 34606, 10706: 54802, 40269: 46065, 28252: 54187,
         57005: 22798, 58271: 65478, 63931: 55120, 14201: 45454,
         51826: 6884, 36864: 43312, 52301: 33646}
ARMS = {37873, 53675, 34606, 46065, 54187, 22798}


def skin(tags, ids, weights):
    require(max(ids) < len(tags) and min(weights) >= 0 and abs(sum(weights)-1) <= .01, "skin")
    merged = {}
    for j, w in zip(ids, weights):
        if w:
            merged[tags[j]] = merged.get(tags[j], 0.) + w
    exact = {k: w*255/sum(weights) for k, w in merged.items()}
    result = {k: int(v) for k, v in exact.items()}
    for k in sorted(exact, key=lambda k: result[k]-exact[k])[:255-sum(result.values())]:
        result[k] += 1
    return tuple(sorted((k, w) for k, w in result.items() if w))


def parse(data, bone_map=BONES):
    require(32 <= len(data) <= 8 << 20, "file size")
    magic, ver, flags, nv, ni, nb, nm, mats, reserved = struct.unpack_from("<4sHHII4H", data)
    require((magic, ver, flags, nm, reserved) == (b"BMES", 1, 0, 0, 0), "static v1 required")
    require(0 < nv <= 64000 and 0 < ni <= 350000 and not ni % 3 and 0 < nb <= 22, "counts")
    require(len(data) == 32 + nb*68 + nv*64 + ni*4, "size")
    require(geom._fnv(memoryview(data)[:-8]) == int.from_bytes(data[-8:], "little"), "checksum")
    tags = []
    offset = 24
    for _ in range(nb):
        tag, *matrix = struct.unpack_from("<H2x16f", data, offset)
        target = bone_map.get(tag)
        require(type(target) is int and 0 <= target <= 0xffff and target not in tags
                and all(map(math.isfinite, matrix)), "palette")
        tags.append(target)
        offset += 68
    points, skins = {}, {}
    for i in range(nv):
        row = struct.unpack_from("<8f4H4fIB3x", data, offset)
        offset += 64
        p, n, uv = row[:3], row[3:6], row[6:8]
        require(all(map(math.isfinite, row)) and row[-1] < mats and max(map(abs, uv)) <= 32, "vertex")
        require(abs(p[0]) < .8 and abs(p[1]) < .5 and .03 < p[2] < 1.85, "body extent")
        require(.95 <= math.hypot(*n) <= 1.05, "normal")
        skins[i] = skin(tags, row[8:12], row[12:16])
        points[i] = p, geom._unit(n), uv, max(skins[i], key=lambda kw: kw[1])[0]
    faces = list(struct.iter_unpack("<3I", memoryview(data)[offset:-8]))
    require(all(max(t) < nv for t in faces), "indices")
    return points, skins, faces


def fit(points, upper, lower):
    # The source ends at the ankle. Reserve the bottom 9 cm for the native foot.
    top, ankle = upper[6], lower[2]+.09
    z = [p[2] for p, *_ in points.values()]
    require(1.2 < max(z)-min(z) < 1.7 and .3 < top < .6 and -1.1 < ankle < -.7, "rest frame")
    scale = (top-ankle)/(max(z)-min(z))
    shift = ankle-min(z)*scale
    # Keep girth and bilateral proportions. Align the sagittal center near the waist.
    belt = [p[1] for p, *_ in points.values() if abs(p[2]*scale+shift-.04) < .04 and abs(p[0]) < .16]
    require(belt, "waist")
    dy = -(min(belt)+max(belt))/2
    for i, ((x, y, z), n, uv, tag) in points.items():
        points[i] = ((x, y+dy, z*scale+shift), geom._unit((n[0], n[1], n[2]/scale)), uv, tag)
    return dict(scale_z=scale, translation=[0, dy, shift])


def center(points):
    require(len(points) >= 3, "insufficient landmark samples")
    return tuple((min(c)+max(c))/2 for c in zip(*points))


def reference(raw, upper):
    reader = pair.drawable.Reader(pair.drawable.inflate(raw))
    high = reader.report()["lods"][0]
    n = high["vertices"]
    start = reader.ranges[0][0]
    points = [reader.read(start+i*12, "3f") for i in range(n)]
    if not upper:
        ankle = high["bounds"][2]+.09
        return [center([p for p in points if p[0]*side > 0 and abs(p[2]-ankle) < .016])
                for side in (1, -1)]
    targets = []
    for side, tag in ((1, 34606), (-1, 22798)):
        hand = [p for i, p in enumerate(points)
                if high["palette"][reader.read(start+28*n+4*i, "B")[0]] == tag]
        # Proximal third of primary hand skin, measured toward the elbow.
        cut = sorted(p[1] for p in hand)[len(hand)*2//3] if hand else math.inf
        wrist = center([p for p in hand if p[1] >= cut])
        elbow = center([p for p in points if abs(p[0]*side-wrist[0]*side*.68) < .012])
        targets.append((wrist, elbow))
    return targets


def ramp(x, start, end):
    t = min(1., max(0., (x-start)/(end-start)))
    return t*t*(3-2*t), 6*t*(1-t)/(end-start)


def adjust(points, templates):
    arms, ankles = reference(templates[0], True), reference(templates[1], False)
    locks, landmarks = set(), {}
    for side, (wrist, elbow), ankle in zip((1, -1), arms, ankles):
        arm = [i for i, (p, _, _, tag) in points.items() if tag in ARMS and p[0]*side > 0]
        leg = [i for i, (p, *_) in points.items() if p[0]*side > 0 and p[2] < -.75]
        require(arm and leg, "missing limb")
        wrist_z = min(points[i][0][2] for i in arm)
        ankle_z = min(points[i][0][2] for i in leg)
        wrist_ids = [i for i in arm if points[i][0][2] <= wrist_z+.035]
        ankle_ids = [i for i in leg if points[i][0][2] <= ankle_z+.025]
        elbow_ids = [i for i in arm if abs(points[i][0][2]-.115) <= .018
                     and abs(points[i][0][0]) >= .265]
        def offset(ids, target):
            return geom._sub(target, center([points[i][0] for i in ids]))
        dw, de, da = offset(wrist_ids, wrist), offset(elbow_ids, elbow), offset(ankle_ids, ankle)
        require(max(math.hypot(*v) for v in (dw, de, da)) < .3, "landmark displacement")
        for name, ids, target in (("wrist", wrist_ids, wrist), ("ankle", ankle_ids, ankle),
                                  ("elbow", elbow_ids, elbow)):
            anchors = set()
            for k in range(3):
                for fn in (min, max):
                    anchors.add(fn(ids, key=lambda i: points[i][0][k]))
            locks.update(anchors)
            landmarks[name + ("_l" if side == 1 else "_r")] = (anchors, target)
        for i, (p, normal, uv, tag) in points.items():
            x, y, z = p
            if x*side <= 0:
                continue
            # Smooth spatial weights avoid kinks at the discrete skin partition.
            mask, mx = ramp(x*side, .19, .27)
            leg_w, leg_z = ramp(z, -.42, -.85)
            bend, bend_z = ramp(z, .095, wrist_z+.036)
            reach, reach_z = ramp(z, .36, .135)
            fade, fade_z = ramp(z, -.24, -.075)
            arm_w, arm_z = reach*fade, reach_z*fade+reach*fade_z
            shift, dx, dz = [], [], []
            for w, e, a in zip(dw, de, da):
                d = e + bend*(w-e)
                shift.append(mask*arm_w*d + leg_w*a)
                dx.append(side*mx*arm_w*d)
                dz.append(mask*(arm_z*d+arm_w*bend_z*(w-e)) + leg_z*a)
            # Inverse transpose via cofactor columns for the deformation Jacobian.
            u = (1+dx[0], dx[1], dx[2])
            v = (0., 1., 0.)
            w = (dz[0], dz[1], 1+dz[2])
            require(geom._dot(u, geom._cross(v, w)) > .05, "folded rest frame")
            columns = geom._cross(v, w), geom._cross(w, u), geom._cross(u, v)
            new_n = geom._unit([geom._dot(normal, row) for row in zip(*columns)])
            points[i] = tuple(a+b for a, b in zip(p, shift)), new_n, uv, tag
    neck = [i for i, (p, *_) in points.items() if p[2] > .44 and abs(p[0]) < .1]
    require(neck, "neck")
    for k in range(3):
        for fn in (min, max):
            locks.add(fn(neck, key=lambda i: points[i][0][k]))
    errors = {name: math.dist(center([points[i][0] for i in ids]), target)*1000
              for name, (ids, target) in landmarks.items()}
    return locks, errors



def split(points, faces):
    halves = ([], [])
    for tri in faces:
        upper = any(points[i][3] in ARMS for i in tri) or sum(points[i][0][2] for i in tri) >= .12
        halves[0 if upper else 1].append(tri)
    sets = [{i for t in half for i in t} for half in halves]
    seam = sets[0] & sets[1]
    require(len(seam) >= 3, "no waist seam")
    return halves, seam


def pack(points, skins, faces, cap):
    ids = sorted({i for tri in faces for i in tri})
    palette = sorted({tag for i in ids for tag, w in skins[i]})
    require(len(palette) <= cap[2], "palette capacity")
    # Reuse tangent generation, replacing the diagnostic two-joint skin.
    samples = {i: (*points[i][:3], 255) for i in ids}
    vertices, indices, _ = geom._pack(samples, faces, cap)
    for j, i in enumerate(ids):
        joints, weights = zip(*((palette.index(tag), w) for tag, w in skins[i]))
        vertices[j] = (*vertices[j][:4], weights, joints)
    return vertices, indices, palette


def convert(data, templates):
    points, skins, faces = parse(data)
    profiles = [pair.drawable.inspect_ydd(raw)["lods"] for raw in templates]
    transform = fit(points, profiles[0][0]["bounds"], profiles[1][0]["bounds"])
    locks, errors = adjust(points, templates)
    valid = []
    for tri in faces:
        normal = geom._face(points, tri)
        avg = tuple(map(sum, zip(*(points[i][1] for i in tri))))
        if math.hypot(*normal) > 1e-12 and geom._dot(normal, avg) > 0:
            valid.append(tri)
    require(len(valid) >= .98*len(faces), "inconsistent source winding")
    stats = dict(transform=transform, endpoint_error_mm=errors, source_vertices=len(points), source_triangles=len(faces),
                 excluded_faces=len(faces)-len(valid), seam_vertices=[])
    levels = [[], []]
    faces = valid
    for a, b in zip(*profiles):
        caps = [(r["vertices"], r["indices"], len(r["palette"])) for r in (a, b)]
        # Reduce across the waist first, then lock every shared vertex on both sides.
        faces = geom._reduce(points, faces, tuple(sum(v) for v in zip(*caps)), locked=locks)
        halves, seam = split(points, faces)
        stats["seam_vertices"].append(len(seam))
        retained = set()
        for dest, half, cap in zip(levels, halves, caps):
            reduced = geom._reduce(points, half, cap, locked=seam | locks)
            require(seam <= {i for t in reduced for i in t}, "lost seam")
            for tri in reduced:
                normal = geom._face(points, tri)
                avg = tuple(map(sum, zip(*(points[i][1] for i in tri))))
                require(geom._dot(normal, avg) > 0, "inverted face")
            retained.update(i for t in reduced for i in t)
            dest.append(pack(points, skins, reduced, cap))
        require(locks <= retained, "lost endpoint")
    return levels, stats


def inputs(body_set):
    raw = read(body_set / "body-set.json", 1 << 20)
    try:
        manifest = json.loads(raw)
        require(type(manifest["schema_version"]) is int and manifest["schema_version"] == 1
                and manifest["mode"] == "textured" and manifest["uv_origin"] == "top-left"
                and manifest["sex"] in ("male", "female"), "body schema")
        part = manifest["parts"]["body"]
        diffuse = part["textures"]["diffuse"]
        require(part["file"] == "body.bmesh" and diffuse["file"] == "body-diffuse.dds"
                and diffuse["status"] == "resolved", "body inputs")
        data = read(body_set / "body.bmesh", 8 << 20)
        require(sha(data) == part["sha256"], "body hash")
        dds = body_set / "body-diffuse.dds"
        require(sha(read(dds, 128 << 20)) == diffuse["sha256"], "diffuse hash")
        return data, dds, dict(manifest=sha(raw), mesh=sha(data), diffuse=diffuse["sha256"])
    except (KeyError, TypeError) as exc:
        raise ValueError("body manifest") from exc


def build(template, body_set, out_dir):
    data, dds, sources = inputs(body_set)
    key = "bl_" + sources["manifest"][:10]
    folder = out_dir / key
    require(out_dir.is_dir() and not out_dir.is_symlink() and not folder.exists(), "output directory")
    upper, lower, sources["template"] = pair.select_drawable(template, True)
    levels, stats = convert(data, (upper, lower))
    report = dict(status="offline-only", registered=False, sources_sha256=sources, geometry=stats,
                  resources={}, limits=["Rest-space estimate only. No native skeleton bind validation.",
                  "Lossy edge reduction with shared waist vertices per level. UV seams can change.",
                  "Body diffuse only. No separate hands, feet, head or clothing assets."])
    resources = {}
    with tempfile.TemporaryDirectory() as tmp:
        for suffix, source, lods in zip(("_u", "_l"), (upper, lower), levels):
            name = key + suffix
            diffuse = name + "_ab"
            ydd = pair.rsc8_sleeve.build(source, name, diffuse, lods)
            model = pair.drawable.inspect_ydd(ydd)
            built = pair.texture.build(template, diffuse, Path(tmp), dds=dds)
            require(built["sources"]["archive_sha256"] == sources["template"] and
                    built["sources"]["dds_sha256"] == sources["diffuse"], "input changed")
            pair.verify_pair(name, lods, model, built["resource"])
            ytd = read(Path(built["output"]), pair.texture.MAX_YTD)
            for filename, payload, info in [(name+".ydd", ydd, model), (diffuse+".ytd", ytd, built["resource"])]:
                resources[filename] = payload
                report["resources"][filename] = dict(joaat=f"{pair.joaat(filename[:-4]):08x}",
                                                       bytes=len(payload), sha256=sha(payload), details=info)
    hashes = {r["joaat"] for r in report["resources"].values()}
    require(len(hashes) == 4 and "00000000" not in hashes, "resource hash collision")
    folder.mkdir()
    for filename, payload in resources.items():
        with (folder / filename).open("xb") as f:
            require(f.write(payload) == len(payload), "short write")
        require(read(folder / filename, len(payload)) == payload, "resource readback")
    with (folder / "report.json").open("x", encoding="utf-8") as f:
        json.dump(report, f, indent=2)
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("template", type=Path)
    parser.add_argument("--body-set", type=Path, required=True)
    parser.add_argument("--out-dir", type=Path, required=True)
    args = parser.parse_args()
    print(json.dumps(build(args.template, args.body_set, args.out_dir), indent=2))
