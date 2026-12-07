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
  `docs/src/content/docs/animators/blender-rig-spec.md` hierarchy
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
    arm_obj["backlot_calibration_json"] = json.dumps(calib)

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


# ---------------------------------------------------------------------------
# Calibrated IK/FK Animator Control Rig (`CTRL_*` layered non-destructively
# over the exact 62-bone calibrated `SKEL_*`/`PH_*` deform hierarchy).
# ---------------------------------------------------------------------------
CONTROL_BONE_PREFIX = "CTRL_"
_FINGER_GROUP_NAMES = ("thumb", "index", "middle", "ring", "pinky")


@dataclass
class ControlBoneSpec:
    """Pure-Python specification for a single non-deforming `CTRL_*` control bone."""

    name: str
    parent: Optional[str]
    head: Vec3
    tail: Vec3
    roll_source_bone: Optional[str] = None
    group: str = "Controls"


def _compute_pole_position(
    upper_head: Vec3,
    mid_head: Vec3,
    end_head: Vec3,
    fallback_dir: Vec3,
    distance_m: float,
) -> Vec3:
    """Place an IK pole target along the natural rest bend plane (or `fallback_dir` if straight)."""
    v_chord = _v_sub(end_head, upper_head)
    chord_len = _v_len(v_chord)
    if chord_len > 1e-5:
        chord_dir = _v_scale(v_chord, 1.0 / chord_len)
        v_mid = _v_sub(mid_head, upper_head)
        proj = _v_scale(chord_dir, _v_dot(v_mid, chord_dir))
        bend_vec = _v_sub(v_mid, proj)
        if _v_len(bend_vec) > 0.004:
            bend_dir = _v_unit(bend_vec, fallback_dir)
            return _v_add(mid_head, _v_scale(bend_dir, distance_m))
    return _v_add(mid_head, _v_scale(_v_unit(fallback_dir, (0.0, -1.0, 0.0)), distance_m))


def control_rig_spec_from_bones(
    bone_heads: Dict[str, Vec3],
    bone_tails: Dict[str, Vec3],
    forward: Vec3 = _FALLBACK_FORWARD,
    calibration_dict: Optional[Dict[str, object]] = None,
) -> List[ControlBoneSpec]:
    """Build the pure-Python `CTRL_*` control-rig layout on top of an existing skeleton's rest bones.

    Never alters deform bone coordinates; every returned bone is non-deforming (`CTRL_*`).
    """
    fwd = _v_unit((forward[0], forward[1], 0.0), _FALLBACK_FORWARD)
    if calibration_dict is not None:
        try:
            fwd = spec_from_rig_calibration(calibration_dict).forward
        except Exception:
            pass
    bwd = _v_scale(fwd, -1.0)

    specs: List[ControlBoneSpec] = []

    def _tail_or(name: str, fallback_offset: Vec3) -> Vec3:
        if name in bone_tails and name in bone_heads and _v_len(_v_sub(bone_tails[name], bone_heads[name])) > 1e-4:
            return bone_tails[name]
        h = bone_heads.get(name, (0.0, 0.0, 0.0))
        return _v_add(h, fallback_offset)

    # 1. Root & Pelvis controls
    root_h = bone_heads.get("SKEL_ROOT", (0.0, 0.0, 0.0))
    root_t = _tail_or("SKEL_ROOT", _v_scale(fwd, 0.25))
    specs.append(ControlBoneSpec("CTRL_ROOT", None, root_h, root_t, roll_source_bone="SKEL_ROOT", group="Root"))

    if "SKEL_Pelvis" in bone_heads:
        pel_h = bone_heads["SKEL_Pelvis"]
        pel_t = _tail_or("SKEL_Pelvis", (0.0, 0.0, 0.14))
        specs.append(
            ControlBoneSpec("CTRL_Pelvis", "CTRL_ROOT", pel_h, pel_t, roll_source_bone="SKEL_Pelvis", group="Torso")
        )

    # 2. Chest & Head Aim Targets
    if "SKEL_Spine3" in bone_heads:
        ch_h = _v_add(bone_heads["SKEL_Spine3"], _v_scale(fwd, 0.60))
        ch_t = _v_add(ch_h, (0.0, 0.0, 0.10))
        specs.append(ControlBoneSpec("CTRL_Aim_Chest", "CTRL_ROOT", ch_h, ch_t, group="Aim"))
    if "SKEL_Head" in bone_heads:
        hd_h = _v_add(bone_heads["SKEL_Head"], _v_scale(fwd, 0.60))
        hd_t = _v_add(hd_h, (0.0, 0.0, 0.08))
        aim_parent = "CTRL_Aim_Chest" if "SKEL_Spine3" in bone_heads else "CTRL_ROOT"
        specs.append(ControlBoneSpec("CTRL_Aim_Head", aim_parent, hd_h, hd_t, group="Aim"))

    # 3. Left & Right IK/FK Hands + Elbow Poles + Finger Curl Drivers + Prop Socket Controls
    for side in ("L", "R"):
        ua = f"SKEL_{side}_UpperArm"
        fa = f"SKEL_{side}_Forearm"
        ha = f"SKEL_{side}_Hand"
        clav = f"SKEL_{side}_Clavicle"
        ph = f"PH_{side}_Hand"
        if ua in bone_heads and fa in bone_heads and ha in bone_heads:
            ik_h = bone_heads[ha]
            ik_t = _tail_or(ha, _v_scale(fwd, 0.10))
            specs.append(
                ControlBoneSpec(f"CTRL_IK_Hand_{side}", "CTRL_ROOT", ik_h, ik_t, roll_source_bone=ha, group="IK_Arms")
            )
            pole_h = _compute_pole_position(bone_heads[ua], bone_heads[fa], bone_heads[ha], bwd, 0.35)
            pole_t = _v_add(pole_h, _v_scale(bwd, 0.08))
            specs.append(ControlBoneSpec(f"CTRL_Pole_Elbow_{side}", "CTRL_ROOT", pole_h, pole_t, group="IK_Arms"))

            # FK arm chain matching exact deform rest geometry
            fk_parent = clav if clav in bone_heads else ("SKEL_Spine3" if "SKEL_Spine3" in bone_heads else "CTRL_ROOT")
            specs.append(
                ControlBoneSpec(
                    f"CTRL_FK_UpperArm_{side}", fk_parent, bone_heads[ua], _tail_or(ua, (0.0, 0.0, -0.25)),
                    roll_source_bone=ua, group="FK_Arms",
                )
            )
            specs.append(
                ControlBoneSpec(
                    f"CTRL_FK_Forearm_{side}", f"CTRL_FK_UpperArm_{side}", bone_heads[fa], _tail_or(fa, (0.0, 0.0, -0.22)),
                    roll_source_bone=fa, group="FK_Arms",
                )
            )
            specs.append(
                ControlBoneSpec(
                    f"CTRL_FK_Hand_{side}", f"CTRL_FK_Forearm_{side}", bone_heads[ha], _tail_or(ha, (0.0, 0.0, -0.10)),
                    roll_source_bone=ha, group="FK_Arms",
                )
            )

        if ha in bone_heads:
            # Finger curl master + 5 per-finger curl drivers parented under SKEL_{L,R}_Hand
            fc_h = _v_add(bone_heads[ha], (0.0, 0.0, 0.05))
            fc_t = _v_add(fc_h, (0.0, 0.0, 0.04))
            specs.append(ControlBoneSpec(f"CTRL_FingerCurl_{side}", ha, fc_h, fc_t, group="Fingers"))
            for d_idx, _dname in enumerate(_FINGER_GROUP_NAMES):
                has_digit = any(
                    b.startswith(f"SKEL_{side}_Finger{d_idx}") for b in bone_heads
                )
                if has_digit:
                    f_off = (0.012 * (d_idx - 2), 0.0, 0.02)
                    fh = _v_add(fc_h, f_off)
                    ft = _v_add(fh, (0.0, 0.0, 0.025))
                    specs.append(
                        ControlBoneSpec(
                            f"CTRL_Finger_{side}_{d_idx}", f"CTRL_FingerCurl_{side}", fh, ft, group="Fingers"
                        )
                    )

            # Prop socket control bone (parented to PH_{L,R}_Hand if present else SKEL_{L,R}_Hand)
            prop_parent = ph if ph in bone_heads else ha
            prop_h = bone_heads[prop_parent]
            prop_t = _tail_or(prop_parent, (0.0, 0.04, 0.0))
            specs.append(
                ControlBoneSpec(
                    f"CTRL_Prop_{side}", prop_parent, prop_h, prop_t, roll_source_bone=prop_parent, group="Props"
                )
            )

    # 4. Left & Right IK/FK Feet + Knee Poles + Foot-Roll Pivots
    for side in ("L", "R"):
        th = f"SKEL_{side}_Thigh"
        ca = f"SKEL_{side}_Calf"
        ft = f"SKEL_{side}_Foot"
        if th in bone_heads and ca in bone_heads and ft in bone_heads:
            foot_h = bone_heads[ft]
            foot_t = _tail_or(ft, _v_scale(fwd, 0.14))
            floor_z = min(foot_h[2], foot_t[2], root_h[2])
            ik_foot_h = (foot_h[0], foot_h[1], floor_z)
            ik_foot_t = _v_add(ik_foot_h, _v_scale(fwd, 0.16))
            specs.append(ControlBoneSpec(f"CTRL_IK_Foot_{side}", "CTRL_ROOT", ik_foot_h, ik_foot_t, group="IK_Legs"))

            heel_h = _v_add(ik_foot_h, _v_scale(bwd, 0.06))
            heel_t = _v_add(heel_h, (0.0, 0.0, 0.05))
            specs.append(
                ControlBoneSpec(f"CTRL_FootRoll_Heel_{side}", f"CTRL_IK_Foot_{side}", heel_h, heel_t, group="IK_Legs")
            )

            ball_h = _v_add(ik_foot_h, _v_scale(fwd, 0.10))
            ball_t = _v_add(ball_h, (0.0, 0.0, 0.05))
            specs.append(
                ControlBoneSpec(
                    f"CTRL_FootRoll_Ball_{side}", f"CTRL_FootRoll_Heel_{side}", ball_h, ball_t, group="IK_Legs"
                )
            )

            specs.append(
                ControlBoneSpec(
                    f"CTRL_FootRoll_Ankle_{side}",
                    f"CTRL_FootRoll_Ball_{side}",
                    foot_h,
                    foot_t,
                    roll_source_bone=ft,
                    group="IK_Legs",
                )
            )

            pole_h = _compute_pole_position(bone_heads[th], bone_heads[ca], bone_heads[ft], fwd, 0.40)
            pole_t = _v_add(pole_h, _v_scale(fwd, 0.08))
            specs.append(ControlBoneSpec(f"CTRL_Pole_Knee_{side}", "CTRL_ROOT", pole_h, pole_t, group="IK_Legs"))

            fk_leg_parent = "SKEL_Pelvis" if "SKEL_Pelvis" in bone_heads else "CTRL_ROOT"
            specs.append(
                ControlBoneSpec(
                    f"CTRL_FK_Thigh_{side}", fk_leg_parent, bone_heads[th], _tail_or(th, (0.0, 0.0, -0.40)),
                    roll_source_bone=th, group="FK_Legs",
                )
            )
            specs.append(
                ControlBoneSpec(
                    f"CTRL_FK_Calf_{side}", f"CTRL_FK_Thigh_{side}", bone_heads[ca], _tail_or(ca, (0.0, 0.0, -0.40)),
                    roll_source_bone=ca, group="FK_Legs",
                )
            )
            specs.append(
                ControlBoneSpec(
                    f"CTRL_FK_Foot_{side}", f"CTRL_FK_Calf_{side}", foot_h, foot_t,
                    roll_source_bone=ft, group="FK_Legs",
                )
            )

    return specs


def _compute_blender_ik_pole_angle(upper_eb: object, end_head: object, pole_head: object) -> float:
    """Compute Blender IK `pole_angle` (radians) so the 2-bone chain has zero twist drift at rest."""
    bone_y = (upper_eb.tail - upper_eb.head).normalized()  # type: ignore[attr-defined]
    bone_x = upper_eb.x_axis.normalized()  # type: ignore[attr-defined]
    to_pole = pole_head - upper_eb.head  # type: ignore[operator,attr-defined]
    pole_proj = to_pole - bone_y * to_pole.dot(bone_y)
    if pole_proj.length < 1e-6:
        return 0.0
    pole_proj.normalize()
    cos_a = max(-1.0, min(1.0, float(bone_x.dot(pole_proj))))
    sin_a = float(bone_y.dot(pole_proj.cross(bone_x)))
    return math.atan2(sin_a, cos_a)


def _add_prop_driver(
    target_struct: object,
    data_path: str,
    arm_obj: object,
    source_bone_name: str,
    prop_name: str,
    expression: str = "var",
    array_index: int = -1,
) -> None:
    """Attach a single-variable Blender driver from `pose.bones[source_bone_name][prop_name]`."""
    fcurve = (
        target_struct.driver_add(data_path, array_index)  # type: ignore[attr-defined]
        if array_index >= 0
        else target_struct.driver_add(data_path)  # type: ignore[attr-defined]
    )
    drv = fcurve.driver
    drv.type = "SCRIPTED"
    drv.expression = expression
    var = drv.variables.new()
    var.name = "var"
    var.type = "SINGLE_PROP"
    tgt = var.targets[0]
    tgt.id_type = "OBJECT"
    tgt.id = arm_obj
    tgt.data_path = f'pose.bones["{source_bone_name}"]["{prop_name}"]'


def set_prop_preview_hand_socket(armature_obj: object, side: str = "R") -> int:
    """Toggle any `PROP_PREVIEW_*` objects attached to `armature_obj` between `PH_R_Hand`, `PH_L_Hand`, or `NONE`."""
    if not HAS_BPY:
        raise RuntimeError("set_prop_preview_hand_socket() requires Blender (bpy unavailable)")
    mode = str(side or "R").strip().upper()
    if mode not in ("R", "L", "NONE"):
        raise ValueError(f"Expected side 'R', 'L', or 'NONE', got {side!r}")

    ctrl_root = armature_obj.pose.bones.get("CTRL_ROOT")  # type: ignore[attr-defined]
    if ctrl_root is not None:
        ctrl_root["prop_preview_socket"] = mode
        ctrl_root["prop_preview_hand_r"] = 1.0 if mode == "R" else 0.0
        ctrl_root["prop_preview_hand_l"] = 1.0 if mode == "L" else 0.0
    armature_obj["backlot_prop_preview_socket"] = mode  # type: ignore[index]

    updated = 0
    for obj in bpy.data.objects:
        if not obj.name.startswith("PROP_PREVIEW_"):
            continue
        if obj.parent is not armature_obj and not any(
            getattr(c, "target", None) is armature_obj for c in getattr(obj, "constraints", ())
        ):
            continue
        obj.hide_viewport = mode == "NONE"
        obj.hide_render = mode == "NONE"
        if mode in ("R", "L"):
            target_bone = f"PH_{mode}_Hand"
            if target_bone not in armature_obj.data.bones:  # type: ignore[attr-defined]
                target_bone = f"SKEL_{mode}_Hand"
            if target_bone in armature_obj.data.bones:  # type: ignore[attr-defined]
                if obj.parent is armature_obj and obj.parent_type == "BONE":
                    obj.parent_bone = target_bone
            for c in getattr(obj, "constraints", ()):
                if c.name == "Backlot_Prop_R":
                    c.influence = 1.0 if mode == "R" else 0.0
                elif c.name == "Backlot_Prop_L":
                    c.influence = 1.0 if mode == "L" else 0.0
        updated += 1
    bpy.context.view_layer.update()
    return updated


def build_calibrated_control_rig(
    armature_obj: object,
    calibration_dict: Optional[Dict[str, object]] = None,
) -> Dict[str, object]:
    """Layer non-deforming `CTRL_*` IK/FK animator controls onto a calibrated `rage9_biped_v1` armature.

    - Leaves every existing `SKEL_*` / `PH_*` deform bone's rest matrix (`matrix_local`) 100% untouched.
    - Adds `CTRL_ROOT`, `CTRL_Pelvis`, IK/FK hands + elbow poles, IK/FK feet + knee poles + foot-roll pivots
      (`Heel` -> `Ball` -> `Ankle`), chest/head aim targets (`CTRL_Aim_Chest`, `CTRL_Aim_Head`),
      per-finger curl drivers (`CTRL_FingerCurl_{L,R}`, `CTRL_Finger_{L,R}_{0..4}`), and `PROP_PREVIEW_*`
      hand-socket toggles (`CTRL_Prop_{L,R}`).
    - Safe to call repeatedly (idempotently refreshes existing `CTRL_*` bones & `Backlot_CTRL_*` constraints).
    """
    if not HAS_BPY:
        raise RuntimeError("build_calibrated_control_rig() must be run inside Blender (bpy unavailable)")
    if armature_obj is None or getattr(armature_obj, "type", None) != "ARMATURE":
        raise ValueError("build_calibrated_control_rig() requires an ARMATURE object")

    if calibration_dict is None and armature_obj.get("backlot_calibration_json"):  # type: ignore[attr-defined]
        try:
            calibration_dict = json.loads(str(armature_obj["backlot_calibration_json"]))  # type: ignore[index]
        except Exception:
            calibration_dict = None
    elif calibration_dict is not None:
        armature_obj["backlot_calibration_json"] = json.dumps(calibration_dict)  # type: ignore[index]
        if "engine_profile" in calibration_dict:
            armature_obj["backlot_calibration_profile"] = str(calibration_dict["engine_profile"])  # type: ignore[index]

    arm_data = armature_obj.data  # type: ignore[attr-defined]
    bpy.context.view_layer.objects.active = armature_obj
    armature_obj.select_set(True)  # type: ignore[attr-defined]

    # Snapshot deform bone rest transforms before editing.
    deform_heads: Dict[str, Vec3] = {}
    deform_tails: Dict[str, Vec3] = {}
    for db in arm_data.bones:
        if db.name.startswith(CONTROL_BONE_PREFIX):
            continue
        deform_heads[db.name] = (float(db.head_local.x), float(db.head_local.y), float(db.head_local.z))
        deform_tails[db.name] = (float(db.tail_local.x), float(db.tail_local.y), float(db.tail_local.z))

    ctrl_specs = control_rig_spec_from_bones(
        deform_heads, deform_tails, calibration_dict=calibration_dict
    )

    # Remove any prior Backlot_CTRL_* constraints on deform bones before recreating cleanly.
    bpy.ops.object.mode_set(mode="OBJECT")
    for pbone in armature_obj.pose.bones:  # type: ignore[attr-defined]
        for con in list(pbone.constraints):
            if con.name.startswith("Backlot_CTRL_"):
                pbone.constraints.remove(con)

    # Create non-deforming CTRL_* bones in EDIT mode without modifying any deform bone.
    bpy.ops.object.mode_set(mode="EDIT")
    edit_bones = arm_data.edit_bones
    for eb in list(edit_bones):
        if eb.name.startswith(CONTROL_BONE_PREFIX):
            edit_bones.remove(eb)

    created_ctrl: Dict[str, object] = {}
    for spec in ctrl_specs:
        eb = edit_bones.new(spec.name)
        eb.head = Vector(spec.head)
        eb.tail = Vector(spec.tail)
        eb.use_deform = False
        if spec.roll_source_bone and spec.roll_source_bone in edit_bones:
            eb.roll = edit_bones[spec.roll_source_bone].roll
        if spec.parent is not None:
            if spec.parent in created_ctrl:
                eb.parent = created_ctrl[spec.parent]
            elif spec.parent in edit_bones:
                eb.parent = edit_bones[spec.parent]
            eb.use_connect = False
        eb["backlot_control_bone"] = True
        created_ctrl[spec.name] = eb

    # Precompute exact zero-drift IK pole angles while edit bones are available.
    ik_pole_angles: Dict[str, float] = {}
    for side in ("L", "R"):
        ua, fa, ha = f"SKEL_{side}_UpperArm", f"SKEL_{side}_Forearm", f"SKEL_{side}_Hand"
        pole_e = f"CTRL_Pole_Elbow_{side}"
        if ua in edit_bones and fa in edit_bones and ha in edit_bones and pole_e in edit_bones:
            ik_pole_angles[fa] = _compute_blender_ik_pole_angle(
                edit_bones[ua], edit_bones[ha].head, edit_bones[pole_e].head
            )
        th, ca, ft = f"SKEL_{side}_Thigh", f"SKEL_{side}_Calf", f"SKEL_{side}_Foot"
        pole_k = f"CTRL_Pole_Knee_{side}"
        if th in edit_bones and ca in edit_bones and ft in edit_bones and pole_k in edit_bones:
            ik_pole_angles[ca] = _compute_blender_ik_pole_angle(
                edit_bones[th], edit_bones[ft].head, edit_bones[pole_k].head
            )

    bpy.ops.object.mode_set(mode="OBJECT")

    # Organize into Bone Collections (Blender 4.0+ / 5.3) so Controls and Deform stay cleanly separated.
    if hasattr(arm_data, "collections"):
        deform_coll = arm_data.collections.get("Deform") or arm_data.collections.new("Deform")
        ctrl_coll = arm_data.collections.get("Controls") or arm_data.collections.new("Controls")
        for db in arm_data.bones:
            if db.name.startswith(CONTROL_BONE_PREFIX):
                ctrl_coll.assign(db)
                db["backlot_control_bone"] = True
            else:
                deform_coll.assign(db)

    pose_bones = armature_obj.pose.bones  # type: ignore[attr-defined]
    for spec in ctrl_specs:
        pb = pose_bones.get(spec.name)
        if pb is not None:
            pb.rotation_mode = "QUATERNION"
            pb["backlot_control_bone"] = True

    # Animator switch custom properties on CTRL_ROOT (defaults keep rest pose at 0.000 mm / 0.000 deg drift).
    ctrl_root = pose_bones.get("CTRL_ROOT")
    if ctrl_root is not None:
        ctrl_root["ik_fk_arm_l"] = 0.0
        ctrl_root["ik_fk_arm_r"] = 0.0
        ctrl_root["ik_fk_leg_l"] = 0.0
        ctrl_root["ik_fk_leg_r"] = 0.0
        ctrl_root["aim_chest_weight"] = 0.0
        ctrl_root["aim_head_weight"] = 0.0
        ctrl_root["prop_preview_socket"] = "R"
        ctrl_root["prop_preview_hand_r"] = 1.0
        ctrl_root["prop_preview_hand_l"] = 0.0
        for prop_k in (
            "ik_fk_arm_l",
            "ik_fk_arm_r",
            "ik_fk_leg_l",
            "ik_fk_leg_r",
            "aim_chest_weight",
            "aim_head_weight",
            "prop_preview_hand_r",
            "prop_preview_hand_l",
        ):
            try:
                ui = ctrl_root.id_properties_ui(prop_k)
                ui.update(min=0.0, max=1.0, soft_min=0.0, soft_max=1.0)
            except Exception:
                pass

    constraints_added = 0

    def _add_copy_transforms(deform_name: str, ctrl_name: str, con_name: str) -> object:
        nonlocal constraints_added
        pb = pose_bones[deform_name]
        con = pb.constraints.new("COPY_TRANSFORMS")
        con.name = con_name
        con.target = armature_obj
        con.subtarget = ctrl_name
        con.target_space = "WORLD"
        con.owner_space = "WORLD"
        constraints_added += 1
        return con

    def _add_copy_rot(
        deform_name: str,
        ctrl_name: str,
        con_name: str,
        space: str = "WORLD",
        mix_mode: str = "REPLACE",
    ) -> object:
        nonlocal constraints_added
        pb = pose_bones[deform_name]
        con = pb.constraints.new("COPY_ROTATION")
        con.name = con_name
        con.target = armature_obj
        con.subtarget = ctrl_name
        con.target_space = space
        con.owner_space = space
        con.mix_mode = mix_mode
        constraints_added += 1
        return con

    # Root & Pelvis constraints
    if "SKEL_ROOT" in pose_bones and "CTRL_ROOT" in pose_bones:
        _add_copy_transforms("SKEL_ROOT", "CTRL_ROOT", "Backlot_CTRL_Root")
    if "SKEL_Pelvis" in pose_bones and "CTRL_Pelvis" in pose_bones:
        _add_copy_transforms("SKEL_Pelvis", "CTRL_Pelvis", "Backlot_CTRL_Pelvis")

    # Chest & Head Aim Targets (DAMPED_TRACK driven by aim_*_weight, 0.0 at rest)
    if "SKEL_Spine3" in pose_bones and "CTRL_Aim_Chest" in pose_bones:
        con = pose_bones["SKEL_Spine3"].constraints.new("DAMPED_TRACK")
        con.name = "Backlot_CTRL_Aim_Chest"
        con.target = armature_obj
        con.subtarget = "CTRL_Aim_Chest"
        con.track_axis = "TRACK_NEGATIVE_Y"
        con.influence = 0.0
        _add_prop_driver(con, "influence", armature_obj, "CTRL_ROOT", "aim_chest_weight", "max(0.0, min(1.0, var))")
        constraints_added += 1

    if "SKEL_Head" in pose_bones and "CTRL_Aim_Head" in pose_bones:
        con = pose_bones["SKEL_Head"].constraints.new("DAMPED_TRACK")
        con.name = "Backlot_CTRL_Aim_Head"
        con.target = armature_obj
        con.subtarget = "CTRL_Aim_Head"
        con.track_axis = "TRACK_NEGATIVE_Y"
        con.influence = 0.0
        _add_prop_driver(con, "influence", armature_obj, "CTRL_ROOT", "aim_head_weight", "max(0.0, min(1.0, var))")
        constraints_added += 1

    # Left & Right IK/FK Arms
    for side in ("L", "R"):
        sw_prop = f"ik_fk_arm_{side.lower()}"
        ua, fa, ha = f"SKEL_{side}_UpperArm", f"SKEL_{side}_Forearm", f"SKEL_{side}_Hand"
        if ua in pose_bones and fa in pose_bones and ha in pose_bones:
            # FK copy-rotations (influence = 1 - ik_fk)
            for deform_b, fk_b in (
                (ua, f"CTRL_FK_UpperArm_{side}"),
                (fa, f"CTRL_FK_Forearm_{side}"),
                (ha, f"CTRL_FK_Hand_{side}"),
            ):
                if fk_b in pose_bones:
                    c_fk = _add_copy_rot(deform_b, fk_b, f"Backlot_CTRL_FK_{deform_b}")
                    _add_prop_driver(c_fk, "influence", armature_obj, "CTRL_ROOT", sw_prop, "1.0 - max(0.0, min(1.0, var))")

            # IK constraint on Forearm (chain_count=2) + hand orientation copy
            if f"CTRL_IK_Hand_{side}" in pose_bones:
                ik_con = pose_bones[fa].constraints.new("IK")
                ik_con.name = f"Backlot_CTRL_IK_Arm_{side}"
                ik_con.target = armature_obj
                ik_con.subtarget = f"CTRL_IK_Hand_{side}"
                if f"CTRL_Pole_Elbow_{side}" in pose_bones:
                    ik_con.pole_target = armature_obj
                    ik_con.pole_subtarget = f"CTRL_Pole_Elbow_{side}"
                    ik_con.pole_angle = ik_pole_angles.get(fa, 0.0)
                ik_con.chain_count = 2
                ik_con.influence = 0.0
                _add_prop_driver(ik_con, "influence", armature_obj, "CTRL_ROOT", sw_prop, "max(0.0, min(1.0, var))")
                constraints_added += 1

                c_ik_rot = _add_copy_rot(ha, f"CTRL_IK_Hand_{side}", f"Backlot_CTRL_IK_Rot_{ha}")
                c_ik_rot.influence = 0.0
                _add_prop_driver(c_ik_rot, "influence", armature_obj, "CTRL_ROOT", sw_prop, "max(0.0, min(1.0, var))")

        # Finger curl drivers
        fc_name = f"CTRL_FingerCurl_{side}"
        if fc_name in pose_bones:
            fc_pb = pose_bones[fc_name]
            fc_pb["curl_all"] = 0.0
            for dname in _FINGER_GROUP_NAMES:
                fc_pb[f"curl_{dname}"] = 0.0
            for prop_k in ("curl_all",) + tuple(f"curl_{d}" for d in _FINGER_GROUP_NAMES):
                try:
                    ui = fc_pb.id_properties_ui(prop_k)
                    ui.update(min=-0.5, max=1.5, soft_min=0.0, soft_max=1.0)
                except Exception:
                    pass

            for d_idx, dname in enumerate(_FINGER_GROUP_NAMES):
                f_ctrl_name = f"CTRL_Finger_{side}_{d_idx}"
                if f_ctrl_name not in pose_bones:
                    continue
                f_ctrl = pose_bones[f_ctrl_name]
                f_ctrl.rotation_mode = "XYZ"
                # Drive CTRL_Finger_{side}_{d_idx}.rotation_euler[0] from curl_all + curl_{dname} (up to 75 deg)
                fcurve = f_ctrl.driver_add("rotation_euler", 0)
                drv = fcurve.driver
                drv.type = "SCRIPTED"
                drv.expression = "max(-0.4, min(1.35, (c_all + c_digit) * 1.309))"
                v1 = drv.variables.new()
                v1.name = "c_all"
                v1.type = "SINGLE_PROP"
                v1.targets[0].id_type = "OBJECT"
                v1.targets[0].id = armature_obj
                v1.targets[0].data_path = f'pose.bones["{fc_name}"]["curl_all"]'
                v2 = drv.variables.new()
                v2.name = "c_digit"
                v2.type = "SINGLE_PROP"
                v2.targets[0].id_type = "OBJECT"
                v2.targets[0].id = armature_obj
                v2.targets[0].data_path = f'pose.bones["{fc_name}"]["curl_{dname}"]'

                # Copy local curl onto every phalanx of this finger (SKEL_{L,R}_Finger{d_idx}*)
                for pb_name in sorted(pose_bones.keys()):
                    if pb_name.startswith(f"SKEL_{side}_Finger{d_idx}"):
                        _add_copy_rot(
                            pb_name,
                            f_ctrl_name,
                            f"Backlot_CTRL_Curl_{pb_name}",
                            space="LOCAL",
                            mix_mode="AFTER",
                        )

    # Left & Right IK/FK Legs + Foot-Roll
    for side in ("L", "R"):
        sw_prop = f"ik_fk_leg_{side.lower()}"
        th, ca, ft = f"SKEL_{side}_Thigh", f"SKEL_{side}_Calf", f"SKEL_{side}_Foot"
        if th in pose_bones and ca in pose_bones and ft in pose_bones:
            for deform_b, fk_b in (
                (th, f"CTRL_FK_Thigh_{side}"),
                (ca, f"CTRL_FK_Calf_{side}"),
                (ft, f"CTRL_FK_Foot_{side}"),
            ):
                if fk_b in pose_bones:
                    c_fk = _add_copy_rot(deform_b, fk_b, f"Backlot_CTRL_FK_{deform_b}")
                    _add_prop_driver(c_fk, "influence", armature_obj, "CTRL_ROOT", sw_prop, "1.0 - max(0.0, min(1.0, var))")

            ankle_ctrl = f"CTRL_FootRoll_Ankle_{side}"
            if ankle_ctrl in pose_bones:
                ik_con = pose_bones[ca].constraints.new("IK")
                ik_con.name = f"Backlot_CTRL_IK_Leg_{side}"
                ik_con.target = armature_obj
                ik_con.subtarget = ankle_ctrl
                if f"CTRL_Pole_Knee_{side}" in pose_bones:
                    ik_con.pole_target = armature_obj
                    ik_con.pole_subtarget = f"CTRL_Pole_Knee_{side}"
                    ik_con.pole_angle = ik_pole_angles.get(ca, 0.0)
                ik_con.chain_count = 2
                ik_con.influence = 0.0
                _add_prop_driver(ik_con, "influence", armature_obj, "CTRL_ROOT", sw_prop, "max(0.0, min(1.0, var))")
                constraints_added += 1

                c_ik_rot = _add_copy_rot(ft, ankle_ctrl, f"Backlot_CTRL_IK_Rot_{ft}")
                c_ik_rot.influence = 0.0
                _add_prop_driver(c_ik_rot, "influence", armature_obj, "CTRL_ROOT", sw_prop, "max(0.0, min(1.0, var))")

    # Wire PROP_PREVIEW_* socket toggle constraints if any preview mesh is attached
    prop_preview_wired = 0
    for obj in bpy.data.objects:
        if obj.name.startswith("PROP_PREVIEW_") and obj.parent is armature_obj:
            for con in list(obj.constraints):
                if con.name in ("Backlot_Prop_R", "Backlot_Prop_L"):
                    obj.constraints.remove(con)
            for side_c, bone_c, prop_k in (
                ("R", "CTRL_Prop_R", "prop_preview_hand_r"),
                ("L", "CTRL_Prop_L", "prop_preview_hand_l"),
            ):
                if bone_c in pose_bones:
                    con = obj.constraints.new("CHILD_OF")
                    con.name = f"Backlot_Prop_{side_c}"
                    con.target = armature_obj
                    con.subtarget = bone_c
                    con.influence = 1.0 if side_c == "R" else 0.0
                    _add_prop_driver(con, "influence", armature_obj, "CTRL_ROOT", prop_k, "max(0.0, min(1.0, var))")
            prop_preview_wired += 1

    armature_obj["backlot_control_rig"] = True  # type: ignore[index]
    armature_obj["backlot_prop_preview_socket"] = "R"  # type: ignore[index]
    bpy.context.view_layer.update()

    return {
        "armature": armature_obj.name,  # type: ignore[attr-defined]
        "deform_bone_count": len(deform_heads),
        "control_bone_count": len(ctrl_specs),
        "constraints_added": constraints_added,
        "prop_preview_wired": prop_preview_wired,
        "control_bones": [s.name for s in ctrl_specs],
    }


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
    parser.add_argument(
        "--with-control-rig",
        action="store_true",
        help="Layer non-deforming CTRL_* IK/FK animator controls onto the generated armature",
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
    calib = None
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

    if args.with_control_rig:
        ctrl_summary = build_calibrated_control_rig(arm_obj, calibration_dict=calib)
        print(
            f"[create_starter_rig] layered control rig ({ctrl_summary['control_bone_count']} CTRL_* bones, "
            f"{ctrl_summary['constraints_added']} constraints, {ctrl_summary['deform_bone_count']} deform bones untouched)"
        )

    if args.out is not None:
        out_path = args.out.resolve()
        out_path.parent.mkdir(parents=True, exist_ok=True)
        bpy.ops.wm.save_as_mainfile(filepath=str(out_path))
        print(f"[create_starter_rig] saved {out_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
