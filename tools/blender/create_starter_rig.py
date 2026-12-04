#!/usr/bin/env python3
"""
Standalone Blender Python script to generate a starter `rage9_biped_v1` rig.

Usage (headless):
    blender --background --python tools/blender/create_starter_rig.py -- --out starter_rig.blend
    blender --background --python tools/blender/create_starter_rig.py -- \
        --calibration rig_calibration.json --out calibrated_rig.blend

`--calibration <rig_calibration.json>` (from `backlot-cli live export-rig-calibration`) builds an engine-true
rig instead: exact bone pivots (22 core + 38 finger phalanges + `PH_{L,R}_Hand` sockets), `LANDMARK_*` empties,
calibrated `SOCKET_*` empties and a prop preview in the true `PH_R_Hand` socket frame. The legacy
`RAGE9_BIPED_V1_SPEC` / `build_starter_rig()` stay untouched for existing callers.

Also runnable directly inside Blender's Text Editor (creates the rig in the
current scene without saving unless `--out <path>` is passed).

Produces:
- Metric scene (`scale_length = 1.0`, `30 fps`, `-Y` forward, `+Z` up)
- `rage9_biped_v1` armature with all 22 canonical bones and exact
  `docs/BLENDER_RIG_SPEC.md` hierarchy
- `backlot_role = "initiator"` and default Backlot rig custom properties
- Pre-wired example sockets:
  - Point: `SOCKET_chest_center` (parented to `SKEL_Spine3`)
  - Corridor: `SOCKET_oral_cavity` (parented to `SKEL_Head`)
  - Chain: `SOCKET_pelvic_probe` (parented to `SKEL_Pelvis`)
"""

from __future__ import annotations

import argparse
import json
import math
import re
import sys
from dataclasses import dataclass, field
from pathlib import Path
from typing import Dict, List, Optional, Sequence, Tuple

try:
    import bpy  # type: ignore
    from mathutils import Matrix, Quaternion, Vector  # type: ignore
except ImportError:
    bpy = None  # type: ignore
    Matrix = None  # type: ignore
    Quaternion = None  # type: ignore
    Vector = None  # type: ignore

HAS_BPY = bpy is not None

# (bone_name, parent_name, head_xyz, tail_xyz, use_connect)
# Coordinate frame: Z-up right-handed, -Y forward, +X character left, -X character right, 1.0 m scale.
RAGE9_BIPED_V1_SPEC: Tuple[
    Tuple[str, Optional[str], Tuple[float, float, float], Tuple[float, float, float], bool],
    ...,
] = (
    ("SKEL_ROOT", None, (0.0, 0.0, 0.0), (0.0, -0.20, 0.0), False),
    ("SKEL_Pelvis", "SKEL_ROOT", (0.0, 0.0, 0.95), (0.0, 0.0, 1.07), False),
    ("SKEL_Spine0", "SKEL_Pelvis", (0.0, 0.0, 1.07), (0.0, 0.0, 1.18), True),
    ("SKEL_Spine1", "SKEL_Spine0", (0.0, 0.0, 1.18), (0.0, 0.0, 1.29), True),
    ("SKEL_Spine2", "SKEL_Spine1", (0.0, 0.0, 1.29), (0.0, 0.0, 1.40), True),
    ("SKEL_Spine3", "SKEL_Spine2", (0.0, 0.0, 1.40), (0.0, 0.0, 1.52), True),
    ("SKEL_Neck_1", "SKEL_Spine3", (0.0, 0.0, 1.52), (0.0, -0.01, 1.61), True),
    ("SKEL_Head", "SKEL_Neck_1", (0.0, -0.01, 1.61), (0.0, -0.02, 1.78), True),
    ("SKEL_L_Clavicle", "SKEL_Spine3", (0.04, 0.0, 1.48), (0.18, 0.0, 1.47), False),
    ("SKEL_L_UpperArm", "SKEL_L_Clavicle", (0.18, 0.0, 1.47), (0.44, 0.0, 1.43), True),
    ("SKEL_L_Forearm", "SKEL_L_UpperArm", (0.44, 0.0, 1.43), (0.68, -0.02, 1.40), True),
    ("SKEL_L_Hand", "SKEL_L_Forearm", (0.68, -0.02, 1.40), (0.80, -0.02, 1.39), True),
    ("SKEL_R_Clavicle", "SKEL_Spine3", (-0.04, 0.0, 1.48), (-0.18, 0.0, 1.47), False),
    ("SKEL_R_UpperArm", "SKEL_R_Clavicle", (-0.18, 0.0, 1.47), (-0.44, 0.0, 1.43), True),
    ("SKEL_R_Forearm", "SKEL_R_UpperArm", (-0.44, 0.0, 1.43), (-0.68, -0.02, 1.40), True),
    ("SKEL_R_Hand", "SKEL_R_Forearm", (-0.68, -0.02, 1.40), (-0.80, -0.02, 1.39), True),
    ("SKEL_L_Thigh", "SKEL_Pelvis", (0.10, 0.0, 0.93), (0.10, -0.01, 0.50), False),
    ("SKEL_L_Calf", "SKEL_L_Thigh", (0.10, -0.01, 0.50), (0.10, 0.01, 0.08), True),
    ("SKEL_L_Foot", "SKEL_L_Calf", (0.10, 0.01, 0.08), (0.10, -0.14, 0.02), True),
    ("SKEL_R_Thigh", "SKEL_Pelvis", (-0.10, 0.0, 0.93), (-0.10, -0.01, 0.50), False),
    ("SKEL_R_Calf", "SKEL_R_Thigh", (-0.10, -0.01, 0.50), (-0.10, 0.01, 0.08), True),
    ("SKEL_R_Foot", "SKEL_R_Calf", (-0.10, 0.01, 0.08), (-0.10, -0.14, 0.02), True),
)


def _create_socket_empty(
    scene: object,
    arm_obj: object,
    name: str,
    parent_bone: str,
    world_pos: Tuple[float, float, float],
    kind: str,
    proxy_part: str,
    extra_props: Optional[Dict[str, object]] = None,
) -> object:
    """Create a pre-wired `SOCKET_*` Empty parented to `parent_bone` on `arm_obj`."""
    empty_obj = bpy.data.objects.new(name, None)
    empty_obj.empty_display_type = "ARROWS"
    empty_obj.empty_display_size = 0.06
    scene.collection.objects.link(empty_obj)

    empty_obj.parent = arm_obj
    empty_obj.parent_type = "BONE"
    empty_obj.parent_bone = parent_bone
    empty_obj.matrix_parent_inverse = Matrix.Identity(4)
    # Position in world space with clean canonical identity rotation (matching BACKLOT_OT_add_socket)
    # so the socket does not inherit Edit-Mode bone roll.
    bpy.context.view_layer.update()
    empty_obj.matrix_world = Matrix.Translation(Vector(world_pos))

    empty_obj["backlot_parent_bone"] = parent_bone
    empty_obj["backlot_target_role"] = "initiator"
    empty_obj["backlot_proxy_part"] = proxy_part
    if kind != "point":
        empty_obj["backlot_socket_kind"] = kind
    if extra_props:
        for key, val in extra_props.items():
            empty_obj[key] = val
    return empty_obj


def build_starter_rig() -> object:
    """Build the canonical `rage9_biped_v1` armature, scene settings, and example sockets."""
    if not HAS_BPY:
        raise RuntimeError("build_starter_rig() must be run inside Blender (bpy unavailable)")

    scene = bpy.context.scene
    scene.unit_settings.system = "METRIC"
    scene.unit_settings.scale_length = 1.0
    scene.render.fps = 30
    scene.render.fps_base = 1.0

    # Clear default Cube/Camera/Light only if starting from a fresh template or keep clean.
    arm_data = bpy.data.armatures.new("rage9_biped_v1")
    arm_data.display_type = "OCTAHEDRAL"
    arm_obj = bpy.data.objects.new("rage9_biped_v1", arm_data)
    scene.collection.objects.link(arm_obj)

    bpy.context.view_layer.objects.active = arm_obj
    arm_obj.select_set(True)

    bpy.ops.object.mode_set(mode="EDIT")
    edit_bones = arm_data.edit_bones
    created: Dict[str, object] = {}
    for bone_name, parent_name, head, tail, use_connect in RAGE9_BIPED_V1_SPEC:
        eb = edit_bones.new(bone_name)
        eb.head = head
        eb.tail = tail
        if parent_name is not None:
            eb.parent = created[parent_name]
            eb.use_connect = use_connect
        created[bone_name] = eb
    bpy.ops.object.mode_set(mode="OBJECT")

    # Authoring custom properties required by backlot_export.py
    arm_obj["backlot_role"] = "initiator"
    arm_obj["backlot_anim_dict"] = "backlot@starter@rig"
    arm_obj["backlot_bone_mask"] = "full_body_locomotion"
    arm_obj["backlot_allow_pelvis_comp"] = True
    arm_obj["backlot_max_knee_flex_deg"] = 48.0
    arm_obj["backlot_rig_profile"] = "rage9_biped_v1"

    for pbone in arm_obj.pose.bones:
        pbone.rotation_mode = "QUATERNION"

    # Pre-wired example sockets: Point, Corridor, and Chain
    _create_socket_empty(
        scene=scene,
        arm_obj=arm_obj,
        name="SOCKET_chest_center",
        parent_bone="SKEL_Spine3",
        world_pos=(0.0, -0.11, 1.44),
        kind="point",
        proxy_part="chest",
    )
    _create_socket_empty(
        scene=scene,
        arm_obj=arm_obj,
        name="SOCKET_oral_cavity",
        parent_bone="SKEL_Head",
        world_pos=(0.0, -0.10, 1.65),
        kind="corridor",
        proxy_part="head",
        extra_props={
            "entry_radius_m": 0.025,
            "min_depth_m": 0.02,
            "max_depth_m": 0.14,
            "curve_bend_deg": [15.0, 0.0],
        },
    )
    _create_socket_empty(
        scene=scene,
        arm_obj=arm_obj,
        name="SOCKET_pelvic_probe",
        parent_bone="SKEL_Pelvis",
        world_pos=(0.0, -0.10, 0.96),
        kind="chain",
        proxy_part="pelvis",
        extra_props={
            "chain_bones": ["SKEL_Pelvis", "SKEL_Spine0", "SKEL_Spine1"],
            "segment_radii_m": [0.035, 0.030, 0.025],
            "max_bend_per_joint_deg": 25.0,
        },
    )

    bpy.context.view_layer.objects.active = arm_obj
    return arm_obj


# ---------------------------------------------------------------------------
# Calibrated (engine-true) rig: built from a live `rig_calibration.json`.
#
# Everything below up to `build_calibrated_rig` is pure Python (no bpy) so it is unit-testable. Quaternions are
# `(x, y, z, w)`; positions are skeleton object space metres (Z-up, right-handed), identical to Blender armature
# object space for an unrotated unit-scale armature.
# ---------------------------------------------------------------------------
Vec3 = Tuple[float, float, float]
Quat4 = Tuple[float, float, float, float]

_CORE_BONE_NAMES = tuple(spec[0] for spec in RAGE9_BIPED_V1_SPEC)
_FINGER_NAME_RE = re.compile(r"^SKEL_[LR]_Finger\d\d$")
_FINGER_ROOT_SUFFIXES = ("00", "10", "20", "30", "40")
_PROP_SOCKET_NAME_RE = re.compile(r"^PH_[LR]_Hand$")
_FALLBACK_FORWARD: Vec3 = (0.0, -1.0, 0.0)
_MIN_BONE_LEN_M = 0.005


def _is_registry_bone_name(name: str) -> bool:
    """True for the 62 extended canonical bones: 22 core, `PH_{L,R}_Hand`, and 38 finger phalanges."""
    return name in _CORE_BONE_NAMES or bool(_FINGER_NAME_RE.match(name)) or bool(_PROP_SOCKET_NAME_RE.match(name))


def _v_sub(a: Vec3, b: Vec3) -> Vec3:
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def _v_add(a: Vec3, b: Vec3) -> Vec3:
    return (a[0] + b[0], a[1] + b[1], a[2] + b[2])


def _v_scale(a: Vec3, s: float) -> Vec3:
    return (a[0] * s, a[1] * s, a[2] * s)


def _v_len(a: Vec3) -> float:
    return math.sqrt(a[0] * a[0] + a[1] * a[1] + a[2] * a[2])


def _v_unit(a: Vec3, fallback: Vec3 = (0.0, 0.0, 1.0)) -> Vec3:
    n = _v_len(a)
    return (a[0] / n, a[1] / n, a[2] / n) if n > 1e-9 else fallback


def _v_dot(a: Vec3, b: Vec3) -> float:
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def _q_norm(q: Sequence[float]) -> Quat4:
    n = math.sqrt(sum(float(c) * float(c) for c in q))
    if n < 1e-12:
        return (0.0, 0.0, 0.0, 1.0)
    return (float(q[0]) / n, float(q[1]) / n, float(q[2]) / n, float(q[3]) / n)


def _q_rotate(q: Quat4, v: Vec3) -> Vec3:
    qx, qy, qz, qw = _q_norm(q)
    vx, vy, vz = v
    tx = 2.0 * (qy * vz - qz * vy)
    ty = 2.0 * (qz * vx - qx * vz)
    tz = 2.0 * (qx * vy - qy * vx)
    return (
        vx + qw * tx + (qy * tz - qz * ty),
        vy + qw * ty + (qz * tx - qx * tz),
        vz + qw * tz + (qx * ty - qy * tx),
    )


def load_calibration_json(path: object) -> Dict[str, object]:
    """Load a `rig_calibration.json` and check the minimal structural contract."""
    with open(str(path), "r", encoding="utf-8") as fh:
        calib = json.load(fh)
    if not isinstance(calib, dict) or int(calib.get("schema_version", 0)) != 1:
        raise ValueError(f"{path}: unsupported rig calibration (schema_version must be 1)")
    if not calib.get("bones"):
        raise ValueError(f"{path}: rig calibration has no bones")
    return calib


@dataclass
class CalibratedRigSpec:
    """Pure-Python engine-true rig description derived from a `rig_calibration.json`."""

    engine_profile: str
    game_build: str
    #: `(bone_name, parent_name, head_xyz, tail_xyz, use_connect)` — same tuple layout as `RAGE9_BIPED_V1_SPEC`.
    bones: Tuple[Tuple[str, Optional[str], Vec3, Vec3, bool], ...]
    #: Engine rest object-space rotation per bone (xyzw).
    bone_rest_rot: Dict[str, Quat4]
    #: Landmark id (`face.mouth_center`) -> object-space position.
    landmarks: Dict[str, Vec3]
    #: Landmark id -> anchor bone name.
    landmark_anchors: Dict[str, str]
    #: Landmark id -> outward normal (object space).
    landmark_normals: Dict[str, Vec3]
    #: `PH_{L,R}_Hand` -> `{"position", "rotation_xyzw", "parent_bone", "side"}`.
    prop_sockets: Dict[str, Dict[str, object]]
    #: Engine-true forward direction (object space), derived from the face landmark normals.
    forward: Vec3
    #: Pre-wired `SOCKET_*` empties as `{name, parent_bone, world_pos, world_rot_xyzw, kind, proxy_part, props}`.
    sockets: List[Dict[str, object]] = field(default_factory=list)
    #: Calibrated prop preview (`None` when the calibration carries no prop geometry).
    prop_preview: Optional[Dict[str, object]] = None

    def head(self, bone_name: str) -> Vec3:
        for name, _parent, head, _tail, _conn in self.bones:
            if name == bone_name:
                return head
        raise KeyError(bone_name)


def _landmark_world(calib: Dict[str, object], lm: Dict[str, object], by_name: Dict[str, Dict[str, object]]):
    anchor = by_name.get(str(lm["anchor_bone"]))
    if anchor is None:
        return None
    a_pos = tuple(float(v) for v in anchor["rest_obj_pos"])
    a_rot = _q_norm(anchor["rest_obj_rot"])  # type: ignore[arg-type]
    local = tuple(float(v) for v in lm["local_from_anchor_m"])
    pos = _v_add(a_pos, _q_rotate(a_rot, local))  # type: ignore[arg-type]
    normal = _q_rotate(a_rot, tuple(float(v) for v in lm["outward_normal_local"]))  # type: ignore[arg-type]
    return pos, normal


def _metric_m(calib: Dict[str, object], key: str) -> Optional[float]:
    metrics = calib.get("skeleton_metrics")
    if isinstance(metrics, dict) and key in metrics:
        try:
            return float(metrics[key]) / 1000.0
        except (TypeError, ValueError):
            return None
    return None


def spec_from_rig_calibration(calib: Dict[str, object]) -> CalibratedRigSpec:
    """Derive the exact engine-true rig layout from `calib` (pure Python, no bpy).

    Bone heads are the engine rest pivots verbatim (`rest_obj_pos`), so `SKEL_Head` sits at cranium level and
    every finger/`PH_*_Hand` socket matches the live skeleton to float precision. Tails are derived from the
    hierarchy (primary child, finger-root centroid for hands, extrapolation for leaves).
    """
    raw_bones = [b for b in calib["bones"] if _is_registry_bone_name(str(b["name"]))]  # type: ignore[union-attr]
    all_by_index = {int(b.get("index", i)): b for i, b in enumerate(calib["bones"])}  # type: ignore[arg-type]
    by_name = {str(b["name"]): b for b in calib["bones"]}  # type: ignore[union-attr]
    selected = {str(b["name"]) for b in raw_bones}

    def parent_name_of(b: Dict[str, object]) -> Optional[str]:
        idx = int(b.get("composite_parent_index", b.get("parent_index", -1)))  # type: ignore[arg-type]
        guard = 0
        while idx >= 0 and idx in all_by_index and guard < 4096:
            cand = str(all_by_index[idx]["name"])
            if cand in selected:
                return cand
            idx = int(all_by_index[idx].get("composite_parent_index", all_by_index[idx].get("parent_index", -1)))  # type: ignore[arg-type]
            guard += 1
        return None

    parents = {str(b["name"]): parent_name_of(b) for b in raw_bones}
    heads: Dict[str, Vec3] = {
        str(b["name"]): tuple(float(v) for v in b["rest_obj_pos"]) for b in raw_bones  # type: ignore[misc]
    }
    children: Dict[str, List[str]] = {n: [] for n in heads}
    for n, p in parents.items():
        if p is not None:
            children[p].append(n)

    # Engine-true forward axis from the face landmarks (outward normals), falling back to canonical -Y.
    forward = _FALLBACK_FORWARD
    landmarks: Dict[str, Vec3] = {}
    landmark_anchors: Dict[str, str] = {}
    landmark_normals: Dict[str, Vec3] = {}
    for lm in calib.get("landmarks", []):  # type: ignore[union-attr]
        res = _landmark_world(calib, lm, by_name)
        if res is None:
            continue
        lm_id = str(lm["id"])
        landmarks[lm_id] = res[0]
        landmark_anchors[lm_id] = str(lm["anchor_bone"])
        landmark_normals[lm_id] = _v_unit(res[1], _FALLBACK_FORWARD)
    face_normals = [n for k, n in landmark_normals.items() if k.startswith("face.")]
    if face_normals:
        acc = (sum(n[0] for n in face_normals), sum(n[1] for n in face_normals), sum(n[2] for n in face_normals))
        forward = _v_unit(acc, _FALLBACK_FORWARD)
        # Keep the forward axis horizontal (a face normal may tilt slightly).
        forward = _v_unit((forward[0], forward[1], 0.0), _FALLBACK_FORWARD)

    def incoming_dir(name: str) -> Optional[Vec3]:
        p = parents.get(name)
        if p is None:
            return None
        return _v_unit(_v_sub(heads[name], heads[p]))

    def segment_len(name: str) -> float:
        p = parents.get(name)
        return _v_len(_v_sub(heads[name], heads[p])) if p is not None else 0.0

    def primary_child(name: str) -> Optional[str]:
        cands = [c for c in children[name] if not _PROP_SOCKET_NAME_RE.match(c)]
        if not cands:
            return None
        inc = incoming_dir(name)
        if inc is None:
            return cands[0]
        return max(cands, key=lambda c: _v_dot(_v_unit(_v_sub(heads[c], heads[name])), inc))

    tails: Dict[str, Vec3] = {}
    for b in raw_bones:
        name = str(b["name"])
        head = heads[name]
        tail: Optional[Vec3] = None
        if _PROP_SOCKET_NAME_RE.match(name):
            # Socket bone: short stub along the true socket frame's +Y (bone axis) so the frame is visible.
            rot = _q_norm(b["rest_obj_rot"])  # type: ignore[arg-type]
            tail = _v_add(head, _v_scale(_q_rotate(rot, (0.0, 1.0, 0.0)), 0.04))
        elif name in ("SKEL_L_Hand", "SKEL_R_Hand"):
            roots = [c for c in children[name] if _FINGER_NAME_RE.match(c) and c[-2:] in _FINGER_ROOT_SUFFIXES]
            if roots:
                tail = (
                    sum(heads[c][0] for c in roots) / len(roots),
                    sum(heads[c][1] for c in roots) / len(roots),
                    sum(heads[c][2] for c in roots) / len(roots),
                )
        if tail is None:
            child = primary_child(name)
            if child is not None:
                tail = heads[child]
            else:
                inc = incoming_dir(name) or (0.0, 0.0, -1.0)
                seg = segment_len(name)
                if name.endswith("_Foot"):
                    # Foot leaf points along the engine-true forward axis.
                    p_name = parents.get(name)
                    calf_len = segment_len(p_name) if p_name else 0.4
                    tail = _v_add(head, _v_scale(forward, max(0.1, 0.32 * calf_len)))
                elif name == "SKEL_Head":
                    tail = _v_add(head, _v_scale(inc, max(0.12, 0.6 * seg)))
                else:
                    tail = _v_add(head, _v_scale(inc, max(_MIN_BONE_LEN_M * 2.0, 0.7 * seg)))
        if _v_len(_v_sub(tail, head)) < _MIN_BONE_LEN_M:
            tail = _v_add(head, (0.0, 0.0, _MIN_BONE_LEN_M))
        tails[name] = tail

    bone_specs: List[Tuple[str, Optional[str], Vec3, Vec3, bool]] = []
    for b in raw_bones:
        name = str(b["name"])
        parent = parents[name]
        # `use_connect` means this bone's head coincides with its parent's tail (exact float equality).
        connect = parent is not None and tails[parent] == heads[name]
        bone_specs.append((name, parent, heads[name], tails[name], connect))

    rest_rots = {str(b["name"]): _q_norm(b["rest_obj_rot"]) for b in raw_bones}  # type: ignore[arg-type]

    prop_sockets: Dict[str, Dict[str, object]] = {}
    for sock in calib.get("prop_sockets", []):  # type: ignore[union-attr]
        bname = str(sock["bone_name"])
        parent = by_name.get(str(sock["parent_bone_name"]))
        if bname in by_name:
            pos = tuple(float(v) for v in by_name[bname]["rest_obj_pos"])  # type: ignore[arg-type]
        elif parent is not None:
            p_rot = _q_norm(parent["rest_obj_rot"])  # type: ignore[arg-type]
            pos = _v_add(
                tuple(float(v) for v in parent["rest_obj_pos"]),  # type: ignore[arg-type]
                _q_rotate(p_rot, tuple(float(v) for v in sock["offset_from_parent_m"])),  # type: ignore[arg-type]
            )
        else:
            continue
        side = "l" if bname.upper().startswith("PH_L") else "r"
        prop_sockets[bname] = {
            "position": pos,
            "rotation_xyzw": _q_norm(sock.get("rest_obj_rot") or (0.0, 0.0, 0.0, 1.0)),
            "parent_bone": str(sock["parent_bone_name"]),
            "side": side,
        }

    sockets: List[Dict[str, object]] = []
    if "SKEL_Spine3" in heads:
        depth = _metric_m(calib, "chest_anterior_mm")
        if depth is None:
            depth = 0.5 * (_metric_m(calib, "chest_depth_mm") or 0.2)
        sockets.append(
            {
                "name": "SOCKET_chest_center",
                "parent_bone": "SKEL_Spine3",
                "world_pos": _v_add(heads["SKEL_Spine3"], _v_scale(forward, depth)),
                "world_rot_xyzw": (0.0, 0.0, 0.0, 1.0),
                "kind": "point",
                "proxy_part": "chest",
                "props": {},
            }
        )
    if "face.mouth_center" in landmarks and "SKEL_Head" in heads:
        sockets.append(
            {
                "name": "SOCKET_oral_cavity",
                "parent_bone": "SKEL_Head",
                "world_pos": landmarks["face.mouth_center"],
                "world_rot_xyzw": (0.0, 0.0, 0.0, 1.0),
                "kind": "corridor",
                "proxy_part": "head",
                "props": {
                    "entry_radius_m": 0.025,
                    "min_depth_m": 0.02,
                    "max_depth_m": 0.14,
                    "curve_bend_deg": [15.0, 0.0],
                    "anchor_landmark": "face.mouth_center",
                },
            }
        )
    if "pelvis.corridor_entry" in landmarks and "SKEL_Pelvis" in heads:
        sockets.append(
            {
                "name": "SOCKET_pelvic_probe",
                "parent_bone": "SKEL_Pelvis",
                "world_pos": landmarks["pelvis.corridor_entry"],
                "world_rot_xyzw": (0.0, 0.0, 0.0, 1.0),
                "kind": "chain",
                "proxy_part": "pelvis",
                "props": {
                    "chain_bones": ["SKEL_Pelvis", "SKEL_Spine0", "SKEL_Spine1"],
                    "segment_radii_m": [0.035, 0.030, 0.025],
                    "max_bend_per_joint_deg": 25.0,
                    "anchor_landmark": "pelvis.corridor_entry",
                },
            }
        )

    prop_preview: Optional[Dict[str, object]] = None
    geoms = calib.get("prop_geometries") or []
    default_grasp = str(geoms[0].get("default_grasp", "cylinder_wrap")) if geoms else "cylinder_wrap"
    for bname, info in sorted(prop_sockets.items()):
        side = str(info["side"])
        sockets.append(
            {
                "name": f"SOCKET_prop_hand_{side}",
                "parent_bone": bname,
                "world_pos": info["position"],
                "world_rot_xyzw": info["rotation_xyzw"],
                "kind": "point",
                "proxy_part": f"{side}_hand",
                "props": {"anchor_landmark": f"hand.prop_socket_{side}", "grasp_archetype": default_grasp},
            }
        )
    if geoms and "PH_R_Hand" in prop_sockets:
        g = geoms[0]
        info = prop_sockets["PH_R_Hand"]
        prop_preview = {
            "name": f"PROP_PREVIEW_{str(g.get('model_name', 'prop'))}",
            "model_name": str(g.get("model_name", "prop")),
            "parent_bone": "PH_R_Hand",
            "world_pos": info["position"],
            "world_rot_xyzw": info["rotation_xyzw"],
            "min_local": tuple(float(v) for v in g["min_local"]),
            "max_local": tuple(float(v) for v in g["max_local"]),
            "pivot_offset_local": tuple(float(v) for v in g.get("pivot_offset_local", (0.0, 0.0, 0.0))),
            "default_grasp": default_grasp,
        }

    return CalibratedRigSpec(
        engine_profile=str(calib.get("engine_profile", "unknown")),
        game_build=str(calib.get("game_build", "")),
        bones=tuple(bone_specs),
        bone_rest_rot=rest_rots,
        landmarks=landmarks,
        landmark_anchors=landmark_anchors,
        landmark_normals=landmark_normals,
        prop_sockets=prop_sockets,
        forward=forward,
        sockets=sockets,
        prop_preview=prop_preview,
    )


def landmark_empty_name(landmark_id: str) -> str:
    """`face.mouth_center` -> `LANDMARK_face_mouth_center`."""
    return "LANDMARK_" + re.sub(r"[^A-Za-z0-9]+", "_", landmark_id).strip("_")


def _prop_preview_box(min_local: Vec3, max_local: Vec3) -> Tuple[List[Vec3], List[Tuple[int, int, int, int]]]:
    x0, y0, z0 = min_local
    x1, y1, z1 = max_local
    verts = [
        (x0, y0, z0), (x1, y0, z0), (x1, y1, z0), (x0, y1, z0),
        (x0, y0, z1), (x1, y0, z1), (x1, y1, z1), (x0, y1, z1),
    ]  # fmt: skip
    faces = [(0, 3, 2, 1), (4, 5, 6, 7), (0, 1, 5, 4), (1, 2, 6, 5), (2, 3, 7, 6), (3, 0, 4, 7)]
    return verts, faces


def _place_on_bone(obj: object, arm_obj: object, bone_name: str, world_pos: Vec3, world_rot_xyzw: Quat4) -> None:
    """Parent `obj` to `bone_name` and pin it to an exact world-space frame."""
    obj.parent = arm_obj  # type: ignore[attr-defined]
    obj.parent_type = "BONE"  # type: ignore[attr-defined]
    obj.parent_bone = bone_name  # type: ignore[attr-defined]
    obj.matrix_parent_inverse = Matrix.Identity(4)  # type: ignore[attr-defined]
    bpy.context.view_layer.update()
    x, y, z, w = world_rot_xyzw
    rot = Quaternion((w, x, y, z)).to_matrix().to_4x4()
    obj.matrix_world = Matrix.Translation(Vector(world_pos)) @ rot  # type: ignore[attr-defined]


def build_calibrated_rig(calib: Dict[str, object]) -> object:
    """Build an engine-true armature from a live `rig_calibration.json` (requires Blender / bpy).

    - Exact pivots for the 22 core bones, 38 `SKEL_{L,R}_Finger*` phalanges and `PH_{L,R}_Hand` sockets.
    - `LANDMARK_*` empties (mouth center, nose tip, jaw hinge, pelvis corridor entry, ...) bone-parented to
      their anchor bone at the exact calibrated world position.
    - Pre-wired `SOCKET_*` empties carrying `anchor_landmark` / `grasp_archetype` for `manifest.toml` export.
    - A prop preview box in the true `PH_R_Hand` socket frame when the calibration carries prop geometry.
    - `arm_obj["backlot_calibration_profile"] = calib["engine_profile"]`.
    """
    if not HAS_BPY:
        raise RuntimeError("build_calibrated_rig() must be run inside Blender (bpy unavailable)")

    spec = spec_from_rig_calibration(calib)
    scene = bpy.context.scene
    scene.unit_settings.system = "METRIC"
    scene.unit_settings.scale_length = 1.0
    scene.render.fps = 30
    scene.render.fps_base = 1.0

    arm_data = bpy.data.armatures.new("rage9_biped_v1")
    arm_data.display_type = "OCTAHEDRAL"
    arm_obj = bpy.data.objects.new("rage9_biped_v1", arm_data)
    scene.collection.objects.link(arm_obj)
    bpy.context.view_layer.objects.active = arm_obj
    arm_obj.select_set(True)

    bpy.ops.object.mode_set(mode="EDIT")
    edit_bones = arm_data.edit_bones
    created: Dict[str, object] = {}
    for bone_name, parent_name, head, tail, use_connect in spec.bones:
        eb = edit_bones.new(bone_name)
        eb.head = head
        eb.tail = tail
        if parent_name is not None and parent_name in created:
            eb.parent = created[parent_name]
            eb.use_connect = use_connect
        created[bone_name] = eb
    bpy.ops.object.mode_set(mode="OBJECT")

    arm_obj["backlot_role"] = "initiator"
    arm_obj["backlot_anim_dict"] = "backlot@calibrated@rig"
    arm_obj["backlot_bone_mask"] = "full_body_locomotion"
    arm_obj["backlot_allow_pelvis_comp"] = True
    arm_obj["backlot_max_knee_flex_deg"] = 48.0
    arm_obj["backlot_rig_profile"] = "rage9_biped_v1"
    arm_obj["backlot_calibration_profile"] = calib["engine_profile"]
    arm_obj["backlot_calibration_build"] = str(calib.get("game_build", ""))

    for pbone in arm_obj.pose.bones:
        pbone.rotation_mode = "QUATERNION"

    for lm_id, pos in spec.landmarks.items():
        empty = bpy.data.objects.new(landmark_empty_name(lm_id), None)
        empty.empty_display_type = "SPHERE"
        empty.empty_display_size = 0.012
        scene.collection.objects.link(empty)
        anchor = spec.landmark_anchors.get(lm_id)
        if anchor and anchor in created:
            _place_on_bone(empty, arm_obj, anchor, pos, (0.0, 0.0, 0.0, 1.0))
        else:
            empty.location = Vector(pos)
        empty["backlot_landmark_id"] = lm_id
        empty["backlot_landmark_anchor_bone"] = anchor or ""

    for sock in spec.sockets:
        parent_bone = str(sock["parent_bone"])
        if parent_bone not in created:
            continue
        empty = _create_socket_empty(
            scene=scene,
            arm_obj=arm_obj,
            name=str(sock["name"]),
            parent_bone=parent_bone,
            world_pos=sock["world_pos"],  # type: ignore[arg-type]
            kind=str(sock["kind"]),
            proxy_part=str(sock["proxy_part"]),
            extra_props=dict(sock["props"]),  # type: ignore[arg-type]
        )
        rot = sock["world_rot_xyzw"]
        if tuple(rot) != (0.0, 0.0, 0.0, 1.0):  # type: ignore[arg-type]
            _place_on_bone(empty, arm_obj, parent_bone, sock["world_pos"], rot)  # type: ignore[arg-type]

    if spec.prop_preview is not None and str(spec.prop_preview["parent_bone"]) in created:
        pv = spec.prop_preview
        verts, faces = _prop_preview_box(pv["min_local"], pv["max_local"])  # type: ignore[arg-type]
        mesh = bpy.data.meshes.new(str(pv["name"]))
        mesh.from_pydata(verts, [], faces)
        mesh.update()
        prop_obj = bpy.data.objects.new(str(pv["name"]), mesh)
        scene.collection.objects.link(prop_obj)
        _place_on_bone(prop_obj, arm_obj, str(pv["parent_bone"]), pv["world_pos"], pv["world_rot_xyzw"])  # type: ignore[arg-type]
        prop_obj.display_type = "WIRE"
        prop_obj["backlot_prop_model"] = pv["model_name"]
        prop_obj["backlot_grasp_archetype"] = pv["default_grasp"]

    bpy.context.view_layer.objects.active = arm_obj
    return arm_obj


def _parse_blender_args(argv: List[str]) -> argparse.Namespace:
    if "--" in argv:
        script_args = argv[argv.index("--") + 1 :]
    else:
        script_args = []
    parser = argparse.ArgumentParser(description="Create starter rage9_biped_v1 Blender rig")
    parser.add_argument("--out", type=Path, default=None, help="Output .blend file path")
    parser.add_argument(
        "--calibration",
        type=Path,
        default=None,
        help="Path to a live rig_calibration.json (backlot-cli live export-rig-calibration); builds an "
        "engine-true rig (exact pivots, 38 fingers, PH_* sockets, LANDMARK_* empties) instead of the legacy starter",
    )
    return parser.parse_args(script_args)


def main(argv: Optional[List[str]] = None) -> int:
    if not HAS_BPY:
        print(
            "[create_starter_rig] bpy is not available; run via `blender --background --python "
            "tools/blender/create_starter_rig.py -- --out starter_rig.blend`.",
            file=sys.stderr,
        )
        return 1

    args = _parse_blender_args(sys.argv if argv is None else argv)
    if args.calibration is not None:
        calib = load_calibration_json(args.calibration)
        arm_obj = build_calibrated_rig(calib)
        print(
            f"[create_starter_rig] built calibrated {arm_obj.name} "
            f"({len(arm_obj.data.bones)} bones, profile={arm_obj.get('backlot_calibration_profile')})"
        )
    else:
        arm_obj = build_starter_rig()
        print(f"[create_starter_rig] built {arm_obj.name} ({len(arm_obj.data.bones)} bones, 30 fps, 1.0 m)")

    if args.out is not None:
        out_path = args.out.resolve()
        out_path.parent.mkdir(parents=True, exist_ok=True)
        bpy.ops.wm.save_as_mainfile(filepath=str(out_path))
        print(f"[create_starter_rig] saved {out_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
