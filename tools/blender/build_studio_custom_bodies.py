#!/usr/bin/env python3
"""Studio-quality custom 3-orifice human body builder for Backlot (`Blender 4.x / 5.3`).

Builds realistic Female Receiver and Male Initiator custom bodies derived from
Blender Studio's official CC0 Human Base Meshes Bundle (`v1.4.1`):
- Applies Multires Level 1 (`42k+` quads) for full sculpted anatomical fidelity
- Aligns A-pose arms into canonical `rage9_biped_v1` T-pose via topological 3-island
  armpit separation + upper-shoulder Discrete Harmonic Diffusion + Dual-Quaternion skinning
- Integrates CC0 eyeballs with realistic Sclera, Iris, and Pupil materials (`slots 8..10`)
- Preserves 100% untouched artist face/mouth sculpts at rest; isolates the closed mouth bag
  via `BVHTree` `-Y` forward occlusion and drives jaw/lip morphs via corner-routed Dijkstra masks
- Carves spike-free, closed-at-rest, non-intersecting parallel-ascending `vaginal` & `anal`
  canals whose rectovaginal septum clearance is verified at rest and at max dilation against
  `kit.SEPTUM_MIN_REST_MM` / `kit.SEPTUM_MIN_DILATED_MM` (a missing measurement fails the build)
- Authors all 15 canonical semantic corrective Shape Keys (`MORPH_CHANNELS`)
- Binds smooth 4-bone-max normalized weights to the `rage9_biped_v1` + Tier 1 + orifice rig
- Builds the `BacklotCustomBodyQA` inspection scene with balanced studio lighting & cameras
"""

from __future__ import annotations

from collections import deque
import heapq
import math
import sys
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Set, Tuple

import bpy
import bmesh
from mathutils import Euler, Matrix, Vector
from mathutils.bvhtree import BVHTree

THIS_DIR = Path(__file__).resolve().parent
REPO_ROOT = THIS_DIR.parent.parent
if str(THIS_DIR) not in sys.path:
    sys.path.insert(0, str(THIS_DIR))

import backlot_body_kit as kit  # noqa: E402

DEFAULT_BUNDLE_PATH = (
    REPO_ROOT
    / ".cache"
    / "assets"
    / "human-base-meshes"
    / "extracted"
    / "human-base-meshes-bundle-v1.4.1"
    / "human_base_meshes_bundle.blend"
)
DEFAULT_BLEND_OUT = REPO_ROOT / "showcase" / "phase1-pocs" / "custom-body-qa" / "custom_body_qa_models.blend"
DEFAULT_PACK_DIR = REPO_ROOT / "showcase" / "phase1-pocs" / "custom-body-qa" / "packs" / "backlot.poc.custom-body-qa"


def _smoothstep(edge0: float, edge1: float, x: float) -> float:
    if edge1 <= edge0:
        return 1.0 if x >= edge1 else 0.0
    t = max(0.0, min(1.0, (x - edge0) / (edge1 - edge0)))
    return t * t * (3.0 - 2.0 * t)


def _gauss(d: float, sigma: float) -> float:
    if sigma <= 1e-8:
        return 0.0
    u = d / sigma
    return math.exp(-0.5 * u * u)


def _set_bsdf_input(bsdf: Any, names: Sequence[str], value: Any) -> None:
    if bsdf is None:
        return
    for n in names:
        inp = bsdf.inputs.get(n)
        if inp is not None:
            try:
                inp.default_value = value
            except Exception:
                pass
            return


def _make_studio_materials(prefix: str, skin_tone: Tuple[float, float, float]) -> List[bpy.types.Material]:
    """Create 11 physically grounded linear-RGB Principled BSDF materials (`0..7` Backlot + `8..10` Eye)."""
    sr, sg, sb = skin_tone
    # Subtle, skin-harmonious lip shade & matte-moist interior mucosa (no plastic/chrome reflections)
    lip_col = (sr * 0.90, sg * 0.74, sb * 0.86, 1.0)
    mucosa_col = (0.24, 0.06, 0.08, 1.0)
    rim_col = (sr * 0.92, sg * 0.85, sb * 0.88, 1.0)
    canal_col = (0.22, 0.06, 0.07, 1.0)

    specs: List[Tuple[str, Tuple[float, float, float, float], float, float, float]] = [
        ("Skin", (sr, sg, sb, 1.0), 0.44, 0.42, 0.20),          # 0
        ("OralLip", lip_col, 0.34, 0.46, 0.16),                 # 1
        ("OralMucosa", mucosa_col, 0.55, 0.22, 0.08),           # 2
        ("VaginalRim", rim_col, 0.44, 0.40, 0.18),              # 3
        ("VaginalCanal", canal_col, 0.55, 0.22, 0.08),          # 4
        ("AnalRim", rim_col, 0.44, 0.40, 0.18),                 # 5
        ("AnalCanal", canal_col, 0.55, 0.22, 0.08),             # 6
        ("Limbs", (sr, sg, sb, 1.0), 0.44, 0.42, 0.20),         # 7
        ("EyeSclera", (0.86, 0.84, 0.82, 1.0), 0.08, 0.75, 0.05),  # 8
        ("EyeIris", (0.14, 0.08, 0.04, 1.0), 0.06, 0.85, 0.0),     # 9
        ("EyePupil", (0.01, 0.01, 0.01, 1.0), 0.04, 0.90, 0.0),    # 10
    ]

    mats: List[bpy.types.Material] = []
    for suffix, col, rough, spec, sss in specs:
        mat = bpy.data.materials.new(name=f"{prefix}_{suffix}")
        if getattr(mat, "node_tree", None) is None:
            mat.use_nodes = True
        bsdf = mat.node_tree.nodes.get("Principled BSDF") if mat.node_tree else None
        if bsdf is not None:
            _set_bsdf_input(bsdf, ("Base Color",), col)
            _set_bsdf_input(bsdf, ("Roughness",), rough)
            _set_bsdf_input(bsdf, ("Specular IOR Level", "Specular"), spec)
            if sss > 0.0:
                _set_bsdf_input(bsdf, ("Subsurface Weight", "Subsurface"), sss)
                _set_bsdf_input(bsdf, ("Subsurface Scale",), 0.006)
                _set_bsdf_input(bsdf, ("Subsurface Radius",), (1.0, 0.35, 0.20))
        mats.append(mat)
    return mats


def _load_cc0_body_and_eyes(
    bundle_path: Path,
    collection_name: str,
    body_obj_name: str,
    target_height_m: float,
    multires_level: int = 1,
) -> Tuple[bpy.types.Object, List[bpy.types.Object]]:
    """Import a CC0 realistic body + its two eyes, bake Multires, normalize to origin + height."""
    if not bundle_path.is_file():
        raise FileNotFoundError(f"CC0 human base meshes bundle not found at {bundle_path}")

    with bpy.data.libraries.load(str(bundle_path), link=False) as (_df, dt):
        dt.collections = [collection_name]

    loaded_col = dt.collections[0] if dt.collections else None
    if loaded_col is None:
        raise RuntimeError(f"Collection '{collection_name}' missing from {bundle_path}")

    body_obj: Optional[bpy.types.Object] = None
    eye_objs: List[bpy.types.Object] = []
    for o in list(loaded_col.all_objects):
        if o.type != "MESH":
            continue
        if ".eye." in o.name.lower():
            eye_objs.append(o)
        elif o.name == body_obj_name or o.name.startswith(body_obj_name + "."):
            body_obj = o

    if body_obj is None:
        raise RuntimeError(f"Object '{body_obj_name}' missing from collection '{collection_name}'")

    scene = bpy.context.scene
    for o in [body_obj] + eye_objs:
        if o.name not in scene.collection.objects:
            scene.collection.objects.link(o)
    bpy.context.view_layer.update()

    body_inv = body_obj.matrix_world.inverted()
    eye_rel_mats = [(eo, body_inv @ eo.matrix_world.copy()) for eo in eye_objs]

    body_obj.parent = None
    body_obj.matrix_world = Matrix.Identity(4)

    mr = next((m for m in body_obj.modifiers if m.type == "MULTIRES"), None)
    if mr is not None:
        mr.levels = min(multires_level, mr.total_levels)
        mr.sculpt_levels = mr.levels
        mr.render_levels = mr.levels
        bpy.ops.object.select_all(action="DESELECT")
        body_obj.select_set(True)
        bpy.context.view_layer.objects.active = body_obj
        bpy.ops.object.modifier_apply(modifier=mr.name)

    for o in list(loaded_col.all_objects):
        if o is not body_obj and o not in eye_objs:
            m = o.data
            t = o.type
            bpy.data.objects.remove(o, do_unlink=True)
            if t == "MESH" and m and m.users == 0:
                bpy.data.meshes.remove(m, do_unlink=True)
    bpy.data.collections.remove(loaded_col, do_unlink=True)

    zs = [v.co.z for v in body_obj.data.vertices]
    z_min, z_max = min(zs), max(zs)
    cur_h = z_max - z_min
    scale = float(target_height_m) / max(cur_h, 1e-4)

    for v in body_obj.data.vertices:
        v.co.x *= scale
        v.co.y *= scale
        v.co.z = (v.co.z - z_min) * scale
    body_obj.data.update()

    for eo, rel_mat in eye_rel_mats:
        eo.parent = None
        eo.matrix_world = Matrix.Identity(4)
        for v in eo.data.vertices:
            p = rel_mat @ v.co
            v.co = Vector((p.x * scale, p.y * scale, (p.z - z_min) * scale))
        eo.data.update()

    return (body_obj, eye_objs)


def _find_armpit_3islands(
    verts_co: Sequence[Vector],
    edges: Sequence[Tuple[int, int]],
    h: float,
    s: float,
) -> Tuple[float, Set[int], Set[int], Set[int]]:
    """Scan downward from `0.80*h` to find highest `z_cut` where lower mesh splits into 3 clean islands:
    `torso_island` (with x=0, includes hips/legs/feet), `arm_l_island` (+X), and `arm_r_island` (-X)."""
    for frac in [0.78 - 0.01 * step for step in range(20)]:
        z_cut = frac * h
        valid = {i for i, p in enumerate(verts_co) if p.z < z_cut}
        adj: Dict[int, List[int]] = {i: [] for i in valid}
        for a, b in edges:
            if a in valid and b in valid:
                adj[a].append(b)
                adj[b].append(a)
        seen: Set[int] = set()
        comps: List[Set[int]] = []
        for i in valid:
            if i not in seen:
                q: deque[int] = deque([i])
                seen.add(i)
                c: Set[int] = set()
                while q:
                    u = q.popleft()
                    c.add(u)
                    for w in adj[u]:
                        if w not in seen:
                            seen.add(w)
                            q.append(w)
                if len(c) > 500:
                    comps.append(c)
        if len(comps) >= 3:
            torso = min(comps, key=lambda c: abs(sum(verts_co[i].x for i in c) / len(c)))
            others = [c for c in comps if c is not torso]
            arm_l = max(others, key=lambda c: sum(verts_co[i].x for i in c) / len(c))
            arm_r = min(others, key=lambda c: sum(verts_co[i].x for i in c) / len(c))
            if sum(verts_co[i].x for i in arm_l) > 0 and sum(verts_co[i].x for i in arm_r) < 0:
                return (z_cut, torso, arm_l, arm_r)

    raise RuntimeError("Failed to find clean 3-island armpit split below shoulder level")


def _repose_apose_arms_to_tpose(mesh_obj: bpy.types.Object) -> None:
    """Smoothly rotate A-pose arms into horizontal T-pose using 3-Island Armpit Split
    + Upper-Shoulder Discrete Harmonic Diffusion + Dual Quaternion skinning."""
    verts_co = [v.co.copy() for v in mesh_obj.data.vertices]
    n_verts = len(verts_co)
    h = max(p.z for p in verts_co)
    s = h / 1.70
    edges = [(e.vertices[0], e.vertices[1]) for e in mesh_obj.data.edges]

    # 1. Exact 3-island topological split below armpit arch
    z_cut, torso_island, arm_l_island, arm_r_island = _find_armpit_3islands(verts_co, edges, h, s)

    def _island_landmarks(arm_ids: Set[int], side_sign: float) -> Dict[str, Vector]:
        arm_pts = [verts_co[i] for i in arm_ids]
        top_slice = [p for p in arm_pts if p.z >= z_cut - 0.030 * s]
        sh_avg = sum(top_slice, Vector()) / max(1, len(top_slice))
        # Anatomical humeral head pivot sits ~5.2 cm above armpit crease inside deltoid
        sh = Vector((sh_avg.x * 0.92, sh_avg.y, z_cut + 0.052 * s))
        tip = max(arm_pts, key=lambda p: p.x * side_sign)
        arm_span = abs(tip.x - sh.x)
        el_pts = [p for p in arm_pts if (sh.x * side_sign + 0.34 * arm_span) <= p.x * side_sign <= (sh.x * side_sign + 0.44 * arm_span)]
        wr_pts = [p for p in arm_pts if (sh.x * side_sign + 0.72 * arm_span) <= p.x * side_sign <= (sh.x * side_sign + 0.80 * arm_span)]
        el = (sum(el_pts, Vector()) / len(el_pts)) if el_pts else sh.lerp(tip, 0.38)
        wr = (sum(wr_pts, Vector()) / len(wr_pts)) if wr_pts else sh.lerp(tip, 0.76)
        return {"sh": sh, "el": el, "wr": wr, "tip": tip}

    lm_l = _island_landmarks(arm_l_island, +1.0)
    lm_r = _island_landmarks(arm_r_island, -1.0)
    sh_z = 0.5 * (lm_l["sh"].z + lm_r["sh"].z)

    # 2. Surface harmonic diffusion ONLY in the tight upper shoulder band above `z_cut`
    adj: List[List[int]] = [[] for _ in range(n_verts)]
    for a, b in edges:
        adj[a].append(b)
        adj[b].append(a)

    def _solve_upper_collar(arm_ids: Set[int], opp_arm_ids: Set[int], sh: Vector, side_sign: float) -> Tuple[List[float], List[int]]:
        sh_x = abs(sh.x)
        u = [0.0] * n_verts
        unlocked: List[int] = []
        for vi, p in enumerate(verts_co):
            if vi in torso_island or vi in opp_arm_ids:
                u[vi] = 0.0
                continue
            if vi in arm_ids:
                u[vi] = 1.0
                continue
            # Above z_cut: wrong side, medial chest/neck (`ax < 0.125*s`), or high trapezius locked to 0.0
            ax = abs(p.x)
            if (p.x * side_sign) <= 0.0 or ax < 0.095 * s or p.z > z_cut + 0.175 * s:
                u[vi] = 0.0
            elif ax > sh_x + 0.065 * s:
                u[vi] = 1.0
            else:
                u[vi] = 0.5
                unlocked.append(vi)

        for _ in range(40):
            for vi in unlocked:
                nbrs = adj[vi]
                if nbrs:
                    u[vi] = sum(u[nb] for nb in nbrs) / len(nbrs)
        return (u, unlocked)

    u_l, unl_l = _solve_upper_collar(arm_l_island, arm_r_island, lm_l["sh"], +1.0)
    u_r, unl_r = _solve_upper_collar(arm_r_island, arm_l_island, lm_r["sh"], -1.0)
    collar_vert_ids = sorted(set(unl_l) | set(unl_r))

    # 3. Build lightweight pose armature & assign normalized weights
    arm_data = bpy.data.armatures.new("TMP_TPOSE_ARM")
    arm_obj = bpy.data.objects.new("TMP_TPOSE_ARM", arm_data)
    bpy.context.scene.collection.objects.link(arm_obj)
    arm_obj.select_set(True)
    bpy.context.view_layer.objects.active = arm_obj

    bpy.ops.object.mode_set(mode="EDIT")
    eb = arm_data.edit_bones

    def _add_bone(bname: str, head: Vector, tail: Vector, parent_name: Optional[str] = None) -> None:
        b = eb.new(bname)
        b.head = head
        b.tail = tail
        b.use_deform = True
        if parent_name and parent_name in eb:
            b.parent = eb[parent_name]
            b.use_connect = False

    _add_bone("TORSO_ANCHOR", Vector((0.0, 0.0, 0.50 * h)), Vector((0.0, -0.01 * s, 0.86 * h)), None)
    _add_bone("CLAV_L", Vector((0.035 * s, -0.01, sh_z - 0.01)), lm_l["sh"], "TORSO_ANCHOR")
    _add_bone("UARM_L", lm_l["sh"], lm_l["el"], "CLAV_L")
    _add_bone("FARM_L", lm_l["el"], lm_l["wr"], "UARM_L")
    _add_bone("HAND_L", lm_l["wr"], lm_l["tip"], "FARM_L")

    _add_bone("CLAV_R", Vector((-0.035 * s, -0.01, sh_z - 0.01)), lm_r["sh"], "TORSO_ANCHOR")
    _add_bone("UARM_R", lm_r["sh"], lm_r["el"], "CLAV_R")
    _add_bone("FARM_R", lm_r["el"], lm_r["wr"], "UARM_R")
    _add_bone("HAND_R", lm_r["wr"], lm_r["tip"], "FARM_R")
    bpy.ops.object.mode_set(mode="OBJECT")

    mesh_obj.vertex_groups.clear()
    vg_names = ("TORSO_ANCHOR", "CLAV_L", "UARM_L", "FARM_L", "HAND_L", "CLAV_R", "UARM_R", "FARM_R", "HAND_R")
    vgs = {n: mesh_obj.vertex_groups.new(name=n) for n in vg_names}

    for vi, p in enumerate(verts_co):
        wl, wr_val = u_l[vi], u_r[vi]
        if wl >= wr_val and wl > 1e-5:
            side, lm, w_arm = "L", lm_l, min(1.0, max(0.0, wl))
        elif wr_val > 1e-5:
            side, lm, w_arm = "R", lm_r, min(1.0, max(0.0, wr_val))
        else:
            vgs["TORSO_ANCHOR"].add([vi], 1.0, "REPLACE")
            continue

        w_torso = 1.0 - w_arm
        w_clav = 0.28 * 4.0 * w_arm * (1.0 - w_arm)
        w_rem = max(0.0, w_arm - w_clav)

        el_axis = (lm["wr"] - lm["el"]).normalized()
        wr_axis = (lm["tip"] - lm["wr"]).normalized()
        el_blend = _smoothstep(-0.040 * s, 0.040 * s, (p - lm["el"]).dot(el_axis))
        wr_blend = _smoothstep(-0.030 * s, 0.030 * s, (p - lm["wr"]).dot(wr_axis))

        w_uarm = w_rem * (1.0 - el_blend)
        w_fore = w_rem * el_blend
        w_farm = w_fore * (1.0 - wr_blend)
        w_hand = w_fore * wr_blend

        pairs = (
            ("TORSO_ANCHOR", w_torso),
            (f"CLAV_{side}", w_clav),
            (f"UARM_{side}", w_uarm),
            (f"FARM_{side}", w_farm),
            (f"HAND_{side}", w_hand),
        )
        total = sum(max(0.0, val) for _, val in pairs)
        for gn, val in pairs:
            if val > 1e-6:
                vgs[gn].add([vi], val / max(total, 1e-8), "REPLACE")

    arm_mod = mesh_obj.modifiers.new(name="TMP_TPOSE", type="ARMATURE")
    arm_mod.object = arm_obj
    arm_mod.use_deform_preserve_volume = True

    def _apply_chain(chain: Sequence[Tuple[str, Vector, Vector, Vector, float]]) -> None:
        r_parent_delta = Matrix.Identity(3)
        for pb_name, head, cur_tail, target_dir, extra_roll_deg in chain:
            pb = arm_obj.pose.bones[pb_name]
            pb.rotation_mode = "QUATERNION"
            bone_rest_m = arm_obj.data.bones[pb_name].matrix_local.to_3x3()
            r_pre = r_parent_delta @ bone_rest_m
            if extra_roll_deg != 0.0:
                q_delta = Euler((0.0, math.radians(extra_roll_deg), 0.0), "XYZ").to_matrix()
            else:
                cur_world_dir = (r_parent_delta @ (cur_tail - head)).normalized()
                q_delta = cur_world_dir.rotation_difference(target_dir.normalized()).to_matrix()
            r_local = r_pre.inverted() @ q_delta @ r_pre
            pb.rotation_quaternion = r_local.to_quaternion()
            r_parent_delta = q_delta @ r_parent_delta

    _apply_chain([
        ("CLAV_L", Vector((0.0, 0.0, 0.0)), Vector((1.0, 0.0, 0.0)), Vector((1.0, 0.0, 0.0)), -4.0),
        ("UARM_L", lm_l["sh"], lm_l["el"], Vector((1.0, 0.0, 0.0)), 0.0),
        ("FARM_L", lm_l["el"], lm_l["wr"], Vector((1.0, 0.0, 0.0)), 0.0),
        ("HAND_L", lm_l["wr"], lm_l["tip"], Vector((1.0, 0.0, 0.0)), 0.0),
    ])
    _apply_chain([
        ("CLAV_R", Vector((0.0, 0.0, 0.0)), Vector((-1.0, 0.0, 0.0)), Vector((-1.0, 0.0, 0.0)), +4.0),
        ("UARM_R", lm_r["sh"], lm_r["el"], Vector((-1.0, 0.0, 0.0)), 0.0),
        ("FARM_R", lm_r["el"], lm_r["wr"], Vector((-1.0, 0.0, 0.0)), 0.0),
        ("HAND_R", lm_r["wr"], lm_r["tip"], Vector((-1.0, 0.0, 0.0)), 0.0),
    ])

    bpy.context.view_layer.update()

    bpy.ops.object.select_all(action="DESELECT")
    mesh_obj.select_set(True)
    bpy.context.view_layer.objects.active = mesh_obj
    bpy.ops.object.modifier_apply(modifier=arm_mod.name)
    mesh_obj.parent = None
    mesh_obj.matrix_world = Matrix.Identity(4)

    bm = bmesh.new()
    bm.from_mesh(mesh_obj.data)
    bm.verts.ensure_lookup_table()
    collar_verts = [bm.verts[vi] for vi in collar_vert_ids if vi < len(bm.verts)]
    for _ in range(8):
        bmesh.ops.smooth_vert(bm, verts=collar_verts, factor=0.45, use_axis_x=True, use_axis_y=True, use_axis_z=True)
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    for f in bm.faces:
        f.smooth = True
    bm.to_mesh(mesh_obj.data)
    bm.free()

    new_tip_l = max((v.co for v in mesh_obj.data.vertices), key=lambda p: p.x)
    if abs(new_tip_l.z - sh_z) > 0.14 * s:
        raise RuntimeError(
            f"T-pose repose check failed: tip_l.z={new_tip_l.z:.3f} vs sh_z={sh_z:.3f}"
        )

    mesh_obj.vertex_groups.clear()
    bpy.data.objects.remove(arm_obj, do_unlink=True)
    if arm_data.users == 0:
        bpy.data.armatures.remove(arm_data, do_unlink=True)


def _carve_pelvic_corridor(
    bm: bmesh.types.BMesh,
    center_hint: Vector,
    canal_axis: Vector,
    canal_len_m: float,
    ring_radii_m: Sequence[Tuple[float, float]],
    rest_narrow_scale: Tuple[float, float],
    rim_mat_idx: int,
    canal_mat_idx: int,
    is_vaginal: bool,
) -> Dict[str, Any]:
    """Carve a clean, closed-at-rest, spike-free 12-edge indexed anatomical canal directly into midline quads."""
    bm.verts.ensure_lookup_table()
    bm.faces.ensure_lookup_table()
    bm.edges.ensure_lookup_table()

    mid_cands = [v for v in bm.verts if abs(v.co.x) < 0.012]
    center_v = min(mid_cands, key=lambda v: (v.co - center_hint).length)
    entry_co = center_v.co.copy()

    # Compact bevel (`0.006m`) keeps rest contour flush in cleft without protruding perineal tab
    bev = bmesh.ops.bevel(
        bm,
        geom=[center_v],
        offset=0.006,
        offset_type="OFFSET",
        segments=1,
        profile=0.5,
        affect="VERTICES",
        clamp_overlap=True,
    )
    bevel_faces = [g for g in bev.get("faces", []) if isinstance(g, bmesh.types.BMFace)]
    if len(bevel_faces) != 1:
        raise RuntimeError(f"Expected 1 center quad from bevel, got {len(bevel_faces)}")
    center_face = bevel_faces[0]

    adj_faces = list({f for e in center_face.edges for f in e.link_faces if f != center_face})

    bmesh.ops.subdivide_edges(bm, edges=list(center_face.edges), cuts=2, use_grid_fill=False)
    bmesh.ops.triangulate(bm, faces=[f for f in adj_faces if f.is_valid])

    ordered_verts: List[bmesh.types.BMVert] = []
    cur_l = center_face.loops[0]
    for _ in range(len(center_face.loops)):
        ordered_verts.append(cur_l.vert)
        cur_l = cur_l.link_loop_next
    n_ring = len(ordered_verts)

    axis_n = canal_axis.normalized()
    side_x = Vector((1.0, 0.0, 0.0))
    tangent_long = side_x.cross(axis_n).normalized()

    thetas: List[float] = []
    for v in ordered_verts:
        rel = v.co - entry_co
        thetas.append(math.atan2(rel.dot(tangent_long), rel.x))

    # Keep rim perimeter flush along the cleft at rest (`axis_n * 0.0005m`)
    rim_vert_ids = [v.index for v in ordered_verts]
    if is_vaginal:
        for v, th in zip(ordered_verts, thetas):
            v.co = entry_co + side_x * (0.0022 * math.cos(th)) + tangent_long * (0.0110 * math.sin(th)) + axis_n * 0.0005
    else:
        for v, th in zip(ordered_verts, thetas):
            v.co = entry_co + side_x * (0.0020 * math.cos(th)) + tangent_long * (0.0025 * math.sin(th)) + axis_n * 0.0005

    loop_edges: List[bmesh.types.BMEdge] = []
    for k in range(n_ring):
        va = ordered_verts[k]
        vb = ordered_verts[(k + 1) % n_ring]
        edge = next(e for e in va.link_edges if vb in e.verts)
        loop_edges.append(edge)

    bmesh.ops.delete(bm, geom=[center_face], context="FACES")

    canal_rings: List[List[int]] = []
    cur_ring_verts = list(ordered_verts)
    cur_ring_edges = list(loop_edges)
    n_rings = len(ring_radii_m)

    for r_i, (rx, rt) in enumerate(ring_radii_m):
        frac = float(r_i) / max(1, n_rings - 1)
        depth = canal_len_m * frac
        close_blend = 1.0 - _smoothstep(0.0, 2.5, float(r_i))
        rx_eff = rx * (rest_narrow_scale[0] * close_blend + 0.50 * (1.0 - close_blend))
        rt_eff = rt * (rest_narrow_scale[1] * close_blend + 0.50 * (1.0 - close_blend))
        target_center = entry_co + axis_n * (0.0025 + depth)

        ext = bmesh.ops.extrude_edge_only(bm, edges=cur_ring_edges)
        ext_geom = ext["geom"]
        new_vert_set = {g for g in ext_geom if isinstance(g, bmesh.types.BMVert)}
        new_faces = [g for g in ext_geom if isinstance(g, bmesh.types.BMFace)]

        new_ring_verts: List[bmesh.types.BMVert] = []
        for old_v in cur_ring_verts:
            partner = next(
                e.other_vert(old_v)
                for e in old_v.link_edges
                if e.other_vert(old_v) in new_vert_set
            )
            new_ring_verts.append(partner)

        for v_new, th in zip(new_ring_verts, thetas):
            v_new.co = target_center + side_x * (rx_eff * math.cos(th)) + tangent_long * (rt_eff * math.sin(th))

        mat_idx = rim_mat_idx if r_i < 2 else canal_mat_idx
        for f in new_faces:
            f.material_index = mat_idx
            f.smooth = True

        next_edges: List[bmesh.types.BMEdge] = []
        for k in range(n_ring):
            va = new_ring_verts[k]
            vb = new_ring_verts[(k + 1) % n_ring]
            next_edges.append(next(e for e in va.link_edges if vb in e.verts))

        canal_rings.append([v.index for v in new_ring_verts])
        cur_ring_verts = new_ring_verts
        cur_ring_edges = next_edges

    cap_center = entry_co + axis_n * (canal_len_m + 0.008)
    cap_v = bm.verts.new(cap_center)
    for k in range(n_ring):
        va = cur_ring_verts[k]
        vb = cur_ring_verts[(k + 1) % n_ring]
        fc = bm.faces.new((va, vb, cap_v))
        fc.material_index = canal_mat_idx
        fc.smooth = True

    bm.verts.ensure_lookup_table()
    return {
        "entry": entry_co,
        "axis": axis_n,
        "tangent_long": tangent_long,
        "side_x": side_x,
        "thetas": thetas,
        "rim_vert_ids": rim_vert_ids,
        "canal_rings": canal_rings,
        "ring_radii": list(ring_radii_m),
        "canal_len_m": canal_len_m,
    }


def _append_male_genital_anatomy(
    bm: bmesh.types.BMesh,
    root_co: Vector,
    mat_idx: int = kit.MAT_SKIN,
) -> Dict[str, Any]:
    """Build smooth, organically proportioned male genital anatomy aligned with `AUX_genital_01..03`."""
    stations: Tuple[Tuple[float, float, float, float], ...] = (
        (-0.018, 0.028, 0.030, 0.000),
        (0.000, 0.023, 0.024, 0.002),
        (0.026, 0.020, 0.021, 0.005),
        (0.056, 0.019, 0.020, 0.008),
        (0.088, 0.0185, 0.0195, 0.010),
        (0.112, 0.0175, 0.0185, 0.011),
        (0.122, 0.0210, 0.0215, 0.011),
        (0.138, 0.0180, 0.0185, 0.010),
        (0.154, 0.0120, 0.0125, 0.009),
        (0.164, 0.0055, 0.0058, 0.008),
    )
    n_seg = 24
    rings: List[List[bmesh.types.BMVert]] = []
    for d, rx, rz, dz in stations:
        cy = root_co.y - d
        cz = root_co.z + dz
        ring: List[bmesh.types.BMVert] = []
        for i in range(n_seg):
            ang = 2.0 * math.pi * i / n_seg
            ring.append(bm.verts.new((root_co.x + rx * math.cos(ang), cy, cz + rz * math.sin(ang))))
        rings.append(ring)

    root_cap = bm.verts.new((root_co.x, root_co.y + 0.022, root_co.z))
    tip_cap = bm.verts.new((root_co.x, root_co.y - 0.169, root_co.z + 0.007))
    for i in range(n_seg):
        ni = (i + 1) % n_seg
        f0 = bm.faces.new((root_cap, rings[0][ni], rings[0][i]))
        f0.material_index = mat_idx
        f0.smooth = True
    for r_i in range(len(rings) - 1):
        r0, r1 = rings[r_i], rings[r_i + 1]
        for i in range(n_seg):
            ni = (i + 1) % n_seg
            f = bm.faces.new((r0[i], r0[ni], r1[ni], r1[i]))
            f.material_index = mat_idx
            f.smooth = True
    for i in range(n_seg):
        ni = (i + 1) % n_seg
        f1 = bm.faces.new((rings[-1][i], rings[-1][ni], tip_cap))
        f1.material_index = mat_idx
        f1.smooth = True

    return {"root_co": root_co}


def _dijkstra_head_dist(
    adj: Dict[int, List[Tuple[int, float]]],
    seeds: Sequence[int],
    max_dist: float = 0.25,
) -> Dict[int, float]:
    dist: Dict[int, float] = {}
    pq: List[Tuple[float, int]] = []
    for s in seeds:
        dist[s] = 0.0
        heapq.heappush(pq, (0.0, s))
    while pq:
        d, u = heapq.heappop(pq)
        if d > dist.get(u, 1e9) or d > max_dist:
            continue
        for v, w in adj.get(u, ()):
            nd = d + w
            if nd < dist.get(v, 1e9) and nd <= max_dist:
                dist[v] = nd
                heapq.heappush(pq, (nd, v))
    return dist


def _tag_mouth_and_compute_masks(
    mesh_obj: bpy.types.Object,
) -> Dict[str, Any]:
    """Isolate interior mouth bag strictly by `BVHTree` `-Y` occlusion (NEVER leaks onto face!),
    leave `Basis` face/mouth 100% untouched at rest, paint subtle lip + mucosa slots, and build
    corner-routed Dijkstra jaw & lip masks."""
    bm = bmesh.new()
    bm.from_mesh(mesh_obj.data)
    bm.verts.ensure_lookup_table()
    bm.faces.ensure_lookup_table()

    zs = [v.co.z for v in bm.verts]
    h = max(zs)
    s = h / 1.70
    nose_cands = [v for v in bm.verts if abs(v.co.x) < 0.010 and 0.88 * h <= v.co.z <= 0.945 * h]
    nose_tip = min(nose_cands, key=lambda v: v.co.y)
    nose_tip_co = nose_tip.co.copy()

    # Locate front lip midline and center height
    lip_cands = [
        v for v in bm.verts
        if abs(v.co.x) < 0.012
        and (nose_tip_co.z - 0.050 * s) <= v.co.z <= (nose_tip_co.z - 0.020 * s)
        and v.co.y < nose_tip_co.y + 0.032 * s
    ]
    front_lips = [v for v in lip_cands if v.co.y < nose_tip_co.y + 0.022 * s]
    lip_y = min(v.co.y for v in front_lips)
    inner_front = [v for v in lip_cands if lip_y + 0.003 * s <= v.co.y <= lip_y + 0.018 * s]
    mouth_z = sum(v.co.z for v in inner_front) / max(1, len(inner_front)) if inner_front else (nose_tip_co.z - 0.036 * s)
    mouth_entry = Vector((0.0, lip_y, mouth_z))
    nose_z_ceil = nose_tip_co.z - 0.014 * s

    # 1. Isolate hidden interior mouth bag strictly via BVH `-Y` occlusion ray-cast (behind front lip overhang)
    bvh = BVHTree.FromBMesh(bm)
    occluded_cands: Set[int] = set()
    for v in bm.verts:
        p = v.co
        if (
            abs(p.x) < 0.036 * s
            and (mouth_z - 0.025 * s) <= p.z <= (mouth_z + 0.025 * s)
            and (lip_y + 0.012 * s) < p.y < -0.010 * s
        ):
            hit_loc, _hn, _hi, _hd = bvh.ray_cast(p + Vector((0.0, -0.0008, 0.0)), Vector((0.0, -1.0, 0.0)), 0.14)
            if hit_loc is not None:
                occluded_cands.add(v.index)

    # Keep only the largest connected component inside occluded_cands as `mouth_bag_set`
    seen_occ: Set[int] = set()
    mouth_bag_set: Set[int] = set()
    for vi in occluded_cands:
        if vi in seen_occ:
            continue
        q: deque[int] = deque([vi])
        seen_occ.add(vi)
        comp: Set[int] = set()
        while q:
            u = q.popleft()
            comp.add(u)
            u_vert = bm.verts[u]
            for e in u_vert.link_edges:
                nv = e.other_vert(u_vert).index
                if nv in occluded_cands and nv not in seen_occ:
                    seen_occ.add(nv)
                    q.append(nv)
        if len(comp) > len(mouth_bag_set):
            mouth_bag_set = comp

    if len(mouth_bag_set) < 50:
        raise RuntimeError(f"BVH mouth bag detection found too few verts ({len(mouth_bag_set)})")

    # Tag `MAT_ORAL_MUCOSA (2)` strictly on faces whose ALL vertices belong to `mouth_bag_set`,
    # and `MAT_ORAL_LIP (1)` strictly inside a tight elliptical lip band (no cheek/chin/nostril leak!)
    lip_vert_set: Set[int] = set()
    for v in bm.verts:
        if v.index in mouth_bag_set:
            continue
        p = v.co
        ax = abs(p.x)
        if ax <= 0.025 * s and p.y < lip_y + 0.013 * s:
            u = ax / (0.025 * s)
            upper_h = 0.0072 * s * max(0.15, 1.0 - 0.80 * u * u)
            lower_h = 0.0090 * s * max(0.15, 1.0 - 0.78 * u * u)
            dz = p.z - mouth_z
            if -lower_h <= dz <= upper_h:
                lip_vert_set.add(v.index)

    for f in bm.faces:
        v_ids = [v.index for v in f.verts]
        if all(vi in mouth_bag_set for vi in v_ids):
            f.material_index = kit.MAT_ORAL_MUCOSA
        elif sum(1 for vi in v_ids if vi in lip_vert_set) >= 3 and f.material_index == 0:
            f.material_index = kit.MAT_ORAL_LIP

    # 2. Build corner-routed Dijkstra head graph (`z > 0.78*h`, blocking cross-seam edges inside
    #    the narrow mouth slit so upper vs lower lip distances MUST route around the mouth corners!)
    head_ids = {v.index for v in bm.verts if v.co.z > 0.78 * h}
    head_adj: Dict[int, List[Tuple[int, float]]] = {vi: [] for vi in head_ids}
    for e in bm.edges:
        a, b = e.verts[0].index, e.verts[1].index
        if a not in head_ids or b not in head_ids:
            continue
        pa, pb = bm.verts[a].co, bm.verts[b].co
        # Block direct mouth-bag / closed-slit shortcuts across z = mouth_z in central `|x| < 0.020*s`
        if max(abs(pa.x), abs(pb.x)) < 0.020 * s and min(pa.y, pb.y) < lip_y + 0.025 * s:
            if (pa.z - mouth_z) * (pb.z - mouth_z) <= 0.0:
                continue
        if (a in mouth_bag_set) != (b in mouth_bag_set) and max(abs(pa.x), abs(pb.x)) < 0.020 * s:
            # Allow inner bag seam connection ONLY on lower or upper half respectively, not crossing
            pass
        w = (pb - pa).length
        head_adj[a].append((b, w))
        head_adj[b].append((a, w))

    ext_head = [v for v in bm.verts if v.index in head_ids and v.index not in mouth_bag_set and v.co.y < lip_y + 0.015 * s]
    upper_seed = min(
        (v for v in ext_head if v.co.z > mouth_z + 0.002 * s),
        key=lambda v: (v.co - Vector((0.0, lip_y, mouth_z + 0.006 * s))).length,
    ).index
    lower_seed = min(
        (v for v in ext_head if v.co.z < mouth_z - 0.002 * s),
        key=lambda v: (v.co - Vector((0.0, lip_y, mouth_z - 0.006 * s))).length,
    ).index
    chin_seed = min(
        ext_head,
        key=lambda v: (v.co - Vector((0.0, lip_y + 0.003 * s, mouth_z - 0.036 * s))).length,
    ).index

    d_upper = _dijkstra_head_dist(head_adj, [upper_seed], max_dist=0.22)
    d_lower = _dijkstra_head_dist(head_adj, [lower_seed], max_dist=0.22)
    d_chin = _dijkstra_head_dist(head_adj, [chin_seed], max_dist=0.22)

    lip_ring_seeds = [vi for vi in lip_vert_set if vi in head_ids] or [upper_seed, lower_seed]
    d_lip = _dijkstra_head_dist(head_adj, lip_ring_seeds, max_dist=0.06)

    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    for f in bm.faces:
        f.smooth = True
    bm.to_mesh(mesh_obj.data)
    bm.free()

    return {
        "mouth_entry": mouth_entry,
        "nose_tip": nose_tip_co,
        "nose_z_ceil": nose_z_ceil,
        "mouth_bag_verts": sorted(mouth_bag_set),
        "lip_verts": sorted(lip_vert_set),
        "d_upper": d_upper,
        "d_lower": d_lower,
        "d_chin": d_chin,
        "d_lip": d_lip,
    }


def _merge_eyes_into_body(
    body_obj: bpy.types.Object,
    eye_objs: List[bpy.types.Object],
) -> None:
    """Attach eyeballs cleanly into `body_obj` assigning `8=Sclera`, `9=Iris`, `10=Pupil`."""
    if not eye_objs:
        return
    bm = bmesh.new()
    bm.from_mesh(body_obj.data)

    for eo in eye_objs:
        bm_e = bmesh.new()
        bm_e.from_mesh(eo.data)
        bm_e.verts.ensure_lookup_table()
        ec = sum((v.co for v in bm_e.verts), Vector()) / max(1, len(bm_e.verts))
        ey_min = min(v.co.y for v in bm_e.verts)
        ey_rad = max(0.008, ec.y - ey_min)

        v_map: Dict[int, bmesh.types.BMVert] = {}
        for v in bm_e.verts:
            v_map[v.index] = bm.verts.new(v.co)
        for f in bm_e.faces:
            nf = bm.faces.new([v_map[v.index] for v in f.verts])
            fc = f.calc_center_median()
            r_opt = math.hypot(fc.x - ec.x, fc.z - ec.z)
            if fc.y < ec.y - 0.35 * ey_rad:
                if r_opt < 0.22 * ey_rad:
                    nf.material_index = 10  # Pupil
                elif r_opt < 0.48 * ey_rad:
                    nf.material_index = 9   # Iris
                else:
                    nf.material_index = 8   # Sclera
            else:
                nf.material_index = 8
            nf.smooth = True
        bm_e.free()

        em = eo.data
        bpy.data.objects.remove(eo, do_unlink=True)
        if em and em.users == 0:
            bpy.data.meshes.remove(em, do_unlink=True)

    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bm.to_mesh(body_obj.data)
    bm.free()


def _author_15_shape_keys(
    mesh_obj: bpy.types.Object,
    mouth_info: Dict[str, Any],
    vag_info: Optional[Dict[str, Any]],
    anal_info: Optional[Dict[str, Any]],
) -> None:
    """Author all 15 smooth corrective Shape Keys (`kit.MORPH_CHANNELS`) onto `mesh_obj`."""
    verts = mesh_obj.data.vertices
    n_v = len(verts)
    rest = [v.co.copy() for v in verts]

    mesh_obj.shape_key_clear()
    mesh_obj.shape_key_add(name="Basis", from_mix=False)

    m_entry: Vector = mouth_info["mouth_entry"]
    nose_z_ceil: float = mouth_info["nose_z_ceil"]
    bag_set = set(mouth_info["mouth_bag_verts"])
    d_upper: Dict[int, float] = mouth_info["d_upper"]
    d_lower: Dict[int, float] = mouth_info["d_lower"]
    d_chin: Dict[int, float] = mouth_info["d_chin"]
    d_lip: Dict[int, float] = mouth_info["d_lip"]
    h = max(p.z for p in rest)
    s = h / 1.70

    lip_y = m_entry.y
    lip_z = m_entry.z
    jaw_pivot = Vector((0.0, lip_y + 0.078 * s, lip_z + 0.048 * s))

    def _add_key(name: str, deltas: Dict[int, Vector]) -> None:
        kb = mesh_obj.shape_key_add(name=name, from_mix=False)
        kb.value = 0.0
        flat = [0.0] * (n_v * 3)
        for i, p in enumerate(rest):
            d = deltas.get(i)
            flat[i * 3] = p.x + (d.x if d else 0.0)
            flat[i * 3 + 1] = p.y + (d.y if d else 0.0)
            flat[i * 3 + 2] = p.z + (d.z if d else 0.0)
        kb.data.foreach_set("co", flat)

    # 1. `oral_open_jaw` — corner-routed Dijkstra jaw hinge (smooth corner rounding, zero vertical edge stretch!)
    d_jaw: Dict[int, Vector] = {}
    jaw_rot = Matrix.Rotation(math.radians(18.0), 3, "X")
    for i, p in enumerate(rest):
        du = d_upper.get(i)
        dl = d_lower.get(i)
        dc = d_chin.get(i)
        if du is None or dl is None or dc is None:
            continue
        w_topo = _smoothstep(-0.026 * s, 0.026 * s, du - dl)
        if i in bag_set:
            w_topo = (1.0 - _smoothstep(lip_z - 0.014 * s, lip_z + 0.014 * s, p.z)) * (
                1.0 - 0.35 * _smoothstep(0.014 * s, 0.028 * s, abs(p.x))
            )
        w_geo = _gauss(max(0.0, min(dl, dc) - 0.025 * s), 0.055 * s)
        w_lat = 1.0 - _smoothstep(0.050 * s, 0.105 * s, abs(p.x))
        w = w_topo * w_geo * w_lat
        if w > 1e-4:
            rotated = jaw_pivot + (jaw_rot @ (p - jaw_pivot))
            d_jaw[i] = (rotated - p) * w
    _add_key("oral_open_jaw", d_jaw)

    # 2. `oral_dilate` — smooth radial opening of lips & interior oral corridor
    d_odil: Dict[int, Vector] = {}
    for i, p in enumerate(rest):
        dlip = d_lip.get(i)
        du = d_upper.get(i, 1.0)
        dl = d_lower.get(i, 1.0)
        if dlip is None and i not in bag_set:
            continue
        nose_guard = 1.0 - _smoothstep(lip_z + 0.012 * s, nose_z_ceil - 0.002 * s, p.z)
        depth_w = 1.0 - _smoothstep(lip_y + 0.068 * s, lip_y + 0.110 * s, p.y)
        if i in bag_set:
            w_ring = 0.85 * depth_w * nose_guard
        else:
            w_ring = (1.0 - _smoothstep(0.002, 0.020, dlip)) * nose_guard
        if w_ring <= 1e-4:
            continue
        r_xz = math.hypot(p.x, p.z - lip_z)
        ux = p.x / r_xz if r_xz > 1e-5 else 0.0
        corner_fade = 1.0 - _smoothstep(0.014 * s, 0.032 * s, abs(p.x))
        if i in bag_set:
            sz = 2.0 * _smoothstep(lip_z - 0.012 * s, lip_z + 0.012 * s, p.z) - 1.0
            amp_z = 0.0045
            amp_x = 0.0040
        else:
            sz = 2.0 * _smoothstep(-0.016 * s, 0.016 * s, dl - du) - 1.0
            amp_z = 0.0085 if sz > 0 else 0.0110
            amp_x = 0.0055
        d_odil[i] = Vector((ux * amp_x * w_ring, -0.0012 * w_ring, sz * corner_fade * amp_z * w_ring))
    _add_key("oral_dilate", d_odil)

    # 3. `oral_lip_seal_o` — narrow vermilion lip pursing forward (`-Y`)
    d_seal: Dict[int, Vector] = {}
    for i, p in enumerate(rest):
        dlip = d_lip.get(i)
        if dlip is None or dlip > 0.018 or i in bag_set:
            continue
        nose_g = 1.0 - _smoothstep(lip_z + 0.012 * s, nose_z_ceil - 0.001 * s, p.z)
        w = _gauss(dlip, 0.008) * nose_g
        if w > 1e-4:
            corner_pull = -0.28 * p.x * _smoothstep(0.012 * s, 0.026 * s, abs(p.x))
            d_seal[i] = Vector((corner_pull * w, -0.0065 * w, 0.0))
    _add_key("oral_lip_seal_o", d_seal)

    # 4 & 5. `oral_drag_in` / `oral_evert_out`
    d_oin: Dict[int, Vector] = {}
    d_oout: Dict[int, Vector] = {}
    for i, p in enumerate(rest):
        dlip = d_lip.get(i)
        if dlip is None or dlip > 0.018 or i in bag_set:
            continue
        w = _gauss(dlip, 0.008) * (1.0 - _smoothstep(lip_z + 0.012 * s, nose_z_ceil, p.z))
        if w > 1e-4:
            d_oin[i] = Vector((0.0, 0.0055 * w, 0.0))
            d_oout[i] = Vector((0.0, -0.0050 * w, 0.0))
    _add_key("oral_drag_in", d_oin)
    _add_key("oral_evert_out", d_oout)

    # 6 & 7. `cheek_bulge_l` / `cheek_bulge_r`
    d_chkl: Dict[int, Vector] = {}
    d_chkr: Dict[int, Vector] = {}
    cheek_y = lip_y + 0.032 * s
    cheek_z = lip_z + 0.008 * s
    for i, p in enumerate(rest):
        if p.z > nose_z_ceil + 0.015 * s or p.z < lip_z - 0.055 * s:
            continue
        if p.x > 0.014 * s:
            w = _gauss((p - Vector((0.044 * s, cheek_y, cheek_z))).length, 0.022 * s)
            if w > 1e-4:
                d_chkl[i] = Vector((0.014 * w, -0.006 * w, -0.002 * w))
        elif p.x < -0.014 * s:
            w = _gauss((p - Vector((-0.044 * s, cheek_y, cheek_z))).length, 0.022 * s)
            if w > 1e-4:
                d_chkr[i] = Vector((-0.014 * w, -0.006 * w, -0.002 * w))
    _add_key("cheek_bulge_l", d_chkl)
    _add_key("cheek_bulge_r", d_chkr)

    # 8..11 Vaginal morphs
    d_vdil: Dict[int, Vector] = {}
    d_vlab: Dict[int, Vector] = {}
    d_vin: Dict[int, Vector] = {}
    d_vout: Dict[int, Vector] = {}
    if vag_info is not None:
        v_entry: Vector = vag_info["entry"]
        v_axis: Vector = vag_info["axis"]
        v_tang: Vector = vag_info["tangent_long"]
        v_side: Vector = vag_info["side_x"]
        v_thetas: List[float] = vag_info["thetas"]
        v_rings: List[List[int]] = vag_info["canal_rings"]
        v_rad: List[Tuple[float, float]] = list(vag_info["ring_radii"])
        v_rim_ids: List[int] = vag_info["rim_vert_ids"]
        v_len: float = vag_info["canal_len_m"]

        vag_ring_set = set(v_rim_ids)
        for k, vi in enumerate(v_rim_ids):
            th = v_thetas[k]
            p = rest[vi]
            target_p = v_entry + v_side * (0.0185 * math.cos(th)) + v_tang * (0.0225 * math.sin(th))
            d_vdil[vi] = target_p - p
            spread_p = v_entry + v_side * (0.0145 * math.cos(th)) + v_tang * (0.0175 * math.sin(th))
            d_vlab[vi] = spread_p - p
            d_vin[vi] = v_axis * 0.0065
            d_vout[vi] = -v_axis * 0.005

        for r_i, ring in enumerate(v_rings):
            frac = float(r_i) / max(1, len(v_rings) - 1)
            target_center = v_entry + v_axis * (0.0025 + v_len * frac)
            rx_open, rt_open = v_rad[r_i]
            for k, vi in enumerate(ring):
                vag_ring_set.add(vi)
                th = v_thetas[k]
                p = rest[vi]
                open_p = target_center + v_side * (rx_open * math.cos(th)) + v_tang * (rt_open * math.sin(th))
                d_vdil[vi] = open_p - p
                if r_i == 0:
                    d_vlab[vi] = (open_p - p) * 0.45
                if r_i <= 4:
                    fade = 1.0 - float(r_i) / 5.0
                    d_vin[vi] = v_axis * (0.0065 * fade)
                    d_vout[vi] = -v_axis * (0.005 * fade)

        anal_set = (
            set(anal_info["rim_vert_ids"]) | {vi for ring in anal_info["canal_rings"] for vi in ring}
            if anal_info else set()
        )
        for i, p in enumerate(rest):
            if i in vag_ring_set or i in anal_set:
                continue
            if p.y > v_entry.y + 0.024 and abs(p.x) < 0.032:
                continue
            d_to_v = (p - v_entry).length
            if d_to_v < 0.064:
                w = _gauss(d_to_v, 0.020)
                sign_x = 1.0 if p.x > 1e-4 else (-1.0 if p.x < -1e-4 else 0.0)
                if w > 1e-4:
                    if sign_x != 0.0:
                        d_vlab[i] = Vector((sign_x * 0.011 * w, 0.0, 0.001 * w))
                        d_vdil[i] = Vector((sign_x * 0.009 * w, -0.002 * w, 0.0))
                    d_vin[i] = v_axis * (0.0045 * w)
                    d_vout[i] = -v_axis * (0.0038 * w)
    _add_key("vaginal_dilate", d_vdil)
    _add_key("vaginal_labia_spread", d_vlab)
    _add_key("vaginal_drag_in", d_vin)
    _add_key("vaginal_evert_out", d_vout)

    # 12. `belly_bulge`
    d_belly: Dict[int, Vector] = {}
    belly_c = Vector((0.0, -0.105 * s, 0.565 * h))
    for i, p in enumerate(rest):
        if p.y > 0.02:
            continue
        w = _gauss((p - belly_c).length, 0.085 * s)
        if w > 1e-4:
            d_belly[i] = Vector((0.0, -0.016 * w, 0.002 * w))
    _add_key("belly_bulge", d_belly)

    # 13..15 Anal morphs
    d_adil: Dict[int, Vector] = {}
    d_ain: Dict[int, Vector] = {}
    d_aout: Dict[int, Vector] = {}
    if anal_info is not None:
        a_entry: Vector = anal_info["entry"]
        a_axis: Vector = anal_info["axis"]
        a_tang: Vector = anal_info["tangent_long"]
        a_side: Vector = anal_info["side_x"]
        a_thetas: List[float] = anal_info["thetas"]
        a_rings: List[List[int]] = anal_info["canal_rings"]
        a_rad: List[Tuple[float, float]] = list(anal_info["ring_radii"])
        a_rim_ids: List[int] = anal_info["rim_vert_ids"]
        a_len: float = anal_info["canal_len_m"]

        anal_ring_set = set(a_rim_ids)
        for k, vi in enumerate(a_rim_ids):
            th = a_thetas[k]
            p = rest[vi]
            target_p = a_entry + a_side * (0.0155 * math.cos(th)) + a_tang * (0.0160 * math.sin(th))
            d_adil[vi] = target_p - p
            d_ain[vi] = a_axis * 0.006
            d_aout[vi] = -a_axis * 0.005

        for r_i, ring in enumerate(a_rings):
            frac = float(r_i) / max(1, len(a_rings) - 1)
            target_center = a_entry + a_axis * (0.0025 + a_len * frac)
            rx_open, rt_open = a_rad[r_i]
            for k, vi in enumerate(ring):
                anal_ring_set.add(vi)
                th = a_thetas[k]
                p = rest[vi]
                open_p = target_center + a_side * (rx_open * math.cos(th)) + a_tang * (rt_open * math.sin(th))
                d_adil[vi] = open_p - p
                if r_i <= 4:
                    fade = 1.0 - float(r_i) / 5.0
                    d_ain[vi] = a_axis * (0.006 * fade)
                    d_aout[vi] = -a_axis * (0.005 * fade)

        vag_set = (
            set(vag_info["rim_vert_ids"]) | {vi for ring in vag_info["canal_rings"] for vi in ring}
            if vag_info else set()
        )
        for i, p in enumerate(rest):
            if i in anal_ring_set or i in vag_set:
                continue
            if p.y < a_entry.y - 0.024 and abs(p.x) < 0.032:
                continue
            d_to_a = (p - a_entry).length
            if d_to_a < 0.052:
                w = _gauss(d_to_a, 0.017)
                rel = p - a_entry
                r_lat = math.hypot(rel.x, rel.z)
                if w > 1e-4 and r_lat > 1e-5:
                    d_adil[i] = Vector(((rel.x / r_lat) * 0.009 * w, 0.002 * w, (rel.z / r_lat) * 0.007 * w))
                    d_ain[i] = a_axis * (0.004 * w)
                    d_aout[i] = -a_axis * (0.0035 * w)
    _add_key("anal_dilate", d_adil)
    _add_key("anal_drag_in", d_ain)
    _add_key("anal_evert_out", d_aout)
    mesh_obj.active_shape_key_index = 0


def _measure_septum_clearance_mm(
    mesh_obj: bpy.types.Object,
    vag_info: Optional[Dict[str, Any]],
    anal_info: Optional[Dict[str, Any]],
) -> Tuple[Optional[float], Optional[float]]:
    """Measure minimum 3D septum distance (mm) between vaginal and anal canal vertices at rest & max dilation.

    Collects the canal-ring vertices (second ring inward) and their dilation Shape Key deltas, then
    delegates to `kit.measure_septum_clearance_mm`. Anything that cannot be measured comes back as
    `None`; `kit.assert_septum_clearance` rejects `None`, so callers must not treat it as a pass.
    """
    if vag_info is None or anal_info is None:
        return (None, None)
    vag_ids = [vi for ring in vag_info["canal_rings"][1:] for vi in ring]
    anal_ids = [vi for ring in anal_info["canal_rings"][1:] for vi in ring]
    canal_ids = vag_ids + anal_ids

    verts = mesh_obj.data.vertices
    rest_pts = {idx: tuple(verts[idx].co) for idx in canal_ids}

    morph_deltas: Optional[Dict[str, List[Tuple[int, Tuple[float, ...]]]]] = None
    sk = getattr(mesh_obj.data, "shape_keys", None)
    if sk is not None:
        kb = sk.key_blocks
        morph_deltas = {
            kname: [(idx, tuple(kb[kname].data[idx].co - verts[idx].co)) for idx in canal_ids]
            for kname in kit.SEPTUM_DILATION_MORPHS
            if kname in kb
        }
    return kit.measure_septum_clearance_mm(rest_pts, vag_ids, anal_ids, morph_deltas)


def _fit_armature_to_studio_mesh(
    name: str,
    mesh_obj: bpy.types.Object,
    include_probe_chain: bool,
    mouth_entry: Vector,
    vag_entry: Optional[Vector],
    anal_entry: Optional[Vector],
) -> bpy.types.Object:
    """Create the canonical `rage9_biped_v1` + Tier 1 + 8 orifice-helper Armature fitted cleanly to mesh joints."""
    arm_obj = kit.build_tier1_rig(name=name, include_probe_chain=include_probe_chain, clear_scene=False)
    kit.add_orifice_helper_bones(arm_obj)

    vs = [v.co for v in mesh_obj.data.vertices]
    h = max(p.z for p in vs)
    s_h = h / 1.84

    def _avg_x_slice(z_lo: float, z_hi: float, x_lo: float, x_hi: float) -> Vector:
        pts = [p for p in vs if z_lo <= p.z <= z_hi and x_lo <= p.x <= x_hi]
        if not pts:
            return Vector((0.5 * (x_lo + x_hi), 0.0, 0.5 * (z_lo + z_hi)))
        return sum(pts, Vector()) / len(pts)

    sh_l = _avg_x_slice(0.79 * h, 0.84 * h, 0.145 * s_h, 0.195 * s_h)
    el_l = _avg_x_slice(0.79 * h, 0.85 * h, 0.36 * s_h, 0.44 * s_h)
    wr_l = _avg_x_slice(0.78 * h, 0.86 * h, 0.58 * s_h, 0.68 * s_h)
    hd_l = _avg_x_slice(0.78 * h, 0.86 * h, 0.72 * s_h, 0.86 * s_h)
    sh_r = Vector((-sh_l.x, sh_l.y, sh_l.z))
    el_r = Vector((-el_l.x, el_l.y, el_l.z))
    wr_r = Vector((-wr_l.x, wr_l.y, wr_l.z))
    hd_r = Vector((-hd_l.x, hd_l.y, hd_l.z))

    hp_l = _avg_x_slice(0.49 * h, 0.54 * h, 0.06 * s_h, 0.12 * s_h)
    kn_l = _avg_x_slice(0.24 * h, 0.29 * h, 0.06 * s_h, 0.12 * s_h)
    ak_l = _avg_x_slice(0.03 * h, 0.07 * h, 0.06 * s_h, 0.12 * s_h)
    hp_r = Vector((-hp_l.x, hp_l.y, hp_l.z))
    kn_r = Vector((-kn_l.x, kn_l.y, kn_l.z))
    ak_r = Vector((-ak_l.x, ak_l.y, ak_l.z))

    pel_z = 0.505 * h
    head_z = mouth_entry.z - 0.045

    bpy.context.view_layer.objects.active = arm_obj
    arm_obj.select_set(True)
    bpy.ops.object.mode_set(mode="EDIT")
    eb = arm_obj.data.edit_bones

    def _set_ht(bname: str, head: Vector, tail: Vector) -> None:
        if bname in eb:
            eb[bname].head = head
            eb[bname].tail = tail if (tail - head).length > 0.005 else head + Vector((0.0, -0.02, 0.0))

    _set_ht("SKEL_Pelvis", Vector((0.0, 0.0, pel_z)), Vector((0.0, 0.0, pel_z + 0.09 * s_h)))
    _set_ht("SKEL_Spine0", Vector((0.0, 0.0, pel_z + 0.09 * s_h)), Vector((0.0, 0.0, pel_z + 0.19 * s_h)))
    _set_ht("SKEL_Spine1", Vector((0.0, 0.0, pel_z + 0.19 * s_h)), Vector((0.0, 0.0, pel_z + 0.30 * s_h)))
    _set_ht("SKEL_Spine2", Vector((0.0, 0.0, pel_z + 0.30 * s_h)), Vector((0.0, 0.0, pel_z + 0.42 * s_h)))
    _set_ht("SKEL_Spine3", Vector((0.0, 0.0, pel_z + 0.42 * s_h)), Vector((0.0, 0.0, sh_l.z + 0.04 * s_h)))
    _set_ht("SKEL_Neck_1", Vector((0.0, 0.0, sh_l.z + 0.04 * s_h)), Vector((0.0, 0.0, head_z)))
    _set_ht("SKEL_Head", Vector((0.0, 0.0, head_z)), Vector((0.0, 0.0, h)))

    _set_ht("SKEL_L_Clavicle", Vector((0.03 * s_h, 0.0, sh_l.z)), sh_l)
    _set_ht("SKEL_L_UpperArm", sh_l, el_l)
    _set_ht("SKEL_L_Forearm", el_l, wr_l)
    _set_ht("SKEL_L_Hand", wr_l, hd_l)
    _set_ht("SKEL_R_Clavicle", Vector((-0.03 * s_h, 0.0, sh_r.z)), sh_r)
    _set_ht("SKEL_R_UpperArm", sh_r, el_r)
    _set_ht("SKEL_R_Forearm", el_r, wr_r)
    _set_ht("SKEL_R_Hand", wr_r, hd_r)

    _set_ht("SKEL_L_Thigh", hp_l, kn_l)
    _set_ht("SKEL_L_Calf", kn_l, ak_l)
    _set_ht("SKEL_L_Foot", ak_l, ak_l + Vector((0.0, -0.14 * s_h, -ak_l.z + 0.015)))
    _set_ht("SKEL_R_Thigh", hp_r, kn_r)
    _set_ht("SKEL_R_Calf", kn_r, ak_r)
    _set_ht("SKEL_R_Foot", ak_r, ak_r + Vector((0.0, -0.14 * s_h, -ak_r.z + 0.015)))

    _set_ht("FACIAL_jaw", Vector((0.0, mouth_entry.y + 0.04, mouth_entry.z - 0.01)), Vector((0.0, mouth_entry.y + 0.005, mouth_entry.z - 0.04)))
    _set_ht("FACIAL_lipUpper", Vector((0.0, mouth_entry.y, mouth_entry.z + 0.007)), Vector((0.0, mouth_entry.y - 0.015, mouth_entry.z + 0.007)))
    _set_ht("FACIAL_lipLower", Vector((0.0, mouth_entry.y, mouth_entry.z - 0.007)), Vector((0.0, mouth_entry.y - 0.015, mouth_entry.z - 0.007)))
    _set_ht("FACIAL_lipCornerL", Vector((0.025, mouth_entry.y + 0.004, mouth_entry.z)), Vector((0.035, mouth_entry.y - 0.008, mouth_entry.z)))
    _set_ht("FACIAL_lipCornerR", Vector((-0.025, mouth_entry.y + 0.004, mouth_entry.z)), Vector((-0.035, mouth_entry.y - 0.008, mouth_entry.z)))
    _set_ht("FACIAL_cheekL", Vector((0.042, mouth_entry.y + 0.025, mouth_entry.z + 0.01)), Vector((0.056, mouth_entry.y + 0.015, mouth_entry.z + 0.01)))
    _set_ht("FACIAL_cheekR", Vector((-0.042, mouth_entry.y + 0.025, mouth_entry.z + 0.01)), Vector((-0.056, mouth_entry.y + 0.015, mouth_entry.z + 0.01)))

    if vag_entry is not None:
        _set_ht("AUX_pelvis_canal_01", vag_entry + Vector((0.0, 0.018, 0.040)), vag_entry + Vector((0.0, 0.038, 0.082)))
        _set_ht("AUX_pelvis_canal_02", vag_entry + Vector((0.0, 0.038, 0.082)), vag_entry + Vector((0.0, 0.050, 0.112)))
        _set_ht("AUX_LABIA_L", vag_entry + Vector((0.014, 0.0, 0.0)), vag_entry + Vector((0.024, -0.010, -0.005)))
        _set_ht("AUX_LABIA_R", vag_entry + Vector((-0.014, 0.0, 0.0)), vag_entry + Vector((-0.024, -0.010, -0.005)))
    if anal_entry is not None:
        _set_ht("AUX_SPHINCTER_RING", anal_entry, anal_entry + Vector((0.0, 0.005, 0.030)))
        _set_ht("AUX_PERINEUM", Vector((0.0, 0.002, anal_entry.z - 0.004)), Vector((0.0, 0.002, anal_entry.z - 0.022)))

    if include_probe_chain:
        pr = Vector((0.0, -0.095 * s_h, pel_z - 0.095 * s_h))
        _set_ht("AUX_genital_01", pr, pr + Vector((0.0, -0.052, 0.004)))
        _set_ht("AUX_genital_02", pr + Vector((0.0, -0.052, 0.004)), pr + Vector((0.0, -0.104, 0.008)))
        _set_ht("AUX_genital_03", pr + Vector((0.0, -0.104, 0.008)), pr + Vector((0.0, -0.156, 0.010)))

    bpy.ops.object.mode_set(mode="OBJECT")
    bpy.context.view_layer.update()
    return arm_obj


def build_studio_body(
    name: str,
    collection_name: str,
    bundle_obj_name: str,
    target_height_m: float,
    is_female: bool,
    skin_tone: Tuple[float, float, float],
    bundle_path: Path = DEFAULT_BUNDLE_PATH,
) -> Tuple[bpy.types.Object, bpy.types.Object, Dict[str, Any]]:
    """Build one complete studio-quality custom body + fitted armature + 15 Shape Keys."""
    body_obj, eye_objs = _load_cc0_body_and_eyes(
        bundle_path=bundle_path,
        collection_name=collection_name,
        body_obj_name=bundle_obj_name,
        target_height_m=target_height_m,
        multires_level=1,
    )
    body_obj.name = name
    body_obj.data.name = f"{name}_Mesh"

    body_obj.data.materials.clear()
    for m in _make_studio_materials(name, skin_tone=skin_tone):
        body_obj.data.materials.append(m)

    # 1. Smoothly repose arms from A-pose to T-pose using 3-Island split + shoulder harmonic diffusion
    _repose_apose_arms_to_tpose(body_obj)

    # 2. Tag BVH-isolated mouth bag & lip materials, compute corner-routed Dijkstra masks
    mouth_info = _tag_mouth_and_compute_masks(body_obj)

    # 3. Sculpt parallel-ascending non-intersecting 3-orifice lower anatomy
    bm = bmesh.new()
    bm.from_mesh(body_obj.data)
    bm.verts.ensure_lookup_table()
    h = max(v.co.z for v in bm.verts)
    s_h = h / 1.70

    vag_info: Optional[Dict[str, Any]] = None
    anal_info: Optional[Dict[str, Any]] = None

    if is_female:
        vag_hint = Vector((0.0, -0.042 * s_h, 0.464 * h))
        vag_radii = (
            (0.014, 0.020),
            (0.017, 0.020),
            (0.019, 0.019),
            (0.019, 0.019),
            (0.018, 0.018),
            (0.017, 0.017),
            (0.014, 0.014),
            (0.010, 0.011),
        )
        vag_info = _carve_pelvic_corridor(
            bm=bm,
            center_hint=vag_hint,
            canal_axis=Vector((0.0, 0.08, 0.997)).normalized(),
            canal_len_m=0.105,
            ring_radii_m=vag_radii,
            rest_narrow_scale=(0.07, 0.40),
            rim_mat_idx=kit.MAT_VAGINAL_RIM,
            canal_mat_idx=kit.MAT_VAGINAL_CANAL,
            is_vaginal=True,
        )

        anal_hint = Vector((0.0, 0.038 * s_h, 0.468 * h))
        anal_radii = (
            (0.012, 0.012),
            (0.015, 0.015),
            (0.017, 0.017),
            (0.017, 0.017),
            (0.016, 0.016),
            (0.014, 0.014),
            (0.010, 0.010),
        )
        anal_info = _carve_pelvic_corridor(
            bm=bm,
            center_hint=anal_hint,
            canal_axis=Vector((0.0, -0.22, 0.975)).normalized(),
            canal_len_m=0.095,
            ring_radii_m=anal_radii,
            rest_narrow_scale=(0.07, 0.07),
            rim_mat_idx=kit.MAT_ANAL_RIM,
            canal_mat_idx=kit.MAT_ANAL_CANAL,
            is_vaginal=False,
        )
    else:
        male_root = Vector((0.0, -0.092 * s_h, 0.482 * h))
        _append_male_genital_anatomy(bm, root_co=male_root, mat_idx=kit.MAT_SKIN)

    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    for f in bm.faces:
        f.smooth = True
    bm.to_mesh(body_obj.data)
    bm.free()

    _merge_eyes_into_body(body_obj, eye_objs)

    bm_chk = bmesh.new()
    bm_chk.from_mesh(body_obj.data)
    open_edges = sum(1 for e in bm_chk.edges if len(e.link_faces) == 1)
    nonman_edges = sum(1 for e in bm_chk.edges if len(e.link_faces) > 2)
    bm_chk.free()
    if open_edges > 0 or nonman_edges > 0:
        raise RuntimeError(f"{name} non-manifold check failed: open={open_edges}, nonman={nonman_edges}")

    _author_15_shape_keys(body_obj, mouth_info=mouth_info, vag_info=vag_info, anal_info=anal_info)

    # A body with both canals must have a measurable septum that meets the contract minimums
    # (`kit.SEPTUM_MIN_REST_MM` / `kit.SEPTUM_MIN_DILATED_MM`); a missing measurement is an error.
    # A body with no canal pair (the male initiator) has no septum, so there is nothing to check.
    rest_sep_mm: Optional[float] = None
    dil_sep_mm: Optional[float] = None
    if vag_info is not None and anal_info is not None:
        rest_raw_mm, dil_raw_mm = _measure_septum_clearance_mm(body_obj, vag_info=vag_info, anal_info=anal_info)
        kit.assert_septum_clearance(name, rest_raw_mm, dil_raw_mm)
        rest_sep_mm = round(rest_raw_mm, 2)
        dil_sep_mm = round(dil_raw_mm, 2)

    arm_obj = _fit_armature_to_studio_mesh(
        name=f"Armature_{name}",
        mesh_obj=body_obj,
        include_probe_chain=(not is_female),
        mouth_entry=mouth_info["mouth_entry"],
        vag_entry=vag_info["entry"] if vag_info else None,
        anal_entry=anal_info["entry"] if anal_info else None,
    )
    audit = kit.bind_mesh_to_tier1_rig(body_obj, arm_obj, max_influences=4)

    body_obj.data.calc_loop_triangles()
    sk = getattr(body_obj.data, "shape_keys", None)
    morph_names = [kb.name for kb in sk.key_blocks if kb.name != "Basis"] if sk else []

    stats = {
        "name": name,
        "vertices": len(body_obj.data.vertices),
        "polygons": len(body_obj.data.polygons),
        "triangles": len(body_obj.data.loop_triangles),
        "open_edges": open_edges,
        "nonman_edges": nonman_edges,
        "rest_septum_mm": rest_sep_mm,
        "dilated_septum_mm": dil_sep_mm,
        "bones": len(arm_obj.data.bones),
        "materials": len(body_obj.data.materials),
        "morphs": morph_names,
        "unweighted_vertices": audit.get("unweighted_vertices") if audit else None,
        "mouth_entry": [round(c, 4) for c in mouth_info["mouth_entry"]],
        "vag_entry": [round(c, 4) for c in vag_info["entry"]] if vag_info else None,
        "anal_entry": [round(c, 4) for c in anal_info["entry"]] if anal_info else None,
    }
    return (body_obj, arm_obj, stats)


def build_studio_qa_scene(
    scene_name: str = "BacklotCustomBodyQA",
    blend_out: Optional[Path] = DEFAULT_BLEND_OUT,
    bundle_path: Path = DEFAULT_BUNDLE_PATH,
) -> Dict[str, Any]:
    """Create/refresh `BacklotCustomBodyQA` in the active Blender session with studio Female + Male bodies."""
    existing = bpy.data.scenes.get(scene_name)
    if existing is not None:
        tmp = bpy.data.scenes.new(scene_name + "_NEW")
        bpy.context.window.scene = tmp
        for obj in list(existing.objects):
            bpy.data.objects.remove(obj, do_unlink=True)
        bpy.data.scenes.remove(existing, do_unlink=True)
        tmp.name = scene_name
        qa_scene = tmp
    else:
        qa_scene = bpy.data.scenes.new(scene_name)
        bpy.context.window.scene = qa_scene

    qa_scene.unit_settings.system = "METRIC"
    qa_scene.unit_settings.scale_length = 1.0
    qa_scene.render.fps = 30
    qa_scene.render.fps_base = 1.0

    def _get_col(cname: str, parent: bpy.types.Collection) -> bpy.types.Collection:
        c = bpy.data.collections.new(cname)
        parent.children.link(c)
        return c

    def _move_col(obj: bpy.types.Object, col: bpy.types.Collection) -> None:
        for c in list(obj.users_collection):
            c.objects.unlink(obj)
        col.objects.link(obj)

    col_models = _get_col("Models", qa_scene.collection)
    col_arms = _get_col("Armatures", qa_scene.collection)
    col_studio = _get_col("Studio", qa_scene.collection)

    fem_obj, fem_arm, fem_stats = build_studio_body(
        name="Backlot_Female_Receiver",
        collection_name="Body Female - Realistic",
        bundle_obj_name="GEO-body_female_realistic",
        target_height_m=1.70,
        is_female=True,
        skin_tone=(0.48, 0.28, 0.20),
        bundle_path=bundle_path,
    )
    fem_arm.location = Vector((-1.05, 0.0, 0.0))
    fem_arm.data.display_type = "STICK"
    fem_arm.hide_viewport = True
    _move_col(fem_obj, col_models)
    _move_col(fem_arm, col_arms)

    male_obj, male_arm, male_stats = build_studio_body(
        name="Backlot_Male_Initiator",
        collection_name="Body Male - Realistic",
        bundle_obj_name="GEO-body_male_realistic",
        target_height_m=1.79,
        is_female=False,
        skin_tone=(0.42, 0.24, 0.17),
        bundle_path=bundle_path,
    )
    male_arm.location = Vector((+1.05, 0.0, 0.0))
    male_arm.data.display_type = "STICK"
    male_arm.hide_viewport = True
    _move_col(male_obj, col_models)
    _move_col(male_arm, col_arms)

    bm_b = bmesh.new()
    segs = 32
    rings = []
    for z_h, rad in ((0.00, 0.022), (0.08, 0.022), (0.11, 0.014), (0.15, 0.010)):
        ring = [bm_b.verts.new((rad * math.cos(2 * math.pi * i / segs), rad * math.sin(2 * math.pi * i / segs), z_h)) for i in range(segs)]
        rings.append(ring)
    for r_i in range(len(rings) - 1):
        for i in range(segs):
            ni = (i + 1) % segs
            bm_b.faces.new((rings[r_i][i], rings[r_i][ni], rings[r_i + 1][ni], rings[r_i + 1][i]))
    bm_b.faces.new(list(reversed(rings[0])))
    bm_b.faces.new(rings[-1])
    bmesh.ops.recalc_face_normals(bm_b, faces=bm_b.faces)
    for f in bm_b.faces:
        f.smooth = True
    bmesh_data = bpy.data.meshes.new("TonicBottle_ScaleProxy_Mesh")
    bm_b.to_mesh(bmesh_data)
    bm_b.free()

    bottle_obj = bpy.data.objects.new("TonicBottle_ScaleProxy", bmesh_data)
    col_models.objects.link(bottle_obj)
    bottle_obj.location = Vector((-0.68, -0.14, 1.44))
    amber = bpy.data.materials.new(name="TonicBottle_AmberGlass")
    if getattr(amber, "node_tree", None) is None:
        amber.use_nodes = True
    b_bsdf = amber.node_tree.nodes.get("Principled BSDF") if amber.node_tree else None
    if b_bsdf is not None:
        _set_bsdf_input(b_bsdf, ("Base Color",), (0.36, 0.13, 0.02, 1.0))
        _set_bsdf_input(b_bsdf, ("Roughness",), 0.14)
        _set_bsdf_input(b_bsdf, ("Transmission Weight", "Transmission"), 0.55)
    bottle_obj.data.materials.append(amber)

    def _add_light(lname: str, loc: Tuple[float, float, float], target: Tuple[float, float, float], energy: float, col: Tuple[float, float, float], size: float) -> bpy.types.Object:
        ld = bpy.data.lights.new(name=lname, type="AREA")
        ld.energy = energy
        ld.color = col
        ld.size = size
        lo = bpy.data.objects.new(lname, ld)
        col_studio.objects.link(lo)
        lo.location = Vector(loc)
        lo.rotation_euler = (Vector(target) - Vector(loc)).to_track_quat("-Z", "Y").to_euler()
        return lo

    _add_light("Studio_KeyLight", (1.6, -3.0, 2.5), (0.0, 0.0, 1.05), 180.0, (1.0, 0.96, 0.92), 2.4)
    _add_light("Studio_FillLight", (-2.4, -2.4, 1.6), (0.0, 0.0, 1.05), 85.0, (0.88, 0.94, 1.0), 3.0)
    _add_light("Studio_RimLight", (0.0, 2.6, 2.2), (0.0, 0.0, 1.10), 140.0, (1.0, 0.98, 0.95), 2.2)

    bm_fl = bmesh.new()
    bmesh.ops.create_circle(bm_fl, cap_ends=True, radius=3.5, segments=48)
    fl_mesh = bpy.data.meshes.new("Studio_Floor_Mesh")
    bm_fl.to_mesh(fl_mesh)
    bm_fl.free()
    fl_obj = bpy.data.objects.new("Studio_Floor", fl_mesh)
    col_studio.objects.link(fl_obj)
    fl_obj.location = Vector((0.0, 0.0, -0.001))
    fl_mat = bpy.data.materials.new(name="Studio_Floor_Mat")
    if getattr(fl_mat, "node_tree", None) is None:
        fl_mat.use_nodes = True
    fl_bsdf = fl_mat.node_tree.nodes.get("Principled BSDF") if fl_mat.node_tree else None
    _set_bsdf_input(fl_bsdf, ("Base Color",), (0.10, 0.10, 0.12, 1.0))
    _set_bsdf_input(fl_bsdf, ("Roughness",), 0.80)
    fl_obj.data.materials.append(fl_mat)

    def _add_cam(cname: str, loc: Tuple[float, float, float], target: Tuple[float, float, float], lens: float) -> bpy.types.Object:
        cd = bpy.data.cameras.new(name=cname)
        cd.lens = lens
        cd.clip_start = 0.005
        cd.clip_end = 100.0
        co = bpy.data.objects.new(cname, cd)
        col_studio.objects.link(co)
        co.location = Vector(loc)
        co.rotation_euler = (Vector(target) - Vector(loc)).to_track_quat("-Z", "Y").to_euler()
        return co

    fx = -1.05
    mx = +1.05
    fm = fem_stats["mouth_entry"]
    mm = male_stats["mouth_entry"]
    fv = fem_stats["vag_entry"] or [0.0, -0.036, 0.79]
    fa = fem_stats["anal_entry"] or [0.0, 0.034, 0.80]

    cam_overview = _add_cam("Cam_Overview", (0.55, -3.65, 1.18), (0.0, 0.0, 0.92), lens=38.0)
    cam_rear = _add_cam("Cam_Rear_Overview", (-0.85, 3.30, 1.25), (0.0, 0.0, 0.95), lens=38.0)
    cam_male = _add_cam("Cam_Male_34", (mx - 0.25, -0.58, mm[2] + 0.04), (mx, mm[1], mm[2]), lens=65.0)
    cam_oral = _add_cam("Cam_Oral_Closeup", (fx + 0.08, -0.44, fm[2] + 0.02), (fx, fm[1], fm[2] + 0.01), lens=65.0)
    cam_vag = _add_cam("Cam_Vaginal_Closeup", (fx + 0.04, -0.34, fv[2] - 0.14), (fx, fv[1], fv[2] + 0.01), lens=55.0)
    cam_anal = _add_cam("Cam_Anal_Closeup", (fx - 0.04, 0.34, fa[2] - 0.22), (fx, fa[1], fa[2] + 0.02), lens=55.0)
    qa_scene.camera = cam_overview

    for area in bpy.context.window.screen.areas:
        if area.type == "VIEW_3D":
            space = area.spaces.active
            space.shading.type = "MATERIAL"
            space.shading.use_scene_lights = True
            space.shading.use_scene_world = False
            space.clip_start = 0.005
            r3d = space.region_3d
            r3d.view_perspective = "PERSP"
            r3d.view_location = Vector((0.0, 0.0, 0.95))
            r3d.view_distance = 3.65
            r3d.view_rotation = (Vector((0.0, 0.0, 0.95)) - Vector((0.55, -3.65, 1.18))).to_track_quat("-Z", "Y")

    bpy.ops.object.select_all(action="DESELECT")
    fem_obj.select_set(True)
    bpy.context.view_layer.objects.active = fem_obj
    bpy.context.view_layer.update()

    if blend_out is not None:
        blend_out = Path(blend_out).resolve()
        blend_out.parent.mkdir(parents=True, exist_ok=True)
        bpy.ops.wm.save_as_mainfile(filepath=str(blend_out), copy=True)

    return {
        "scene_name": qa_scene.name,
        "saved_blend": str(blend_out) if blend_out else None,
        "female": fem_stats,
        "male": male_stats,
        "cameras": [cam_overview.name, cam_rear.name, cam_male.name, cam_oral.name, cam_vag.name, cam_anal.name],
    }


def export_studio_bmeshes(
    pack_dir: Path = DEFAULT_PACK_DIR,
    scene_name: str = "BacklotCustomBodyQA",
) -> Dict[str, Any]:
    """Export studio Female & Male bodies from `BacklotCustomBodyQA` centered at origin into `.bmesh` v1."""
    qa_scene = bpy.data.scenes.get(scene_name)
    if qa_scene is None:
        raise RuntimeError(f"Scene `{scene_name}` not found in active Blender session")
    if bpy.context.window is not None and bpy.context.window.scene is not qa_scene:
        bpy.context.window.scene = qa_scene

    pack_dir = Path(pack_dir).resolve()
    pack_dir.mkdir(parents=True, exist_ok=True)

    targets = (
        ("Backlot_Female_Receiver", "Armature_Backlot_Female_Receiver", "body.bmesh"),
        ("Backlot_Male_Initiator", "Armature_Backlot_Male_Initiator", "body_initiator.bmesh"),
    )
    results: Dict[str, Any] = {}
    for mesh_name, arm_name, out_filename in targets:
        mesh_obj = bpy.data.objects.get(mesh_name)
        arm_obj = bpy.data.objects.get(arm_name)
        if mesh_obj is None or mesh_obj.type != "MESH":
            raise RuntimeError(f"Mesh object `{mesh_name}` missing or not MESH")
        if arm_obj is None or arm_obj.type != "ARMATURE":
            raise RuntimeError(f"Armature object `{arm_name}` missing or not ARMATURE")

        sk = getattr(mesh_obj.data, "shape_keys", None)
        if sk is not None and len(sk.key_blocks) > 0:
            for kb in sk.key_blocks[1:]:
                kb.value = 0.0
            mesh_obj.active_shape_key_index = 0

        saved_arm_loc = arm_obj.location.copy()
        saved_arm_rot = arm_obj.rotation_euler.copy()
        saved_mesh_loc = mesh_obj.location.copy()

        try:
            arm_obj.location = Vector((0.0, 0.0, 0.0))
            arm_obj.rotation_euler = Euler((0.0, 0.0, 0.0), "XYZ")
            mesh_obj.location = Vector((0.0, 0.0, 0.0))
            bpy.context.view_layer.update()
            if mesh_obj.matrix_world.translation.length >= 1e-4:
                raise RuntimeError(
                    f"`{mesh_name}` world origin did not zero cleanly: {tuple(mesh_obj.matrix_world.translation)}"
                )

            raw, meta = kit.export_blender_mesh_to_bmesh_bytes(
                mesh_obj,
                arm_obj,
                include_non_canonical_morphs=False,
            )
            dec = kit.decode_bmesh_bytes(raw)
            if dec["vertex_count"] <= 40_000:
                raise RuntimeError(f"`{mesh_name}` vertex_count {dec['vertex_count']} <= 40000")
            expected_morphs = 15 if mesh_name == "Backlot_Female_Receiver" else 8
            if dec["morph_count"] < expected_morphs:
                raise RuntimeError(
                    f"`{mesh_name}` morph_count {dec['morph_count']} < {expected_morphs}"
                )
            if dec["material_count"] != 11:
                raise RuntimeError(f"`{mesh_name}` material_count {dec['material_count']} != 11")

            xs = [v["pos"][0] for v in dec["vertices"]]
            ys = [v["pos"][1] for v in dec["vertices"]]
            zs = [v["pos"][2] for v in dec["vertices"]]
            xmin, xmax = min(xs), max(xs)
            ymin, ymax = min(ys), max(ys)
            zmin, zmax = min(zs), max(zs)
            if abs(0.5 * (xmin + xmax)) >= 0.05 or zmin <= -0.02 or not (1.65 <= zmax <= 1.85):
                raise RuntimeError(
                    f"`{mesh_name}` bounds out of canonical centered range: "
                    f"x=({xmin:.4f},{xmax:.4f}), y=({ymin:.4f},{ymax:.4f}), z=({zmin:.4f},{zmax:.4f})"
                )

            for bid, m in dec["bones"]:
                if (
                    abs(m[0] - 1.0) >= 1e-5
                    or abs(m[5] - 1.0) >= 1e-5
                    or abs(m[10] - 1.0) >= 1e-5
                    or abs(m[15] - 1.0) >= 1e-5
                    or any(abs(m[k]) >= 1e-5 for k in (1, 2, 3, 4, 6, 7, 8, 9, 11))
                ):
                    raise RuntimeError(f"`{mesh_name}` bone {bid} inv_bind has non-identity rotation: {m}")

            out_path = pack_dir / out_filename
            out_path.write_bytes(raw)
            results[out_filename] = {
                "path": str(out_path),
                "bytes": len(raw),
                "vertex_count": dec["vertex_count"],
                "triangle_count": meta["triangle_count"],
                "bone_count": dec["bone_count"],
                "morph_count": dec["morph_count"],
                "material_count": dec["material_count"],
                "bounds": {
                    "x": [round(xmin, 4), round(xmax, 4)],
                    "y": [round(ymin, 4), round(ymax, 4)],
                    "z": [round(zmin, 4), round(zmax, 4)],
                },
                "checksum_hex": meta["checksum_hex"],
            }
        finally:
            arm_obj.location = saved_arm_loc
            arm_obj.rotation_euler = saved_arm_rot
            mesh_obj.location = saved_mesh_loc
            bpy.context.view_layer.update()

    return results


if __name__ == "__main__":
    summary = build_studio_qa_scene()
    print("[build_studio_custom_bodies]", summary)
