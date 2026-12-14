"""Private, self-contained hand replay contact sheet. NumPy and standard library only."""

from html import escape

import numpy as np

from skyrim_nif import require


def unit(vector):
    length = np.linalg.norm(vector)
    require(length > 1e-10, "undefined preview axis")
    return vector / length


def camera(hand, side, panels, faces):
    """One orthographic view across all stages, tilted toward the little finger."""
    joints = hand["joints"]
    up = unit(joints[2, 0] - hand["wrist"])
    across = joints[4, 0] - joints[1, 0]
    palm = unit(np.cross(across, up)) * (1 if side == "L" else -1)
    eye = unit(palm + .25 * unit(across))
    right = unit(np.cross(up, eye))
    basis = np.array([right, np.cross(right, eye), eye]).T
    vertices = np.unique(faces)
    views = [points @ basis for points in panels]
    bounds = np.concatenate([view[vertices, :2] for view in views])
    center = (bounds.max(axis=0) + bounds.min(axis=0)) / 2
    scale = 460 / np.ptp(bounds, axis=0).max()
    for view in views:
        view[:, :2] = (view[:, :2] - center) * scale + 250
        view[:, 2] *= scale
    return views


def panel(title, view, faces, groups):
    """Approximate visibility by centroid depth. Always draw flags through the surface."""
    triangles = view[faces]
    a, b, c = triangles.transpose(1, 0, 2)
    normals = np.cross(b - a, c - a)
    normals /= np.maximum(np.linalg.norm(normals, axis=1, keepdims=True), 1e-20)
    brightness = np.abs(normals @ unit(np.array([-.4, -.5, 1.])))
    colors = (np.array([36, 53, 71]) + brightness[:, None] * [150, 158, 160]).astype(int)
    paths = ["M%.2f %.2fL%.2f %.2f %.2f %.2fZ" % tuple(t[:, :2].flat) for t in triangles]
    yield f'<figure><figcaption>{title}</figcaption><svg viewBox="0 0 500 500">'
    for i in triangles[:, :, 2].mean(axis=1).argsort(kind="stable"):
        color = "#%02x%02x%02x" % tuple(colors[i])
        yield f'<path d="{paths[i]}" fill="{color}" stroke="{color}" stroke-width=".6"/>'
    for kind, indices in groups:
        yield f'<g class="flags {kind}">'
        for i, face_id in indices:
            yield f'<path d="{paths[i]}"><title>{kind} face {face_id}</title></path>'
        yield '</g>'
    yield '</svg>'
    for kind, indices in groups:
        ids = ", ".join(str(face_id) for _, face_id in indices)
        yield (f'<details><summary class="{kind}">{len(indices)} {kind}</summary>'
               f'{ids or "No flagged faces"}</details>')
    yield '</figure>'


STYLE = """
body{background:#101821;color:#edf6ff;font:16px system-ui;margin:3vw auto;width:94%;max-width:1440px}
section{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:12px}
figure{background:#1a2938;padding:16px;border-radius:10px;margin:0}
figcaption,h2{font-weight:600}svg{display:block;width:100%}
summary,label{cursor:pointer}details,p{color:#c0cfde;overflow-wrap:anywhere}
.guarded{color:#ffbe42}.reversed{color:#ff5978}.zero{color:#43e5ea}
.flags{fill:currentColor;stroke:currentColor;stroke-width:1.8;stroke-linejoin:round}
.flags path:hover{stroke:white;stroke-width:4}
input:not(:checked)~section .flags{display:none}
@media(max-width:740px){section{grid-template-columns:1fr}}
"""


def write_preview(out, mesh, study, evidence):
    """Consume only the current conversion and replay, without loading external snapshots."""
    faces = np.asarray(mesh["indices"]).reshape(-1, 3)
    rest = np.array([v["pos"] for v in mesh["vertices"]])
    fit = evidence["fit"]
    require(len(study["guarded"]) == fit["hand_faces_guarded"], "guard count mismatch")
    header = f"""<!doctype html><meta charset="utf-8"><title>Hand replay</title><style>{STYLE}</style>
<h1>Hand replay &middot; offline-only</h1>
<p>{escape(evidence["hand"])} / {escape(fit["shape"])} &middot; {escape(evidence["skeleton"])}
<br>Mesh SHA-256 &nbsp; <code>{evidence["mesh_sha256"]}</code></p>
<p>Amber marks the same initially guarded triangles across all three fit stages.
Each motion panel shows its own worst frame. Red marks reversals and cyan marks zero projections.
Highlights include hidden faces. Hover for a triangle ID or expand a count for all IDs.</p>
<input id="show" type="checkbox" checked><label for="show"> Show highlights</label>"""
    with (out / "preview.html").open("w", encoding="utf8", newline="\n") as page:
        print(header, file=page)
        for side, label in (("L", "Left"), ("R", "Right")):
            hand = study[side]
            ids = hand["face_ids"]
            local = {face: i for i, face in enumerate(ids)}

            def group(kind, flagged):
                return kind, [(local[f], f) for f in flagged]

            guarded = group("guarded", np.intersect1d(ids, study["guarded"]))
            panels = [("Source", study["source"], [guarded]),
                      ("Weighted fit", study["weighted"], [guarded]),
                      ("After guard", rest, [guarded])]
            for gesture in ("palm", "fist", "pinch"):
                frame = hand[gesture]
                worst = evidence["sweeps"][f"{side}-{gesture}"]["worst"]
                groups = [group(k, frame[k + "_ids"]) for k in ("reversed", "zero")]
                require(frame["step"] == worst["step"] and
                        all(len(g) == worst[k] for k, g in groups), "motion snapshot mismatch")
                title = f'{gesture.title()} &middot; step {frame["step"]} &middot; min {worst["min_ratio"]:.3g}'
                panels.append((title, frame["posed"], groups))
            subset = faces[ids]
            views = camera(hand, side, [points for _, points, _ in panels], subset)
            print(f"<h2>{label} hand</h2><section>", file=page)
            for (title, _, groups), view in zip(panels, views, strict=True):
                page.writelines(panel(title, view, subset, groups))
            print("</section>", file=page)
