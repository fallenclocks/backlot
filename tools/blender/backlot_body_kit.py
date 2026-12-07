#!/usr/bin/env python3
"""
Backlot 1-Click Tier 1 Body Kit (Pure-Python Library/CLI + Blender 4.x / 5.3 Add-on).

Provides an end-to-end Tier 1 anatomical body authoring toolkit matching Backlot's exact
conventions (`z_up_rh`, `-Y` forward, `+Z` up, `+X` character left, `1.0 m` metric scale, `30 fps`):

1. Canonical Tier 1 Helper Bone Specification (`TIER1_HELPER_BONE_SPEC`) extending the 22-bone
   `rage9_biped_v1` skeleton with standardized facial/oral, torso soft-tissue, pelvic corridor
   ring + internal depth canal, and 3-segment flexible probe chain bones + semantic `@role:*` tags.
2. 1-Click Geodesic / Capsule-Falloff Weight Transfer & RAGE 4-Bone Skinning Normalizer using
   smooth C2 Wendland falloff (`sum(w) == 1.0`, `len(influences) <= 4`, zero unweighted verts).
3. 1-Click Stylized Anatomical Mannequin Builder with real recessed oral & pelvic corridors and
   optional 3-segment probe geometry for visual deformation verification in Blender.
4. 1-Click `.bsdf` v1 Binary Local SDF Baker bit-exact with `crates/backlot-stage/src/local_sdf.rs`
   (32-byte LE header + quantized `i8` voxels + 8-byte LE FNV-1a-64 checksum trailer).
5. 1-Click Body Pack Exporter emitting a complete, lint-clean `body_profile.toml` (including
   `[match]`, `[metrics_mm]`, `[weight_morph]`, `[aux_bones]`, `[sockets.*]`, `[[spring_bones]]`,
   `[sdf_overrides]`, `[garment_refit]`, and `[body_swap]`) alongside `sdfs/head_oral.bsdf` and
   `sdfs/pelvis_corridor.bsdf`.

Usage (Pure-Python CLI, no Blender required):
    python tools/blender/backlot_body_kit.py --build-test-pack /tmp/t1_pack

Usage (Headless Blender 5.3):
    "C:\\Program Files\\Blender Foundation\\Blender 5.3\\blender.exe" --background ^
        --python tools/blender/backlot_body_kit.py -- --build-test-pack /tmp/t1_pack --save-blend /tmp/t1_pack/tier1_mannequin.blend
"""

from __future__ import annotations

import argparse
import dataclasses
import json
import math
import re
import struct
import sys
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable, Dict, Iterable, List, Optional, Sequence, Tuple

try:
    import bpy  # type: ignore
    import bmesh  # type: ignore
    from mathutils import Matrix, Vector  # type: ignore
    from mathutils.bvhtree import BVHTree  # type: ignore
except ImportError:
    bpy = None  # type: ignore
    bmesh = None  # type: ignore
    Matrix = None  # type: ignore
    Vector = None  # type: ignore
    BVHTree = None  # type: ignore

HAS_BPY = bpy is not None

bl_info = {
    "name": "Backlot Tier 1 Body Kit",
    "author": "Backlot Framework",
    "version": (1, 0, 0),
    "blender": (4, 0, 0),
    "location": "View3D > Sidebar > Backlot Body Kit",
    "description": "1-click Tier 1 helper rig, anatomical mannequin, 4-bone geodesic weight transfer, .bsdf SDF baker, and body_profile.toml pack exporter",
    "category": "Rigging",
}

Vec3 = Tuple[float, float, float]

# ---------------------------------------------------------------------------
# Binary `.bsdf` v1 Constants (exact match with crates/backlot-stage/src/local_sdf.rs)
# ---------------------------------------------------------------------------
BSDF_MAGIC = b"BSDF"
BSDF_VERSION = 1
BSDF_HEADER_STRUCT = struct.Struct("<4sHH3BBHHf3f")
BSDF_HEADER_BYTES = 32
BSDF_TRAILER_BYTES = 8
BSDF_MIN_DIM = 4
BSDF_MAX_DIM = 32
BSDF_MIN_VOXEL_SIZE_MM = 0.25
BSDF_MAX_VOXEL_SIZE_MM = 50.0

FNV1A_OFFSET_BASIS = 0xCBF29CE484222325
FNV1A_PRIME = 0x00000100000001B3
FNV1A_MASK = 0xFFFFFFFFFFFFFFFF

assert BSDF_HEADER_STRUCT.size == BSDF_HEADER_BYTES

# ---------------------------------------------------------------------------
# Binary `.bmesh` v1 & Semantic Morph Constants (matches crates/backlot-stage/src/body_mesh.rs)
# ---------------------------------------------------------------------------
BMESH_MAGIC = b"BMES"
BMESH_VERSION = 1
BMESH_HEADER_STRUCT = struct.Struct("<4sHHIIHHHH")  # 24 bytes
BMESH_HEADER_BYTES = 24
BMESH_BONE_STRUCT = struct.Struct("<HH16f")  # 68 bytes
BMESH_BONE_ENTRY_BYTES = 68
BMESH_VERTEX_STRUCT = struct.Struct("<3f3f2f4H4fIB3s")  # 64 bytes
BMESH_VERTEX_BYTES = 64
BMESH_INDEX_STRUCT = struct.Struct("<I")
BMESH_MORPH_HEADER_STRUCT = struct.Struct("<HI")  # name_len: u16, delta_count: u32
BMESH_MORPH_DELTA_STRUCT = struct.Struct("<I3f3f")  # 28 bytes
BMESH_MORPH_DELTA_BYTES = 28
BMESH_TRAILER_BYTES = 8
MAX_MORPH_NAME_BYTES = 128

assert BMESH_HEADER_STRUCT.size == BMESH_HEADER_BYTES
assert BMESH_BONE_STRUCT.size == BMESH_BONE_ENTRY_BYTES
assert BMESH_VERTEX_STRUCT.size == BMESH_VERTEX_BYTES
assert BMESH_MORPH_DELTA_STRUCT.size == BMESH_MORPH_DELTA_BYTES

DEFORM_REGION_HEAD_FACE = 1 << 0
DEFORM_REGION_TORSO_CHEST = 1 << 1
DEFORM_REGION_BELLY = 1 << 2
DEFORM_REGION_PELVIS_LOWER = 1 << 3
DEFORM_REGION_LIMB = 1 << 4
DEFORM_REGION_ALL = 0xFFFFFFFF

MAT_SKIN = 0
MAT_ORAL_LIP = 1
MAT_ORAL_MUCOSA = 2
MAT_VAGINAL_RIM = 3
MAT_VAGINAL_CANAL = 4
MAT_ANAL_RIM = 5
MAT_ANAL_CANAL = 6
MAT_LIMBS = 7
BMESH_MATERIAL_COUNT = 8

MORPH_CHANNELS: Tuple[str, ...] = (
    "oral_open_jaw",
    "oral_dilate",
    "oral_lip_seal_o",
    "oral_drag_in",
    "oral_evert_out",
    "cheek_bulge_l",
    "cheek_bulge_r",
    "vaginal_dilate",
    "vaginal_labia_spread",
    "vaginal_drag_in",
    "vaginal_evert_out",
    "belly_bulge",
    "anal_dilate",
    "anal_drag_in",
    "anal_evert_out",
)

# ---------------------------------------------------------------------------
# Rectovaginal Septum Clearance (docs/src/content/docs/animators/custom-body-and-morph-contract.md section 4)
# ---------------------------------------------------------------------------
# The septum is the tissue wall between the vaginal and anal canals. Its clearance is the
# smallest vertex-to-vertex distance between the two canal surfaces of the unposed mesh,
# measured with every morph at 0.0 (rest) and again with every morph in
# `SEPTUM_DILATION_MORPHS` at 1.0 (see `measure_septum_clearance_mm`).
#
# Provenance: the two minimums below are authored constants, NOT derived values. They arrived
# with the custom-body pipeline without a recorded derivation and do not depend on body size,
# canal radii, probe radii or `.bsdf` voxel size. They are the single source of truth for the
# studio builder, this kit's tests and the contract doc; change them here and nowhere else.
SEPTUM_MIN_REST_MM = 20.0
SEPTUM_MIN_DILATED_MM = 10.0
SEPTUM_DILATION_MORPHS: Tuple[str, ...] = ("vaginal_dilate", "vaginal_labia_spread", "anal_dilate")

# ---------------------------------------------------------------------------
# Canonical `rage9_biped_v1` 22-Bone Core Skeleton (matches create_starter_rig.py & bones.rs)
# ---------------------------------------------------------------------------
RAGE9_BIPED_V1_BONE_IDS: Dict[str, int] = {
    "SKEL_ROOT": 0,
    "SKEL_Pelvis": 11816,
    "SKEL_Spine0": 23553,
    "SKEL_Spine1": 24816,
    "SKEL_Spine2": 24817,
    "SKEL_Spine3": 24818,
    "SKEL_Neck_1": 39317,
    "SKEL_Head": 31086,
    "SKEL_L_Clavicle": 64729,
    "SKEL_L_UpperArm": 45509,
    "SKEL_L_Forearm": 61163,
    "SKEL_L_Hand": 18905,
    "SKEL_R_Clavicle": 10706,
    "SKEL_R_UpperArm": 40269,
    "SKEL_R_Forearm": 28252,
    "SKEL_R_Hand": 57005,
    "SKEL_L_Thigh": 58271,
    "SKEL_L_Calf": 63931,
    "SKEL_L_Foot": 14201,
    "SKEL_R_Thigh": 51826,
    "SKEL_R_Calf": 36864,
    "SKEL_R_Foot": 52301,
}

_CANONICAL_BIPED_ID_SET = frozenset(RAGE9_BIPED_V1_BONE_IDS.values())

RAGE9_BIPED_V1_EXTENDED_BONE_IDS: Dict[str, int] = {
    **RAGE9_BIPED_V1_BONE_IDS,
    "PH_L_Hand": 60309,
    "PH_R_Hand": 28422,
    "SKEL_L_Finger00": 26610,
    "SKEL_L_Finger01": 4089,
    "SKEL_L_Finger02": 4090,
    "SKEL_L_Finger10": 26611,
    "SKEL_L_Finger11": 4169,
    "SKEL_L_Finger12": 4170,
    "SKEL_L_Finger13": 4171,
    "SKEL_L_Finger20": 26612,
    "SKEL_L_Finger21": 4185,
    "SKEL_L_Finger22": 4186,
    "SKEL_L_Finger23": 4187,
    "SKEL_L_Finger30": 26613,
    "SKEL_L_Finger31": 4137,
    "SKEL_L_Finger32": 4138,
    "SKEL_L_Finger33": 4139,
    "SKEL_L_Finger40": 26614,
    "SKEL_L_Finger41": 4153,
    "SKEL_L_Finger42": 4154,
    "SKEL_L_Finger43": 4155,
    "SKEL_R_Finger00": 58866,
    "SKEL_R_Finger01": 64016,
    "SKEL_R_Finger02": 64017,
    "SKEL_R_Finger10": 58867,
    "SKEL_R_Finger11": 64096,
    "SKEL_R_Finger12": 64097,
    "SKEL_R_Finger13": 64098,
    "SKEL_R_Finger20": 58868,
    "SKEL_R_Finger21": 64112,
    "SKEL_R_Finger22": 64113,
    "SKEL_R_Finger23": 64114,
    "SKEL_R_Finger30": 58869,
    "SKEL_R_Finger31": 64064,
    "SKEL_R_Finger32": 64065,
    "SKEL_R_Finger33": 64066,
    "SKEL_R_Finger40": 58870,
    "SKEL_R_Finger41": 64080,
    "SKEL_R_Finger42": 64081,
    "SKEL_R_Finger43": 64082,
}

_CANONICAL_EXTENDED_ID_SET = frozenset(RAGE9_BIPED_V1_EXTENDED_BONE_IDS.values())


def resolve_bmesh_bone_id(bone_name: str, used_ids: Optional[Set[int]] = None) -> int:
    """Resolve a bone name to its canonical u16 ID, matching `crates/backlot-bridge/src/bones.rs::resolve_bone_id`."""
    canonical = RAGE9_BIPED_V1_EXTENDED_BONE_IDS.get(bone_name)
    if canonical is not None:
        if used_ids is not None:
            used_ids.add(canonical)
        return canonical

    h = FNV1A_OFFSET_BASIS
    for byte in bone_name.encode("utf-8"):
        h ^= byte
        h = (h * FNV1A_PRIME) & FNV1A_MASK
    cand = ((h >> 48) ^ (h >> 32) ^ (h >> 16) ^ h) & 0xFFFF
    blocked = _CANONICAL_EXTENDED_ID_SET | (used_ids if used_ids is not None else set())
    for _ in range(0x10000):
        if cand != 0 and cand not in blocked:
            if used_ids is not None:
                used_ids.add(cand)
            return cand
        cand = (cand + 1) & 0xFFFF
    raise ValueError(f"exhausted u16 bone_id space resolving `{bone_name}`")


def deform_region_mask_for_bone(bone_name: str) -> int:
    """Map a bone name to the `DEFORM_REGION_*` bitmask matching `crates/backlot-stage/src/deform_field.rs`."""
    low = bone_name.strip().lower()
    if low in ("skel_head", "skel_neck_1") or low.startswith("facial_"):
        return DEFORM_REGION_HEAD_FACE
    if (
        low in ("skel_spine1", "skel_spine2", "skel_spine3", "skel_l_clavicle", "skel_r_clavicle")
        or "chest" in low
        or "breast" in low
    ):
        return DEFORM_REGION_TORSO_CHEST
    if low == "skel_spine0" or "belly" in low:
        return DEFORM_REGION_BELLY
    if (
        low == "skel_pelvis"
        or "pelvis" in low
        or "labia" in low
        or "sphincter" in low
        or "perineum" in low
        or "glute" in low
        or "butt" in low
        or "probe" in low
    ):
        return DEFORM_REGION_PELVIS_LOWER
    if (
        "_upperarm" in low
        or "_forearm" in low
        or "_hand" in low
        or "_finger" in low
        or "_thigh" in low
        or "_calf" in low
        or "_foot" in low
        or low.startswith("ph_")
    ):
        return DEFORM_REGION_LIMB
    return DEFORM_REGION_TORSO_CHEST | DEFORM_REGION_PELVIS_LOWER

# (bone_name, parent_name, head_xyz, tail_xyz, use_connect)
RAGE9_BIPED_V1_SPEC: Tuple[
    Tuple[str, Optional[str], Vec3, Vec3, bool],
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


# ---------------------------------------------------------------------------
# Canonical Tier 1 Helper Bone Specification (`TIER1_HELPER_BONE_SPEC`)
# ---------------------------------------------------------------------------
@dataclass(frozen=True)
class HelperBoneSpec:
    """Declarative specification for one Tier 1 soft-tissue, facial, corridor, or probe bone."""

    name: str
    parent: str
    head: Vec3
    tail: Vec3
    use_connect: bool
    role: str
    region: str  # "facial_oral", "torso_soft", "pelvis_soft", "pelvis_corridor", "probe_chain"
    radius_m: float
    falloff_m: float
    strength: float = 1.0
    side: Optional[str] = None  # "l", "r", or None
    probe_only: bool = False


TIER1_HELPER_BONE_SPEC: Tuple[HelperBoneSpec, ...] = (
    # --- Facial / Oral soft-tissue & corridor ring (parented to SKEL_Head / SKEL_Neck_1) ---
    HelperBoneSpec(
        name="FACIAL_jaw",
        parent="SKEL_Head",
        head=(0.0, -0.032, 1.648),
        tail=(0.0, -0.095, 1.615),
        use_connect=False,
        role="@role:face.jaw",
        region="facial_oral",
        radius_m=0.022,
        falloff_m=0.058,
        strength=1.35,
    ),
    HelperBoneSpec(
        name="FACIAL_lipUpper",
        parent="SKEL_Head",
        head=(0.0, -0.098, 1.670),
        tail=(0.0, -0.118, 1.668),
        use_connect=False,
        role="@role:face.lip_upper",
        region="facial_oral",
        radius_m=0.010,
        falloff_m=0.034,
        strength=1.65,
    ),
    HelperBoneSpec(
        name="FACIAL_lipLower",
        parent="SKEL_Head",
        head=(0.0, -0.096, 1.644),
        tail=(0.0, -0.116, 1.642),
        use_connect=False,
        role="@role:face.lip_lower",
        region="facial_oral",
        radius_m=0.010,
        falloff_m=0.034,
        strength=1.65,
    ),
    HelperBoneSpec(
        name="FACIAL_lipCornerL",
        parent="SKEL_Head",
        head=(0.025, -0.092, 1.657),
        tail=(0.035, -0.104, 1.657),
        use_connect=False,
        role="@role:face.lip_corner_l",
        region="facial_oral",
        radius_m=0.009,
        falloff_m=0.030,
        strength=1.55,
        side="l",
    ),
    HelperBoneSpec(
        name="FACIAL_lipCornerR",
        parent="SKEL_Head",
        head=(-0.025, -0.092, 1.657),
        tail=(-0.035, -0.104, 1.657),
        use_connect=False,
        role="@role:face.lip_corner_r",
        region="facial_oral",
        radius_m=0.009,
        falloff_m=0.030,
        strength=1.55,
        side="r",
    ),
    HelperBoneSpec(
        name="FACIAL_cheekL",
        parent="SKEL_Head",
        head=(0.048, -0.064, 1.665),
        tail=(0.072, -0.080, 1.662),
        use_connect=False,
        role="@role:face.cheek_l",
        region="facial_oral",
        radius_m=0.018,
        falloff_m=0.052,
        strength=1.40,
        side="l",
    ),
    HelperBoneSpec(
        name="FACIAL_cheekR",
        parent="SKEL_Head",
        head=(-0.048, -0.064, 1.665),
        tail=(-0.072, -0.080, 1.662),
        use_connect=False,
        role="@role:face.cheek_r",
        region="facial_oral",
        radius_m=0.018,
        falloff_m=0.052,
        strength=1.40,
        side="r",
    ),
    HelperBoneSpec(
        name="FACIAL_throatBulge",
        parent="SKEL_Neck_1",
        head=(0.0, -0.042, 1.568),
        tail=(0.0, -0.068, 1.564),
        use_connect=False,
        role="@role:face.throat",
        region="facial_oral",
        radius_m=0.016,
        falloff_m=0.046,
        strength=1.40,
    ),
    # --- Torso soft-tissue (parented to SKEL_Spine3 / SKEL_Spine1) ---
    HelperBoneSpec(
        name="AUX_chest_L",
        parent="SKEL_Spine3",
        head=(0.082, -0.068, 1.385),
        tail=(0.092, -0.155, 1.372),
        use_connect=False,
        role="@role:aux.chest_l",
        region="torso_soft",
        radius_m=0.042,
        falloff_m=0.115,
        strength=1.60,
        side="l",
    ),
    HelperBoneSpec(
        name="AUX_chest_R",
        parent="SKEL_Spine3",
        head=(-0.082, -0.068, 1.385),
        tail=(-0.092, -0.155, 1.372),
        use_connect=False,
        role="@role:aux.chest_r",
        region="torso_soft",
        radius_m=0.042,
        falloff_m=0.115,
        strength=1.60,
        side="r",
    ),
    HelperBoneSpec(
        name="AUX_belly_upper",
        parent="SKEL_Spine1",
        head=(0.0, -0.055, 1.245),
        tail=(0.0, -0.132, 1.240),
        use_connect=False,
        role="@role:aux.belly",
        region="torso_soft",
        radius_m=0.036,
        falloff_m=0.105,
        strength=1.35,
    ),
    HelperBoneSpec(
        name="AUX_belly_lower",
        parent="SKEL_Spine1",
        head=(0.0, -0.055, 1.135),
        tail=(0.0, -0.128, 1.125),
        use_connect=False,
        role="@role:aux.belly",
        region="torso_soft",
        radius_m=0.036,
        falloff_m=0.100,
        strength=1.35,
    ),
    # --- Pelvis / Glute soft-tissue (parented to SKEL_Pelvis) ---
    HelperBoneSpec(
        name="AUX_glute_L",
        parent="SKEL_Pelvis",
        head=(0.078, 0.042, 0.945),
        tail=(0.088, 0.140, 0.935),
        use_connect=False,
        role="@role:aux.glute_l",
        region="pelvis_soft",
        radius_m=0.045,
        falloff_m=0.120,
        strength=1.60,
        side="l",
    ),
    HelperBoneSpec(
        name="AUX_glute_R",
        parent="SKEL_Pelvis",
        head=(-0.078, 0.042, 0.945),
        tail=(-0.088, 0.140, 0.935),
        use_connect=False,
        role="@role:aux.glute_r",
        region="pelvis_soft",
        radius_m=0.045,
        falloff_m=0.120,
        strength=1.60,
        side="r",
    ),
    HelperBoneSpec(
        name="AUX_pelvis_anterior",
        parent="SKEL_Pelvis",
        head=(0.0, -0.058, 0.992),
        tail=(0.0, -0.122, 0.980),
        use_connect=False,
        role="@role:aux.pelvis_anterior",
        region="pelvis_soft",
        radius_m=0.028,
        falloff_m=0.075,
        strength=1.30,
    ),
    # --- Receiving pelvic corridor ring & internal depth canal bones ---
    HelperBoneSpec(
        name="AUX_pelvis_orifice_upper",
        parent="SKEL_Pelvis",
        head=(0.0, -0.078, 0.938),
        tail=(0.0, -0.098, 0.946),
        use_connect=False,
        role="@role:aux.pelvis_orifice_upper",
        region="pelvis_corridor",
        radius_m=0.012,
        falloff_m=0.040,
        strength=1.70,
    ),
    HelperBoneSpec(
        name="AUX_pelvis_orifice_lower",
        parent="SKEL_Pelvis",
        head=(0.0, -0.046, 0.896),
        tail=(0.0, -0.056, 0.878),
        use_connect=False,
        role="@role:aux.pelvis_orifice_lower",
        region="pelvis_corridor",
        radius_m=0.012,
        falloff_m=0.040,
        strength=1.70,
    ),
    HelperBoneSpec(
        name="AUX_pelvis_orifice_L",
        parent="SKEL_Pelvis",
        head=(0.024, -0.064, 0.916),
        tail=(0.042, -0.072, 0.916),
        use_connect=False,
        role="@role:aux.pelvis_orifice_l",
        region="pelvis_corridor",
        radius_m=0.011,
        falloff_m=0.036,
        strength=1.65,
        side="l",
    ),
    HelperBoneSpec(
        name="AUX_pelvis_orifice_R",
        parent="SKEL_Pelvis",
        head=(-0.024, -0.064, 0.916),
        tail=(-0.042, -0.072, 0.916),
        use_connect=False,
        role="@role:aux.pelvis_orifice_r",
        region="pelvis_corridor",
        radius_m=0.011,
        falloff_m=0.036,
        strength=1.65,
        side="r",
    ),
    HelperBoneSpec(
        name="AUX_pelvis_canal_01",
        parent="SKEL_Pelvis",
        head=(0.0, -0.052, 0.936),
        tail=(0.0, -0.022, 0.970),
        use_connect=False,
        role="@role:aux.pelvis_canal_01",
        region="pelvis_corridor",
        radius_m=0.020,
        falloff_m=0.055,
        strength=1.90,
    ),
    HelperBoneSpec(
        name="AUX_pelvis_canal_02",
        parent="AUX_pelvis_canal_01",
        head=(0.0, -0.022, 0.970),
        tail=(0.0, 0.010, 1.006),
        use_connect=True,
        role="@role:aux.pelvis_canal_02",
        region="pelvis_corridor",
        radius_m=0.020,
        falloff_m=0.055,
        strength=1.90,
    ),
    # --- Multi-bone flexible probe chain (3 segments matching ChainProbeGeometry / AUX_ROLE_GENITAL_CHAIN) ---
    HelperBoneSpec(
        name="AUX_genital_01",
        parent="SKEL_Pelvis",
        head=(0.0, -0.105, 0.948),
        tail=(0.0, -0.153, 0.954),
        use_connect=False,
        role="@role:aux.genital_chain",
        region="probe_chain",
        radius_m=0.022,
        falloff_m=0.052,
        strength=2.20,
        probe_only=True,
    ),
    HelperBoneSpec(
        name="AUX_genital_02",
        parent="AUX_genital_01",
        head=(0.0, -0.153, 0.954),
        tail=(0.0, -0.200, 0.960),
        use_connect=True,
        role="@role:aux.genital_chain",
        region="probe_chain",
        radius_m=0.020,
        falloff_m=0.048,
        strength=2.40,
        probe_only=True,
    ),
    HelperBoneSpec(
        name="AUX_genital_03",
        parent="AUX_genital_02",
        head=(0.0, -0.200, 0.960),
        tail=(0.0, -0.246, 0.966),
        use_connect=True,
        role="@role:aux.genital_chain",
        region="probe_chain",
        radius_m=0.018,
        falloff_m=0.045,
        strength=2.50,
        probe_only=True,
    ),
)

TIER1_HELPER_BONE_MAP: Dict[str, HelperBoneSpec] = {b.name: b for b in TIER1_HELPER_BONE_SPEC}

# Standardized V2.1 universal orifice / spreader pelvic ring & labia / perineum bones
# matching `crates/backlot-stage/src/body_profile.rs` Stage 0 `@role:aux.*` tokens.
ORIFICE_HELPER_BONE_SPEC: Tuple[HelperBoneSpec, ...] = (
    HelperBoneSpec(
        name="AUX_PELVIS_RING_TOP",
        parent="SKEL_Pelvis",
        head=(0.0, -0.068, 0.940),
        tail=(0.0, -0.095, 0.948),
        use_connect=False,
        role="@role:aux.pelvis_ring_top",
        region="pelvis_orifice",
        radius_m=0.016,
        falloff_m=0.036,
        strength=1.55,
    ),
    HelperBoneSpec(
        name="AUX_PELVIS_RING_BOT",
        parent="SKEL_Pelvis",
        head=(0.0, -0.068, 0.892),
        tail=(0.0, -0.095, 0.884),
        use_connect=False,
        role="@role:aux.pelvis_ring_bot",
        region="pelvis_orifice",
        radius_m=0.016,
        falloff_m=0.036,
        strength=1.55,
    ),
    HelperBoneSpec(
        name="AUX_PELVIS_RING_L",
        parent="SKEL_Pelvis",
        head=(0.024, -0.070, 0.916),
        tail=(0.048, -0.094, 0.916),
        use_connect=False,
        role="@role:aux.pelvis_ring_l",
        region="pelvis_orifice",
        radius_m=0.016,
        falloff_m=0.036,
        strength=1.55,
        side="l",
    ),
    HelperBoneSpec(
        name="AUX_PELVIS_RING_R",
        parent="SKEL_Pelvis",
        head=(-0.024, -0.070, 0.916),
        tail=(-0.048, -0.094, 0.916),
        use_connect=False,
        role="@role:aux.pelvis_ring_r",
        region="pelvis_orifice",
        radius_m=0.016,
        falloff_m=0.036,
        strength=1.55,
        side="r",
    ),
    HelperBoneSpec(
        name="AUX_LABIA_L",
        parent="SKEL_Pelvis",
        head=(0.014, -0.068, 0.912),
        tail=(0.028, -0.090, 0.908),
        use_connect=False,
        role="@role:aux.labia_l",
        region="pelvis_orifice",
        radius_m=0.013,
        falloff_m=0.030,
        strength=1.65,
        side="l",
    ),
    HelperBoneSpec(
        name="AUX_LABIA_R",
        parent="SKEL_Pelvis",
        head=(-0.014, -0.068, 0.912),
        tail=(-0.028, -0.090, 0.908),
        use_connect=False,
        role="@role:aux.labia_r",
        region="pelvis_orifice",
        radius_m=0.013,
        falloff_m=0.030,
        strength=1.65,
        side="r",
    ),
    HelperBoneSpec(
        name="AUX_SPHINCTER_RING",
        parent="SKEL_Pelvis",
        head=(0.0, 0.032, 0.905),
        tail=(0.0, 0.062, 0.905),
        use_connect=False,
        role="@role:aux.sphincter_ring",
        region="pelvis_orifice",
        radius_m=0.016,
        falloff_m=0.036,
        strength=1.55,
    ),
    HelperBoneSpec(
        name="AUX_PERINEUM",
        parent="SKEL_Pelvis",
        head=(0.0, -0.018, 0.892),
        tail=(0.0, -0.018, 0.866),
        use_connect=False,
        role="@role:aux.perineum",
        region="pelvis_orifice",
        radius_m=0.015,
        falloff_m=0.034,
        strength=1.45,
    ),
)

ORIFICE_HELPER_BONE_MAP: Dict[str, HelperBoneSpec] = {b.name: b for b in ORIFICE_HELPER_BONE_SPEC}


# ---------------------------------------------------------------------------
# Pure-Python Hashing, Bone IDs, & Aux Classification (exact Rust mirrors)
# ---------------------------------------------------------------------------
def fnv1a_64(data: bytes) -> int:
    """Deterministic 64-bit FNV-1a checksum matching Rust `local_sdf::fnv1a_64` and `hash_canonical_str`."""
    h = FNV1A_OFFSET_BASIS
    for b in data:
        h ^= b
        h = (h * FNV1A_PRIME) & FNV1A_MASK
    return h


def resolve_bone_id(name: str) -> int:
    """Resolve any bone name to its deterministic `u16` ID matching `backlot_bridge::bones::resolve_bone_id`."""
    canonical = RAGE9_BIPED_V1_BONE_IDS.get(name)
    if canonical is not None:
        return canonical
    h = fnv1a_64(name.encode("utf-8"))
    cand = ((h >> 48) ^ (h >> 32) ^ (h >> 16) ^ h) & 0xFFFF
    for _ in range(0x10000):
        if cand != 0 and cand not in _CANONICAL_BIPED_ID_SET:
            return cand
        cand = (cand + 1) & 0xFFFF
    return cand


def _detect_aux_side(lower_name: str) -> Optional[str]:
    tokens = [t for t in re.split(r"[^a-z0-9]+", lower_name) if t]
    if any(t in ("l", "left", "lt") for t in tokens):
        return "l"
    if any(t in ("r", "right", "rt") for t in tokens):
        return "r"
    if any(t.startswith("left") or t.endswith("left") for t in tokens):
        return "l"
    if any(t.startswith("right") or t.endswith("right") for t in tokens):
        return "r"
    if lower_name.endswith(("_l", ".l", "l01", "l1")):
        return "l"
    if lower_name.endswith(("_r", ".r", "r01", "r1")):
        return "r"
    return None


def classify_aux_bone_role(bone_name: str) -> Optional[str]:
    """Pure-Python exact mirror of `crates/backlot-stage/src/body_profile.rs::classify_aux_bone_role`."""
    trimmed = str(bone_name or "").strip()
    if not trimmed or trimmed in RAGE9_BIPED_V1_BONE_IDS:
        return None
    lower = trimmed.lower()
    if lower.startswith("facial_"):
        return None

    side = _detect_aux_side(lower)
    if (
        "breast" in lower
        or "pec" in lower
        or "boob" in lower
        or "bust" in lower
        or "mamm" in lower
        or ("chest" in lower and side is not None)
    ):
        return "@role:aux.chest_l" if side == "l" else ("@role:aux.chest_r" if side == "r" else None)

    if (
        "glute" in lower
        or "butt" in lower
        or "rear" in lower
        or "hip_pad" in lower
        or "hippad" in lower
        or ("cheek" in lower and "face" not in lower and "facial" not in lower)
    ):
        return "@role:aux.glute_l" if side == "l" else ("@role:aux.glute_r" if side == "r" else None)

    if "wing" in lower or "pinion" in lower:
        return "@role:aux.wing_l" if side == "l" else ("@role:aux.wing_r" if side == "r" else None)

    if "tail" in lower or "caudal" in lower:
        if "pony" in lower or "pig" in lower or "hair" in lower:
            return "@role:aux.cloth_hair"
        return "@role:aux.tail_chain"

    if any(k in lower for k in ("belly", "abdomen", "stomach", "tummy", "gut", "paunch")):
        return "@role:aux.belly"

    # Orifice / spreader pelvic ring & labia / perineum helper bones (Stage 0 mirror).
    if "sphincter" in lower or "anal_ring" in lower or "analring" in lower:
        return "@role:aux.sphincter_ring"
    if "perineum" in lower or "taint" in lower:
        return "@role:aux.perineum"
    if "pelvis_ring" in lower or "orifice_ring" in lower:
        if "top" in lower or "upper" in lower or "ant" in lower:
            return "@role:aux.pelvis_ring_top"
        if "bot" in lower or "lower" in lower or "post" in lower:
            return "@role:aux.pelvis_ring_bot"
        return "@role:aux.pelvis_ring_l" if side == "l" else ("@role:aux.pelvis_ring_r" if side == "r" else None)
    if "labia" in lower:
        if side == "l":
            return "@role:aux.labia_l"
        if side == "r":
            return "@role:aux.labia_r"

    if any(
        k in lower
        for k in (
            "genital",
            "groin",
            "crotch",
            "pelvis_aux",
            "phall",
            "penis",
            "shaft",
            "scrot",
            "vulva",
            "labia",
        )
    ):
        return "@role:aux.genital_chain"

    if any(
        k in lower
        for k in (
            "hair",
            "braid",
            "bang",
            "ponytail",
            "cloak",
            "cape",
            "coat",
            "skirt",
            "dress",
            "ribbon",
            "scarf",
            "tassel",
            "cloth",
            "pouch",
            "holster",
            "earring",
            "pendant",
            "dangler",
        )
    ):
        return "@role:aux.cloth_hair"

    return None


def get_orifice_helper_bone_specs(
    calibration: Optional[Dict[str, Any]] = None,
) -> List[Tuple[str, Optional[str], Vec3, Vec3, bool]]:
    """Return `(name, parent, head, tail, use_connect)` for the 8 standardized orifice/spreader bones
    (`AUX_PELVIS_RING_*`, `AUX_LABIA_*`, `AUX_SPHINCTER_RING`, `AUX_PERINEUM`), shifted cleanly onto
    the calibrated pelvis pivot when `calibration` is provided.
    """
    template_pelvis = dict((s[0], s[2]) for s in RAGE9_BIPED_V1_SPEC)["SKEL_Pelvis"]
    delta: Vec3 = (0.0, 0.0, 0.0)
    if calibration is not None:
        for b in calibration.get("bones", []):
            if str(b.get("name", "")) == "SKEL_Pelvis" and len(b.get("rest_obj_pos", ())) == 3:
                cal_pel = (float(b["rest_obj_pos"][0]), float(b["rest_obj_pos"][1]), float(b["rest_obj_pos"][2]))
                delta = (
                    cal_pel[0] - template_pelvis[0],
                    cal_pel[1] - template_pelvis[1],
                    cal_pel[2] - template_pelvis[2],
                )
                break
    out: List[Tuple[str, Optional[str], Vec3, Vec3, bool]] = []
    for hb in ORIFICE_HELPER_BONE_SPEC:
        h = (hb.head[0] + delta[0], hb.head[1] + delta[1], hb.head[2] + delta[2])
        t = (hb.tail[0] + delta[0], hb.tail[1] + delta[1], hb.tail[2] + delta[2])
        out.append((hb.name, hb.parent, h, t, hb.use_connect))
    return out


def get_tier1_bone_specs(
    include_probe_chain: bool = True,
    calibration: Optional[Dict[str, Any]] = None,
    include_orifice_bones: bool = False,
) -> List[Tuple[str, Optional[str], Vec3, Vec3, bool]]:
    """Return full topological `(name, parent, head, tail, use_connect)` list for the Tier 1 rig.

    With a live `rig_calibration.json` (`calibration`), core bone pivots come verbatim from the engine skeleton
    and every helper bone is re-anchored to the calibrated landmarks/pivots (see `calibrated_tier1_layout`).
    Pass `include_orifice_bones=True` to append `AUX_PELVIS_RING_*`, `AUX_LABIA_*`, `AUX_SPHINCTER_RING`,
    and `AUX_PERINEUM`.
    """
    if calibration is not None:
        specs = list(calibrated_tier1_layout(calibration, include_probe_chain)["specs"])
    else:
        specs = list(RAGE9_BIPED_V1_SPEC)
        for hb in TIER1_HELPER_BONE_SPEC:
            if hb.probe_only and not include_probe_chain:
                continue
            specs.append((hb.name, hb.parent, hb.head, hb.tail, hb.use_connect))
    if include_orifice_bones:
        existing = {s[0] for s in specs}
        for spec in get_orifice_helper_bone_specs(calibration=calibration):
            if spec[0] not in existing:
                specs.append(spec)
    return specs


# ---------------------------------------------------------------------------
# Live Rig Calibration Support (`rig_calibration.json` from `backlot-cli live export-rig-calibration`)
#
# The legacy template above is the *default* layout. When a calibration dict is supplied, every position used
# for the rig, mannequin, metrics, and `.bsdf` corridors is derived from the calibration (engine rest pivots,
# semantic landmarks, skeleton metrics) -- no engine-specific constants live in this section.
# ---------------------------------------------------------------------------
# Template (legacy default) corridor frames in parent-bone-local space; used when no calibration is supplied.
_TEMPLATE_ORAL_ENTRY_LOCAL: Vec3 = (0.0, -0.095, 0.046)
_TEMPLATE_ORAL_INWARD: Vec3 = (0.0, 1.0, -0.06)
_TEMPLATE_PELVIC_ENTRY_LOCAL: Vec3 = (0.0, -0.072, -0.034)
_TEMPLATE_PELVIC_INWARD: Vec3 = (0.0, 0.915, 0.404)
_TEMPLATE_PELVIC_PITCH_DEG: float = 22.0
_TEMPLATE_ORAL_CENTER_LOCAL: Vec3 = (0.0, -0.045, 0.045)
_TEMPLATE_PELVIC_CENTER_LOCAL: Vec3 = (0.0, -0.018, -0.010)
_TEMPLATE_VAGINAL_ENTRY_LOCAL: Vec3 = (0.0, -0.072, -0.0295)
_TEMPLATE_VAGINAL_INWARD: Vec3 = (0.0, 0.680, 0.733)
_TEMPLATE_VAGINAL_PITCH_DEG: float = 47.1
_TEMPLATE_VAGINAL_CENTER_LOCAL: Vec3 = (0.0, -0.030, 0.014)
_TEMPLATE_ANAL_ENTRY_LOCAL: Vec3 = (0.0, 0.0785, -0.0458)
_TEMPLATE_ANAL_INWARD: Vec3 = (0.0, -0.999, 0.032)
_TEMPLATE_ANAL_PITCH_DEG: float = -1.8
_TEMPLATE_ANAL_CENTER_LOCAL: Vec3 = (0.0, 0.038, -0.044)
_MOUTH_LANDMARK_ID = "face.mouth_center"
_CORRIDOR_LANDMARK_ID = "pelvis.corridor_entry"
# Leaf bones whose calibrated tail is extrapolated (no child bone): keep their template length when warping.
_SYNTHETIC_TAIL_BONES = frozenset({"SKEL_Head", "SKEL_L_Foot", "SKEL_R_Foot"})


def _load_starter_rig_module() -> Any:
    """Import the sibling `create_starter_rig` module (pure-Python calibration spec builder)."""
    mod = sys.modules.get("create_starter_rig")
    if mod is not None:
        return mod
    here = str(Path(__file__).resolve().parent)
    if here not in sys.path:
        sys.path.insert(0, here)
    import importlib

    return importlib.import_module("create_starter_rig")


def _calib_landmark(calibration: Dict[str, Any], landmark_id: str) -> Optional[Dict[str, Any]]:
    for lm in calibration.get("landmarks", []):
        if str(lm.get("id")) == landmark_id:
            return lm
    return None


def _calibrated_corridor_frame(
    calibration: Dict[str, Any], landmark_id: str
) -> Optional[Tuple[Vec3, Vec3]]:
    """`(entry_local, inward_axis_local)` of a landmark in its anchor bone's local frame, or `None`."""
    lm = _calib_landmark(calibration, landmark_id)
    if lm is None:
        return None
    entry = tuple(float(v) for v in lm["local_from_anchor_m"])
    inward = tuple(float(v) for v in lm["inward_axis_local"])
    return (entry[0], entry[1], entry[2]), (inward[0], inward[1], inward[2])  # type: ignore[return-value]


def calibrated_tier1_layout(
    calibration: Dict[str, Any],
    include_probe_chain: bool = True,
) -> Dict[str, Any]:
    """Derive the full Tier 1 rig layout (core + helper bones) from a live rig calibration.

    Returns `{"specs", "segments", "template_segments", "refs", "landmarks", "engine_profile"}` where
    - `specs`: `(name, parent, head, tail, use_connect)` tuples (core in template order, then helpers),
    - `segments`: `{bone: (head, tail)}` calibrated, `template_segments`: same for the template layout,
    - `refs`: `{bone: (template_ref_point, calibrated_ref_point)}` used to warp the template mannequin
      (head -> mouth landmark, pelvis -> corridor-entry landmark, everything else -> bone pivot).
    """
    starter = _load_starter_rig_module()
    cal_spec = starter.spec_from_rig_calibration(calibration)
    cal_by_name = {b[0]: b for b in cal_spec.bones}
    core_specs: List[Tuple[str, Optional[str], Vec3, Vec3, bool]] = []
    for name, parent, t_head, t_tail, t_conn in RAGE9_BIPED_V1_SPEC:
        b = cal_by_name.get(name)
        if b is None:
            core_specs.append((name, parent, t_head, t_tail, t_conn))
        else:
            core_specs.append((name, parent, b[2], b[3], b[4]))
    cal_head = {s[0]: s[2] for s in core_specs}
    tmpl_head = {s[0]: s[2] for s in RAGE9_BIPED_V1_SPEC}

    tmpl_by_name = {hb.name: hb for hb in TIER1_HELPER_BONE_SPEC}

    def _mid(a: Vec3, b: Vec3) -> Vec3:
        return ((a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5, (a[2] + b[2]) * 0.5)

    tmpl_mouth = _mid(tmpl_by_name["FACIAL_lipUpper"].head, tmpl_by_name["FACIAL_lipLower"].head)
    tmpl_corr = _mid(tmpl_by_name["AUX_pelvis_orifice_upper"].head, tmpl_by_name["AUX_pelvis_orifice_lower"].head)
    cal_mouth = cal_spec.landmarks.get(_MOUTH_LANDMARK_ID)
    cal_corr = cal_spec.landmarks.get(_CORRIDOR_LANDMARK_ID)

    def _delta(a: Vec3, b: Vec3) -> Vec3:
        return _v_sub(b, a)

    head_shift = _delta(tmpl_head["SKEL_Head"], cal_head["SKEL_Head"])
    pelvis_shift = _delta(tmpl_head["SKEL_Pelvis"], cal_head["SKEL_Pelvis"])
    mouth_shift = _delta(tmpl_mouth, cal_mouth) if cal_mouth is not None else head_shift
    corr_shift = _delta(tmpl_corr, cal_corr) if cal_corr is not None else pelvis_shift

    shifts: Dict[str, Vec3] = {}

    def _helper_shift(hb: HelperBoneSpec) -> Vec3:
        if hb.name in shifts:
            return shifts[hb.name]
        if hb.parent in tmpl_head:
            if hb.region == "facial_oral" and hb.parent == "SKEL_Head":
                s = mouth_shift
            elif hb.region in ("pelvis_corridor", "probe_chain") and hb.parent == "SKEL_Pelvis":
                s = corr_shift
            else:
                s = _delta(tmpl_head[hb.parent], cal_head[hb.parent])
        else:
            parent_hb = tmpl_by_name[hb.parent]
            s = _helper_shift(parent_hb)
        shifts[hb.name] = s
        return s

    specs: List[Tuple[str, Optional[str], Vec3, Vec3, bool]] = list(core_specs)
    segments: Dict[str, Tuple[Vec3, Vec3]] = {s[0]: (s[2], s[3]) for s in core_specs}
    template_segments: Dict[str, Tuple[Vec3, Vec3]] = {s[0]: (s[2], s[3]) for s in RAGE9_BIPED_V1_SPEC}
    for hb in TIER1_HELPER_BONE_SPEC:
        if hb.probe_only and not include_probe_chain:
            continue
        sh = _helper_shift(hb)
        h, t = _v_add(hb.head, sh), _v_add(hb.tail, sh)
        specs.append((hb.name, hb.parent, h, t, hb.use_connect))
        segments[hb.name] = (h, t)
        template_segments[hb.name] = (hb.head, hb.tail)

    refs: Dict[str, Tuple[Vec3, Vec3]] = {}
    for name, (t_h, _t_t) in template_segments.items():
        c_h = segments[name][0]
        refs[name] = (t_h, c_h)
    refs["SKEL_Head"] = (tmpl_mouth, cal_mouth if cal_mouth is not None else cal_head["SKEL_Head"])
    refs["SKEL_Pelvis"] = (tmpl_corr, cal_corr if cal_corr is not None else cal_head["SKEL_Pelvis"])

    return {
        "specs": specs,
        "segments": segments,
        "template_segments": template_segments,
        "refs": refs,
        "landmarks": dict(cal_spec.landmarks),
        "engine_profile": str(calibration.get("engine_profile", "unknown")),
    }


def _rotate_arc(v: Vec3, a: Vec3, b: Vec3) -> Vec3:
    """Rotate `v` by the shortest-arc rotation taking unit vector `a` to unit vector `b` (Rodrigues)."""
    c = max(-1.0, min(1.0, _v_dot(a, b)))
    if c > 1.0 - 1e-9:
        return v
    if c < -1.0 + 1e-9:
        axis_seed = (1.0, 0.0, 0.0) if abs(a[0]) < 0.9 else (0.0, 1.0, 0.0)
        k = _v_cross(a, axis_seed)
        kl = _v_len(k)
        k = _v_scale(k, 1.0 / kl)
        return _v_sub(_v_scale(k, 2.0 * _v_dot(k, v)), v)
    k = _v_cross(a, b)
    s = _v_len(k)
    k = _v_scale(k, 1.0 / s)
    kxv = _v_cross(k, v)
    return _v_add(
        _v_add(_v_scale(v, c), _v_scale(kxv, s)),
        _v_scale(k, _v_dot(k, v) * (1.0 - c)),
    )


def calibrate_template_mesh(
    vertices: Sequence[Vec3],
    calibration: Dict[str, Any],
    include_probe_chain: bool = True,
) -> List[Vec3]:
    """Warp the template mannequin vertices onto a calibrated skeleton (smooth capsule-weight LBS).

    Each template bone maps onto its calibrated counterpart by a shortest-arc rotation and an axial stretch about
    a reference point (bone pivot; the mouth landmark for the head and the corridor-entry landmark for the
    pelvis so the oral cavity / pelvic corridor land exactly on the live engine landmarks). Girth is preserved.
    """
    layout = calibrated_tier1_layout(calibration, include_probe_chain)
    t_segs: Dict[str, Tuple[Vec3, Vec3]] = layout["template_segments"]
    c_segs: Dict[str, Tuple[Vec3, Vec3]] = layout["segments"]
    refs: Dict[str, Tuple[Vec3, Vec3]] = layout["refs"]

    capsules = build_default_bone_capsules(include_probe_chain=include_probe_chain)
    weights = compute_vertex_weights(list(vertices), capsules, max_influences=4)

    xf: Dict[str, Tuple[Vec3, Vec3, Vec3, Vec3, float]] = {}
    for name, (th, tt) in t_segs.items():
        ch, ct = c_segs[name]
        d_t_raw = _v_sub(tt, th)
        d_c_raw = _v_sub(ct, ch)
        len_t = _v_len(d_t_raw)
        len_c = _v_len(d_c_raw)
        if len_t < 1e-6 or len_c < 1e-6:
            d_t, d_c, scale = (0.0, 0.0, 1.0), (0.0, 0.0, 1.0), 1.0
        else:
            d_t = _v_scale(d_t_raw, 1.0 / len_t)
            d_c = _v_scale(d_c_raw, 1.0 / len_c)
            scale = 1.0 if name in _SYNTHETIC_TAIL_BONES else max(0.6, min(1.6, len_c / len_t))
        p_t, p_c = refs[name]
        xf[name] = (p_t, p_c, d_t, d_c, scale)

    out: List[Vec3] = []
    for v, infls in zip(vertices, weights):
        acc = (0.0, 0.0, 0.0)
        for bname, w in infls:
            t = xf.get(bname)
            if t is None:
                acc = _v_add(acc, _v_scale(v, w))
                continue
            p_t, p_c, d_t, d_c, scale = t
            rel = _v_sub(v, p_t)
            axial = _v_dot(rel, d_t)
            perp = _v_sub(rel, _v_scale(d_t, axial))
            moved = _v_add(_v_scale(d_c, axial * scale), _rotate_arc(perp, d_t, d_c))
            acc = _v_add(acc, _v_scale(_v_add(p_c, moved), w))
        out.append(acc)
    return out


# ---------------------------------------------------------------------------
# Vector Math & Geodesic / Capsule-Falloff Weight Transfer (RAGE 4-Bone Max)
# ---------------------------------------------------------------------------
def _v_sub(a: Vec3, b: Vec3) -> Vec3:
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def _v_add(a: Vec3, b: Vec3) -> Vec3:
    return (a[0] + b[0], a[1] + b[1], a[2] + b[2])


def _v_scale(a: Vec3, s: float) -> Vec3:
    return (a[0] * s, a[1] * s, a[2] * s)


def _v_dot(a: Vec3, b: Vec3) -> float:
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def _v_cross(a: Vec3, b: Vec3) -> Vec3:
    return (
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    )


def _v_len(a: Vec3) -> float:
    return math.sqrt(a[0] * a[0] + a[1] * a[1] + a[2] * a[2])


def _point_to_segment_dist(p: Vec3, a: Vec3, b: Vec3) -> Tuple[float, float]:
    """Return `(euclidean_distance, segment_t_in_0_1)` from point `p` to segment `a -> b`."""
    abx, aby, abz = b[0] - a[0], b[1] - a[1], b[2] - a[2]
    apx, apy, apz = p[0] - a[0], p[1] - a[1], p[2] - a[2]
    ab_len_sq = abx * abx + aby * aby + abz * abz
    if ab_len_sq <= 1e-12:
        return (math.sqrt(apx * apx + apy * apy + apz * apz), 0.0)
    t = (apx * abx + apy * aby + apz * abz) / ab_len_sq
    if t < 0.0:
        t = 0.0
    elif t > 1.0:
        t = 1.0
    dx = apx - abx * t
    dy = apy - aby * t
    dz = apz - abz * t
    return (math.sqrt(dx * dx + dy * dy + dz * dz), t)


def wendland_c2(r: float) -> float:
    """Smooth compactly-supported C2 Wendland radial falloff kernel `(1 - r)^4 * (4r + 1)` on `[0, 1]`."""
    if r <= 0.0:
        return 1.0
    if r >= 1.0:
        return 0.0
    u = 1.0 - r
    u2 = u * u
    return (u2 * u2) * (4.0 * r + 1.0)


@dataclass(frozen=True)
class BoneCapsule:
    """Capsule primitive describing a bone's geodesic/smooth-falloff influence field."""

    name: str
    head: Vec3
    tail: Vec3
    radius_m: float
    falloff_m: float
    strength: float = 1.0
    is_helper: bool = False
    side: Optional[str] = None
    region: str = "core"


_CORE_CAPSULE_TUNING: Dict[str, Tuple[float, float, float, Optional[str], str]] = {
    # bone_name: (radius_m, falloff_m, strength, side, region)
    "SKEL_Pelvis": (0.115, 0.24, 1.00, None, "pelvis"),
    "SKEL_Spine0": (0.105, 0.20, 0.95, None, "torso"),
    "SKEL_Spine1": (0.110, 0.21, 0.95, None, "torso"),
    "SKEL_Spine2": (0.118, 0.22, 0.95, None, "torso"),
    "SKEL_Spine3": (0.120, 0.23, 1.00, None, "torso"),
    "SKEL_Neck_1": (0.052, 0.13, 1.05, None, "neck"),
    "SKEL_Head": (0.092, 0.19, 1.10, None, "head"),
    "SKEL_L_Clavicle": (0.055, 0.14, 0.95, "l", "arm_l"),
    "SKEL_L_UpperArm": (0.048, 0.13, 1.15, "l", "arm_l"),
    "SKEL_L_Forearm": (0.040, 0.11, 1.20, "l", "arm_l"),
    "SKEL_L_Hand": (0.036, 0.10, 1.25, "l", "arm_l"),
    "SKEL_R_Clavicle": (0.055, 0.14, 0.95, "r", "arm_r"),
    "SKEL_R_UpperArm": (0.048, 0.13, 1.15, "r", "arm_r"),
    "SKEL_R_Forearm": (0.040, 0.11, 1.20, "r", "arm_r"),
    "SKEL_R_Hand": (0.036, 0.10, 1.25, "r", "arm_r"),
    "SKEL_L_Thigh": (0.082, 0.17, 1.10, "l", "leg_l"),
    "SKEL_L_Calf": (0.056, 0.13, 1.20, "l", "leg_l"),
    "SKEL_L_Foot": (0.048, 0.12, 1.25, "l", "leg_l"),
    "SKEL_R_Thigh": (0.082, 0.17, 1.10, "r", "leg_r"),
    "SKEL_R_Calf": (0.056, 0.13, 1.20, "r", "leg_r"),
    "SKEL_R_Foot": (0.048, 0.12, 1.25, "r", "leg_r"),
}


def build_default_bone_capsules(
    bone_segments: Optional[Dict[str, Tuple[Vec3, Vec3]]] = None,
    include_probe_chain: bool = True,
    include_orifice_bones: bool = False,
) -> List[BoneCapsule]:
    """Build smooth-falloff [`BoneCapsule`] descriptors for all deform bones (excluding `SKEL_ROOT`)."""
    capsules: List[BoneCapsule] = []
    segs = bone_segments or {}

    for name, _parent, head, tail, _conn in RAGE9_BIPED_V1_SPEC:
        if name == "SKEL_ROOT":
            continue
        if bone_segments is not None and name not in segs:
            continue
        h, t = segs.get(name, (head, tail))
        rad, fall, strength, side, region = _CORE_CAPSULE_TUNING[name]
        capsules.append(
            BoneCapsule(
                name=name,
                head=h,
                tail=t,
                radius_m=rad,
                falloff_m=fall,
                strength=strength,
                is_helper=False,
                side=side,
                region=region,
            )
        )

    for hb in TIER1_HELPER_BONE_SPEC:
        if hb.probe_only and not include_probe_chain:
            continue
        if bone_segments is not None and hb.name not in segs:
            continue
        h, t = segs.get(hb.name, (hb.head, hb.tail))
        capsules.append(
            BoneCapsule(
                name=hb.name,
                head=h,
                tail=t,
                radius_m=hb.radius_m,
                falloff_m=hb.falloff_m,
                strength=hb.strength,
                is_helper=True,
                side=hb.side,
                region=hb.region,
            )
        )

    if include_orifice_bones:
        for hb in ORIFICE_HELPER_BONE_SPEC:
            if bone_segments is not None and hb.name not in segs:
                continue
            h, t = segs.get(hb.name, (hb.head, hb.tail))
            capsules.append(
                BoneCapsule(
                    name=hb.name,
                    head=h,
                    tail=t,
                    radius_m=hb.radius_m,
                    falloff_m=hb.falloff_m,
                    strength=hb.strength,
                    is_helper=True,
                    side=hb.side,
                    region=hb.region,
                )
            )

    # Also include any custom user bones present in `bone_segments` that aren't in the defaults.
    known = {c.name for c in capsules} | {"SKEL_ROOT"}
    for bname, (h, t) in segs.items():
        if bname in known:
            continue
        blen = max(_v_len(_v_sub(t, h)), 0.02)
        side = _detect_aux_side(bname.lower())
        capsules.append(
            BoneCapsule(
                name=bname,
                head=h,
                tail=t,
                radius_m=max(0.015, blen * 0.35),
                falloff_m=max(0.045, blen * 1.25),
                strength=1.25,
                is_helper=True,
                side=side,
                region="custom",
            )
        )
    return capsules


def _side_gate(x: float, side: Optional[str], margin: float = 0.014) -> float:
    """Smooth C1/C2 midline attenuation preventing left/right cross-bleed across `x = 0`."""
    if side is None:
        return 1.0
    signed = x if side == "l" else -x
    if signed >= margin:
        return 1.0
    if signed <= -margin:
        return 0.0
    t = (signed + margin) / (2.0 * margin)
    return t * t * (3.0 - 2.0 * t)


def compute_vertex_weights(
    vertices: Sequence[Vec3],
    bone_capsules: Sequence[BoneCapsule],
    max_influences: int = 4,
) -> List[List[Tuple[str, float]]]:
    """Compute smooth C2 Wendland capsule-falloff skinning weights normalized to RAGE's 4-bone limit.

    Guarantees for every vertex:
    - `1 <= len(influences) <= max_influences` (default `4`),
    - Every weight is finite and strictly `> 0.0`,
    - `abs(sum(w for _, w in influences) - 1.0) <= 1e-6`,
    - Zero unweighted vertices and smooth soft-tissue transitions across helper & core bones,
    - Anatomically localized gating so jaw rotation never drags the nose/upper lip and pelvic
      orifice/canal dilation never tears across the upper thigh crease.
    """
    if max_influences < 1:
        raise ValueError(f"max_influences must be >= 1 (got {max_influences})")
    if not bone_capsules:
        raise ValueError("bone_capsules must be non-empty")

    # Dynamically derive anatomical reference planes from active bone capsules (with canonical defaults)
    cap_by_name: Dict[str, BoneCapsule] = {c.name: c for c in bone_capsules}

    lip_u = cap_by_name.get("FACIAL_lipUpper")
    lip_l = cap_by_name.get("FACIAL_lipLower")
    jaw_c = cap_by_name.get("FACIAL_jaw")
    neck_c = cap_by_name.get("SKEL_Neck_1")
    head_c = cap_by_name.get("SKEL_Head")
    if lip_u is not None and lip_l is not None:
        mouth_mid_z = 0.5 * (lip_u.head[2] + lip_l.head[2])
        mouth_entry_y = 0.5 * (lip_u.head[1] + lip_l.head[1])
    else:
        mouth_mid_z = 1.656
        mouth_entry_y = -0.097
    jaw_hinge_y = jaw_c.head[1] if jaw_c is not None else -0.032
    neck_top_z = neck_c.tail[2] if neck_c is not None else 1.610
    head_base_z = head_c.head[2] if head_c is not None else 1.610

    orif_u = cap_by_name.get("AUX_pelvis_orifice_upper")
    orif_l = cap_by_name.get("AUX_pelvis_orifice_lower")
    pelv_c = cap_by_name.get("SKEL_Pelvis")
    if orif_u is not None and orif_l is not None:
        orif_mid_z = 0.5 * (orif_u.head[2] + orif_l.head[2])
    else:
        orif_mid_z = 0.916
    pelv_z = pelv_c.head[2] if pelv_c is not None else 0.950

    # Precompute capsule AABB envelopes `(min_x, max_x, min_y, max_y, min_z, max_z)` for fast culling.
    cap_entries = []
    for cap in bone_capsules:
        reach = cap.radius_m + cap.falloff_m
        hx, hy, hz = cap.head
        tx, ty, tz = cap.tail
        aabb = (
            min(hx, tx) - reach,
            max(hx, tx) + reach,
            min(hy, ty) - reach,
            max(hy, ty) + reach,
            min(hz, tz) - reach,
            max(hz, tz) + reach,
        )
        cap_entries.append((cap, aabb))

    results: List[List[Tuple[str, float]]] = []
    for v in vertices:
        vx, vy, vz = float(v[0]), float(v[1]), float(v[2])
        raw_scores: List[Tuple[float, str]] = []
        nearest_dist = float("inf")
        nearest_name = bone_capsules[0].name

        for cap, aabb in cap_entries:
            # Always track nearest core bone for guaranteed zero-unweighted fallback
            in_aabb = (
                aabb[0] <= vx <= aabb[1]
                and aabb[2] <= vy <= aabb[3]
                and aabb[4] <= vz <= aabb[5]
            )
            if not in_aabb and cap.is_helper:
                continue

            dist, _t = _point_to_segment_dist((vx, vy, vz), cap.head, cap.tail)
            if dist < nearest_dist and not cap.is_helper:
                nearest_dist = dist
                nearest_name = cap.name
            elif nearest_dist == float("inf") and dist < nearest_dist:
                nearest_dist = dist
                nearest_name = cap.name

            if not in_aabb:
                continue

            # Capsule surface distance (0 inside core radius, positive outside)
            surf_d = max(0.0, dist - cap.radius_m)
            if surf_d >= cap.falloff_m:
                continue

            gate = _side_gate(vx, cap.side, margin=0.010 if cap.is_helper else 0.018)
            if gate <= 1e-6:
                continue

            cname = cap.name
            # Soft-tissue & corridor anatomical directional gates so helpers stay cleanly
            # localized to their anatomical structures without fighting adjacent bones.
            if cap.region == "torso_soft":
                # Anterior torso helpers only influence anterior hemisphere (`y <= 0.025`)
                if vy > 0.025:
                    continue
                ant_gate = 1.0 if vy <= -0.025 else (0.025 - vy) / 0.050
                gate *= ant_gate * ant_gate * (3.0 - 2.0 * ant_gate)
            elif cname in ("AUX_glute_L", "AUX_glute_R"):
                # Posterior glute helpers stay on the posterior pelvis (`y >= -0.020`)
                if vy < -0.020:
                    continue
                post_gate = 1.0 if vy >= 0.030 else (vy + 0.020) / 0.050
                gate *= post_gate * post_gate * (3.0 - 2.0 * post_gate)
            elif cname == "AUX_pelvis_anterior":
                if vy > -0.010 or vz < orif_mid_z + 0.015:
                    continue
                gate *= _smoothstep(orif_mid_z + 0.015, orif_mid_z + 0.042, vz)
            elif cap.region == "pelvis_corridor":
                if cname == "AUX_pelvis_orifice_upper":
                    # Strictly upper rim & vestibule — never fights lower orifice or outer thighs
                    if vz < orif_mid_z - 0.004 or abs(vx) > 0.058 or vy > -0.025:
                        continue
                    gate *= _smoothstep(orif_mid_z - 0.004, orif_mid_z + 0.008, vz)
                    gate *= 1.0 - _smoothstep(0.036, 0.058, abs(vx))
                    gate *= 1.0 - _smoothstep(-0.048, -0.025, vy)
                elif cname == "AUX_pelvis_orifice_lower":
                    # Strictly lower rim & posterior fourchette — never fights upper orifice or thighs
                    if vz > orif_mid_z + 0.004 or abs(vx) > 0.058 or vy > -0.008:
                        continue
                    gate *= 1.0 - _smoothstep(orif_mid_z - 0.008, orif_mid_z + 0.004, vz)
                    gate *= 1.0 - _smoothstep(0.036, 0.058, abs(vx))
                    gate *= 1.0 - _smoothstep(-0.030, -0.008, vy)
                elif cname in ("AUX_pelvis_orifice_L", "AUX_pelvis_orifice_R"):
                    # Lateral orifice rims — stay cleanly inside groin crease (off thighs & glutes)
                    if abs(vx) > 0.064 or vy > -0.020 or abs(vz - orif_mid_z) > 0.036:
                        continue
                    gate *= 1.0 - _smoothstep(0.038, 0.064, abs(vx))
                    gate *= 1.0 - _smoothstep(-0.042, -0.020, vy)
                    gate *= 1.0 - _smoothstep(0.018, 0.036, abs(vz - orif_mid_z))
                elif cname in ("AUX_pelvis_canal_01", "AUX_pelvis_canal_02"):
                    # Strictly internal vaginal pelvic canal lumen walls (never drags exterior skin/thighs/glutes or anal canal)
                    if abs(vx) > 0.046 or vy < -0.072 or vy > 0.055:
                        continue
                    if vz < orif_mid_z - 0.010 + max(0.0, vy + 0.068) * 0.45:
                        continue
                    gate *= 1.0 - _smoothstep(0.026, 0.046, abs(vx))
                    gate *= _smoothstep(-0.072, -0.050, vy)
                    gate *= 1.0 - _smoothstep(0.032, 0.055, vy)
            elif cap.region == "pelvis_orifice":
                if cname == "AUX_SPHINCTER_RING":
                    if vy < -0.025 or vz > orif_mid_z + 0.024 or abs(vx) > 0.045:
                        continue
                    gate *= _smoothstep(-0.025, 0.010, vy)
                    gate *= 1.0 - _smoothstep(0.026, 0.045, abs(vx))
                elif cname == "AUX_PERINEUM":
                    if vy < -0.060 or vy > 0.060 or vz > orif_mid_z - 0.005 or abs(vx) > 0.042:
                        continue
                    gate *= 1.0 - _smoothstep(0.024, 0.042, abs(vx))
                elif cname in ("AUX_LABIA_L", "AUX_LABIA_R", "AUX_PELVIS_RING_L", "AUX_PELVIS_RING_R", "AUX_PELVIS_RING_TOP", "AUX_PELVIS_RING_BOT"):
                    if vy > -0.025 or abs(vx) > 0.058 or abs(vz - orif_mid_z) > 0.042:
                        continue
                    gate *= 1.0 - _smoothstep(-0.045, -0.025, vy)
                    gate *= 1.0 - _smoothstep(0.036, 0.058, abs(vx))
            elif cap.region == "facial_oral":
                # Keep facial helpers strictly above lower neck (`z >= 1.50`)
                if vz < 1.50:
                    continue
                if cname == "FACIAL_jaw":
                    # Lower jaw, chin, lower lip, and lower oral floor ONLY — zero pull on nose or upper lip!
                    if vz > mouth_mid_z + 0.004 or vy > jaw_hinge_y + 0.028:
                        continue
                    gate *= 1.0 - _smoothstep(mouth_mid_z - 0.007, mouth_mid_z + 0.004, vz)
                    gate *= 1.0 - _smoothstep(jaw_hinge_y + 0.002, jaw_hinge_y + 0.028, vy)
                    gate *= _smoothstep(1.582, 1.608, vz)
                elif cname == "FACIAL_lipUpper":
                    # Upper lip only — never drags lower lip or nose tip (`z >= 1.686`)
                    if vz < mouth_mid_z - 0.001 or vz > mouth_mid_z + 0.026 or vy > mouth_entry_y + 0.032:
                        continue
                    gate *= _smoothstep(mouth_mid_z - 0.001, mouth_mid_z + 0.005, vz)
                    gate *= 1.0 - _smoothstep(mouth_mid_z + 0.015, mouth_mid_z + 0.026, vz)
                    gate *= 1.0 - _smoothstep(mouth_entry_y + 0.012, mouth_entry_y + 0.032, vy)
                elif cname == "FACIAL_lipLower":
                    # Lower lip only — never fights upper lip
                    if vz > mouth_mid_z + 0.001 or vz < mouth_mid_z - 0.026 or vy > mouth_entry_y + 0.032:
                        continue
                    gate *= 1.0 - _smoothstep(mouth_mid_z - 0.005, mouth_mid_z + 0.001, vz)
                    gate *= _smoothstep(mouth_mid_z - 0.026, mouth_mid_z - 0.015, vz)
                    gate *= 1.0 - _smoothstep(mouth_entry_y + 0.012, mouth_entry_y + 0.032, vy)
                elif cname in ("FACIAL_lipCornerL", "FACIAL_lipCornerR"):
                    # Oral commissures — localized smoothly around `±X` mouth corners
                    if abs(vz - mouth_mid_z) > 0.022 or vy > mouth_entry_y + 0.034:
                        continue
                    gate *= 1.0 - _smoothstep(0.010, 0.022, abs(vz - mouth_mid_z))
                    gate *= 1.0 - _smoothstep(mouth_entry_y + 0.014, mouth_entry_y + 0.034, vy)
                elif cname in ("FACIAL_cheekL", "FACIAL_cheekR"):
                    # Lateral cheeks — stay off nose bridge and back of skull
                    if vy > -0.010 or vz < 1.610 or vz > 1.715:
                        continue
                    gate *= 1.0 - _smoothstep(-0.035, -0.010, vy)
                    gate *= _smoothstep(1.610, 1.630, vz) * (1.0 - _smoothstep(1.695, 1.715, vz))
                elif cname == "FACIAL_throatBulge":
                    # Anterior neck & deep pharynx floor only
                    if vy > 0.018 or vz > 1.622 or abs(vx) > 0.056:
                        continue
                    gate *= 1.0 - _smoothstep(-0.004, 0.018, vy)
                    gate *= 1.0 - _smoothstep(1.598, 1.622, vz)
                    gate *= 1.0 - _smoothstep(0.034, 0.056, abs(vx))
            elif cap.region == "probe_chain":
                # Probe shaft extends forward (`y <= -0.090`) above pelvic orifice center
                if vy > -0.090 or vz < orif_mid_z + 0.006 or abs(vx) > 0.038:
                    continue
                gate *= 1.0 - _smoothstep(-0.104, -0.090, vy)
                gate *= _smoothstep(orif_mid_z + 0.006, orif_mid_z + 0.022, vz)
            elif cname in ("SKEL_L_Thigh", "SKEL_R_Thigh"):
                # Keep thigh core weights cleanly outside the central pelvic orifice & internal canal
                pelvis_zone = _smoothstep(pelv_z - 0.090, pelv_z - 0.056, vz)
                if pelvis_zone > 0.0:
                    midline_clear = _smoothstep(0.032, 0.072, abs(vx))
                    gate *= (1.0 - pelvis_zone) + pelvis_zone * midline_clear
            elif cname == "SKEL_Neck_1":
                # Taper neck core bone out above jaw hinge so face tracks SKEL_Head cleanly
                if vz > neck_top_z + 0.045:
                    continue
                gate *= 1.0 - _smoothstep(neck_top_z + 0.002, neck_top_z + 0.045, vz)
            elif cname == "SKEL_Head":
                # Taper head core bone out cleanly down the neck
                if vz < head_base_z - 0.058:
                    continue
                gate *= _smoothstep(head_base_z - 0.058, head_base_z - 0.008, vz)

            if gate <= 1e-6:
                continue

            r = surf_d / max(cap.falloff_m, 1e-5)
            k = wendland_c2(r)
            # Boost proximity sharply inside the capsule core so local helper bones
            # (lips, jaw, orifice ring, canal, probe segments) deform cleanly without
            # being damped down by oversized core skull/pelvis capsules.
            if cap.region in ("facial_oral", "pelvis_corridor"):
                in_core = (1.0 - dist / max(cap.radius_m, 1e-5)) if dist < cap.radius_m else 0.0
                core_boost = 1.85 + 1.90 * in_core
            elif cap.is_helper:
                in_core = (1.0 - dist / max(cap.radius_m, 1e-5)) if dist < cap.radius_m else 0.0
                core_boost = 1.15 + 1.05 * in_core
            else:
                in_core = (1.0 - dist / max(cap.radius_m, 1e-5)) if dist < cap.radius_m else 0.0
                core_boost = 1.0 + 0.45 * in_core
            score = k * cap.strength * gate * core_boost
            if score > 1e-7:
                raw_scores.append((score, cap.name))

        if not raw_scores:
            # Guaranteed zero unweighted vertices fallback to nearest bone.
            results.append([(nearest_name, 1.0)])
            continue

        # Sort deterministically by (-score, bone_name) and keep top `max_influences`.
        raw_scores.sort(key=lambda item: (-item[0], item[1]))
        top = raw_scores[:max_influences]
        total = sum(s for s, _ in top)
        if total <= 1e-12:
            results.append([(nearest_name, 1.0)])
            continue

        # Filter negligible dust weights (< 1e-5 after preliminary normalization) and re-normalize.
        filtered = [(name, s / total) for s, name in top if (s / total) >= 1e-5]
        if not filtered:
            filtered = [(top[0][1], 1.0)]
        final_sum = sum(w for _, w in filtered)
        normalized = [(name, w / final_sum) for name, w in filtered]
        results.append(normalized)

    return results


def audit_vertex_weights(
    weights: Sequence[Sequence[Tuple[str, float]]],
    expected_aux_bones: Optional[Iterable[str]] = None,
    max_influences: int = 4,
) -> Dict[str, Any]:
    """Compute a weight-quality audit verifying RAGE 4-bone normalization and aux bone coverage."""
    vertex_count = len(weights)
    max_used = 0
    unweighted = 0
    max_norm_err = 0.0
    bone_vertex_counts: Dict[str, int] = {}

    for infls in weights:
        count = len(infls)
        if count == 0:
            unweighted += 1
            continue
        if count > max_used:
            max_used = count
        w_sum = 0.0
        for bname, w in infls:
            w_sum += w
            bone_vertex_counts[bname] = bone_vertex_counts.get(bname, 0) + 1
        err = abs(w_sum - 1.0)
        if err > max_norm_err:
            max_norm_err = err

    aux_candidates = (
        list(expected_aux_bones)
        if expected_aux_bones is not None
        else [hb.name for hb in TIER1_HELPER_BONE_SPEC]
    )
    populated_aux_bones = sorted(b for b in aux_candidates if bone_vertex_counts.get(b, 0) > 0)

    return {
        "vertex_count": vertex_count,
        "max_influences_limit": max_influences,
        "max_influences_used": max_used,
        "unweighted_vertices": unweighted,
        "max_norm_error": max_norm_err,
        "populated_aux_bones": populated_aux_bones,
        "populated_aux_count": len(populated_aux_bones),
        "bone_vertex_counts": dict(sorted(bone_vertex_counts.items())),
        "passed": (
            vertex_count > 0
            and unweighted == 0
            and max_used <= max_influences
            and max_norm_err <= 1e-5
        ),
    }


# ---------------------------------------------------------------------------
# 1-Click Stylized Anatomical Mannequin Geometry Generator (Pure Python + Blender)
# ---------------------------------------------------------------------------
def _smoothstep(edge0: float, edge1: float, x: float) -> float:
    if edge1 <= edge0:
        return 1.0 if x >= edge1 else 0.0
    t = max(0.0, min(1.0, (x - edge0) / (edge1 - edge0)))
    return t * t * (3.0 - 2.0 * t)


def _gauss(x: float, mu: float, sigma: float) -> float:
    d = (x - mu) / max(sigma, 1e-6)
    return math.exp(-0.5 * d * d)


def _add_loft_tube(
    verts: List[Vec3],
    faces: List[Tuple[int, ...]],
    rings: Sequence[Sequence[Vec3]],
    cap_start: bool = True,
    cap_end: bool = True,
) -> None:
    """Append a smoothly lofted closed-ring quad mesh (with optional triangle pole caps)."""
    if len(rings) < 2:
        return
    n_seg = len(rings[0])
    base_idx = len(verts)
    for ring in rings:
        verts.extend(ring)
    for r in range(len(rings) - 1):
        r0 = base_idx + r * n_seg
        r1 = base_idx + (r + 1) * n_seg
        for s in range(n_seg):
            sn = (s + 1) % n_seg
            faces.append((r0 + s, r0 + sn, r1 + sn, r1 + s))

    if cap_start:
        c: Vec3 = (
            sum(p[0] for p in rings[0]) / n_seg,
            sum(p[1] for p in rings[0]) / n_seg,
            sum(p[2] for p in rings[0]) / n_seg,
        )
        c_idx = len(verts)
        verts.append(c)
        for s in range(n_seg):
            sn = (s + 1) % n_seg
            faces.append((c_idx, base_idx + sn, base_idx + s))
    if cap_end:
        last_off = base_idx + (len(rings) - 1) * n_seg
        c_end: Vec3 = (
            sum(p[0] for p in rings[-1]) / n_seg,
            sum(p[1] for p in rings[-1]) / n_seg,
            sum(p[2] for p in rings[-1]) / n_seg,
        )
        c_idx = len(verts)
        verts.append(c_end)
        for s in range(n_seg):
            sn = (s + 1) % n_seg
            faces.append((c_idx, last_off + s, last_off + sn))


def _add_capsule_limb(
    verts: List[Vec3],
    faces: List[Tuple[int, ...]],
    points: Sequence[Tuple[Vec3, float]],
    radial_segs: int = 16,
    subdivs_per_seg: int = 4,
) -> None:
    """Loft a smooth multi-joint anatomical limb/probe capsule along `(center_xyz, radius_m)` knots."""
    if len(points) < 2:
        return
    samples: List[Tuple[Vec3, Vec3, float]] = []

    # Build smooth polyline samples with start/end hemispherical caps.
    def _tangent(idx: int) -> Vec3:
        if idx == 0:
            d = _v_sub(points[1][0], points[0][0])
        elif idx == len(points) - 1:
            d = _v_sub(points[-1][0], points[-2][0])
        else:
            d = _v_sub(points[idx + 1][0], points[idx - 1][0])
        l = _v_len(d)
        return _v_scale(d, 1.0 / l) if l > 1e-8 else (0.0, 0.0, 1.0)

    # Start hemisphere cap
    t0 = _tangent(0)
    p0, r0 = points[0]
    for k in (0.95, 0.70, 0.35):
        c = _v_sub(p0, _v_scale(t0, r0 * k))
        rad = r0 * math.sqrt(max(0.04, 1.0 - k * k))
        samples.append((c, t0, rad))

    for i in range(len(points) - 1):
        pa, ra = points[i]
        pb, rb = points[i + 1]
        ta = _tangent(i)
        tb = _tangent(i + 1)
        steps = subdivs_per_seg
        for st in range(steps):
            u = st / float(steps)
            c = _v_add(_v_scale(pa, 1.0 - u), _v_scale(pb, u))
            rad = ra * (1.0 - u) + rb * u
            t = _v_add(_v_scale(ta, 1.0 - u), _v_scale(tb, u))
            tl = _v_len(t)
            t = _v_scale(t, 1.0 / tl) if tl > 1e-8 else ta
            samples.append((c, t, rad))

    pend, rend = points[-1]
    tend = _tangent(len(points) - 1)
    samples.append((pend, tend, rend))
    for k in (0.35, 0.70, 0.95):
        c = _v_add(pend, _v_scale(tend, rend * k))
        rad = rend * math.sqrt(max(0.04, 1.0 - k * k))
        samples.append((c, tend, rad))

    # Build orthonormal frame along path (parallel transport)
    ref = (0.0, 0.0, 1.0) if abs(samples[0][1][2]) < 0.9 else (1.0, 0.0, 0.0)
    u_ax = _v_cross(ref, samples[0][1])
    u_len = _v_len(u_ax)
    u_ax = _v_scale(u_ax, 1.0 / u_len) if u_len > 1e-8 else (1.0, 0.0, 0.0)

    rings: List[List[Vec3]] = []
    for c, tang, rad in samples:
        # Re-orthogonalize u_ax to tang
        proj = _v_dot(u_ax, tang)
        u_perp = _v_sub(u_ax, _v_scale(tang, proj))
        ul = _v_len(u_perp)
        if ul > 1e-6:
            u_ax = _v_scale(u_perp, 1.0 / ul)
        v_ax = _v_cross(tang, u_ax)
        ring: List[Vec3] = []
        for s in range(radial_segs):
            ang = 2.0 * math.pi * s / radial_segs
            ca, sa = math.cos(ang), math.sin(ang)
            pt = _v_add(c, _v_add(_v_scale(u_ax, ca * rad), _v_scale(v_ax, sa * rad)))
            ring.append(pt)
        rings.append(ring)

    _add_loft_tube(verts, faces, rings, cap_start=True, cap_end=True)


def _pchip_eval(xs: Sequence[float], ys: Sequence[float], x: float) -> float:
    """Monotone Fritsch-Carlson cubic Hermite interpolation (C1 smooth, zero overshoot/muffin-top)."""
    n = len(xs)
    if n == 0:
        return 0.0
    if n == 1 or x <= xs[0]:
        return float(ys[0])
    if x >= xs[-1]:
        return float(ys[-1])

    # Locate interval xs[i] <= x <= xs[i + 1]
    i = 0
    for k in range(n - 1):
        if x <= xs[k + 1]:
            i = k
            break

    # Secant slopes
    deltas = [(ys[k + 1] - ys[k]) / max(xs[k + 1] - xs[k], 1e-12) for k in range(n - 1)]
    hs = [xs[k + 1] - xs[k] for k in range(n - 1)]

    def _slope(idx: int) -> float:
        if idx == 0:
            if n == 2:
                return deltas[0]
            d = ((2.0 * hs[0] + hs[1]) * deltas[0] - hs[0] * deltas[1]) / max(hs[0] + hs[1], 1e-12)
            if d * deltas[0] <= 0.0:
                return 0.0
            if abs(d) > 3.0 * abs(deltas[0]):
                return 3.0 * deltas[0]
            return d
        if idx == n - 1:
            if n == 2:
                return deltas[-1]
            d = ((2.0 * hs[-1] + hs[-2]) * deltas[-1] - hs[-1] * deltas[-2]) / max(hs[-1] + hs[-2], 1e-12)
            if d * deltas[-1] <= 0.0:
                return 0.0
            if abs(d) > 3.0 * abs(deltas[-1]):
                return 3.0 * deltas[-1]
            return d
        d0, d1 = deltas[idx - 1], deltas[idx]
        if d0 * d1 <= 0.0:
            return 0.0
        w1 = 2.0 * hs[idx] + hs[idx - 1]
        w2 = hs[idx] + 2.0 * hs[idx - 1]
        return (w1 + w2) / (w1 / d0 + w2 / d1)

    h = hs[i]
    t = (x - xs[i]) / max(h, 1e-12)
    t2 = t * t
    t3 = t2 * t
    m0 = _slope(i)
    m1 = _slope(i + 1)
    h00 = 2.0 * t3 - 3.0 * t2 + 1.0
    h10 = t3 - 2.0 * t2 + t
    h01 = -2.0 * t3 + 3.0 * t2
    h11 = t3 - t2
    return h00 * ys[i] + h10 * h * m0 + h01 * ys[i + 1] + h11 * h * m1


def _extract_grid_window_loop(
    grid: Sequence[Sequence[int]],
    n_ang: int,
    r_lo: int,
    r_hi: int,
    s_start: int,
    width: int,
) -> List[int]:
    """Return the closed CCW boundary vertex loop around a `(r_lo..r_hi) x (s_start..s_start+width)` grid window.

    Traverses edges strictly opposite to surrounding exterior quads `(r, s)-(r, s+1)-(r+1, s+1)-(r+1, s)`
    so extruding rings with `(L_k[i], L_k[i+1], L_{k+1}[i+1], L_{k+1}[i])` yields a watertight,
    consistently oriented manifold (outward for limbs, inward-facing lumen for recessed cavities).
    """
    loop: List[int] = []
    # Bottom edge: s_start -> s_start + width - 1 at r_lo
    for k in range(width):
        loop.append(grid[r_lo][(s_start + k) % n_ang])
    # Far-side edge: r_lo -> r_hi - 1 at s_start + width
    s_end = (s_start + width) % n_ang
    for r in range(r_lo, r_hi):
        loop.append(grid[r][s_end])
    # Top edge: s_start + width -> s_start + 1 at r_hi
    for k in range(width, 0, -1):
        loop.append(grid[r_hi][(s_start + k) % n_ang])
    # Near-side edge: r_hi -> r_lo + 1 at s_start
    s_beg = s_start % n_ang
    for r in range(r_hi, r_lo, -1):
        loop.append(grid[r][s_beg])
    return loop


def _append_extruded_loop(
    verts: List[Vec3],
    faces: List[Tuple[int, ...]],
    face_mats: List[int],
    start_loop: Sequence[int],
    ring_coords: Sequence[Sequence[Vec3]],
    ring_mat_indices: Sequence[int],
    cap_center: Optional[Vec3] = None,
    cap_mat: int = 0,
    reverse_winding: bool = False,
) -> List[int]:
    """Extrude a closed vertex-index loop through `ring_coords`, returning the terminal ring indices."""
    p_len = len(start_loop)
    prev_ring = list(start_loop)
    for coords, mat_idx in zip(ring_coords, ring_mat_indices):
        if len(coords) != p_len:
            raise ValueError(f"extruded ring length mismatch: expected {p_len}, got {len(coords)}")
        base = len(verts)
        verts.extend(coords)
        curr_ring = list(range(base, base + p_len))
        for i in range(p_len):
            inext = (i + 1) % p_len
            if not reverse_winding:
                faces.append((prev_ring[i], prev_ring[inext], curr_ring[inext], curr_ring[i]))
            else:
                faces.append((prev_ring[inext], prev_ring[i], curr_ring[i], curr_ring[inext]))
            face_mats.append(mat_idx)
        prev_ring = curr_ring

    if cap_center is not None:
        c_idx = len(verts)
        verts.append(cap_center)
        for i in range(p_len):
            inext = (i + 1) % p_len
            if not reverse_winding:
                faces.append((c_idx, prev_ring[i], prev_ring[inext]))
            else:
                faces.append((c_idx, prev_ring[inext], prev_ring[i]))
            face_mats.append(cap_mat)
    return prev_ring


def _smooth_vertex_subset(
    verts: List[Vec3],
    faces: Sequence[Tuple[int, ...]],
    target_indices: Iterable[int],
    iterations: int = 3,
    lam: float = 0.42,
    mu: float = -0.34,
) -> None:
    """Apply shrink-free Taubin Laplacian smoothing ONLY to `target_indices` to erase seam creases."""
    targets = sorted(set(target_indices))
    if not targets:
        return
    adj: Dict[int, set] = {idx: set() for idx in targets}
    target_set = set(targets)
    for f in faces:
        n = len(f)
        for i in range(n):
            a, b = f[i], f[(i + 1) % n]
            if a in target_set:
                adj[a].add(b)
            if b in target_set:
                adj[b].add(a)

    for _ in range(iterations):
        for factor in (lam, mu):
            new_pos: Dict[int, Vec3] = {}
            for idx in targets:
                nbrs = adj[idx]
                if not nbrs:
                    continue
                inv_n = 1.0 / float(len(nbrs))
                ax = sum(verts[j][0] for j in nbrs) * inv_n
                ay = sum(verts[j][1] for j in nbrs) * inv_n
                az = sum(verts[j][2] for j in nbrs) * inv_n
                vx, vy, vz = verts[idx]
                nx = vx + factor * (ax - vx)
                ny = vy + factor * (ay - vy)
                nz = vz + factor * (az - vz)
                # Preserve exact midline symmetry
                if abs(vx) < 1e-6:
                    nx = 0.0
                new_pos[idx] = (nx, ny, nz)
            for idx, pos in new_pos.items():
                verts[idx] = pos


def _compute_smooth_vertex_normals(
    verts: Sequence[Vec3],
    faces: Sequence[Tuple[int, ...]],
) -> List[Vec3]:
    """Compute smooth area-weighted vertex normals in z_up_rh space."""
    nx = [0.0] * len(verts)
    ny = [0.0] * len(verts)
    nz = [0.0] * len(verts)
    for f in faces:
        n = len(f)
        if n < 3:
            continue
        if n == 3:
            v0, v1, v2 = verts[f[0]], verts[f[1]], verts[f[2]]
            e1 = (v1[0] - v0[0], v1[1] - v0[1], v1[2] - v0[2])
            e2 = (v2[0] - v0[0], v2[1] - v0[1], v2[2] - v0[2])
            fn = _v_cross(e1, e2)
        elif n == 4:
            v0, v1, v2, v3 = verts[f[0]], verts[f[1]], verts[f[2]], verts[f[3]]
            d1 = (v2[0] - v0[0], v2[1] - v0[1], v2[2] - v0[2])
            d2 = (v3[0] - v1[0], v3[1] - v1[1], v3[2] - v1[2])
            fn = _v_cross(d1, d2)
        else:
            v0 = verts[f[0]]
            fn = (0.0, 0.0, 0.0)
            for k in range(1, n - 1):
                v1, v2 = verts[f[k]], verts[f[k + 1]]
                e1 = (v1[0] - v0[0], v1[1] - v0[1], v1[2] - v0[2])
                e2 = (v2[0] - v0[0], v2[1] - v0[1], v2[2] - v0[2])
                c = _v_cross(e1, e2)
                fn = (fn[0] + c[0], fn[1] + c[1], fn[2] + c[2])
        for idx in f:
            nx[idx] += fn[0]
            ny[idx] += fn[1]
            nz[idx] += fn[2]

    out: List[Vec3] = []
    for x, y, z in zip(nx, ny, nz):
        l = math.sqrt(x * x + y * y + z * z)
        if l > 1e-10 and math.isfinite(l):
            inv = 1.0 / l
            out.append((x * inv, y * inv, z * inv))
        else:
            out.append((0.0, 0.0, 1.0))
    return out


def _triangulate_faces(faces: Sequence[Tuple[int, ...]]) -> List[int]:
    """Convert polygon face list into a flat triangle index buffer."""
    indices: List[int] = []
    for f in faces:
        n = len(f)
        if n < 3:
            continue
        a = f[0]
        for k in range(1, n - 1):
            indices.append(a)
            indices.append(f[k])
            indices.append(f[k + 1])
    return indices


def _compute_morph_targets_from_topology(
    verts: Sequence[Vec3],
    faces: Sequence[Tuple[int, ...]],
    topo: Dict[str, Any],
) -> Dict[str, List[Tuple[int, Vec3, Vec3]]]:
    """Procedurally compute all 15 sparse corrective morph targets on the 3-orifice manifold."""
    rest_normals = _compute_smooth_vertex_normals(verts, faces)
    n_verts = len(verts)

    def _mean_pt(idxs: Sequence[int]) -> Vec3:
        if not idxs:
            return (0.0, 0.0, 0.0)
        inv = 1.0 / float(len(idxs))
        return (
            sum(verts[i][0] for i in idxs) * inv,
            sum(verts[i][1] for i in idxs) * inv,
            sum(verts[i][2] for i in idxs) * inv,
        )

    def _unit(v: Vec3, fb: Vec3) -> Vec3:
        l = _v_len(v)
        return _v_scale(v, 1.0 / l) if l > 1e-8 else fb

    oral_rim_rings: List[List[int]] = topo.get("oral_rim_rings", [])
    oral_canal_rings: List[List[int]] = topo.get("oral_canal_rings", [])
    mouth_phis: List[float] = topo.get("mouth_phis", [])
    vag_rim_rings: List[List[int]] = topo.get("vag_rim_rings", [])
    vag_canal_rings: List[List[int]] = topo.get("vag_canal_rings", [])
    vag_phis: List[float] = topo.get("vag_phis", [])
    anal_rim_rings: List[List[int]] = topo.get("anal_rim_rings", [])
    anal_canal_rings: List[List[int]] = topo.get("anal_canal_rings", [])
    anal_phis: List[float] = topo.get("anal_phis", [])

    oral_set = {i for r in oral_rim_rings + oral_canal_rings for i in r}
    vag_set = {i for r in vag_rim_rings + vag_canal_rings for i in r}
    anal_set = {i for r in anal_rim_rings + anal_canal_rings for i in r}
    all_orifice_set = oral_set | vag_set | anal_set

    mouth_center = _mean_pt(oral_rim_rings[1] if len(oral_rim_rings) > 1 else (oral_rim_rings[0] if oral_rim_rings else []))
    if not oral_rim_rings:
        mouth_center = (0.0, -0.104, 1.656)
    jaw_pivot = (0.0, mouth_center[1] + 0.072, mouth_center[2] - 0.008)

    dpos_by_name: Dict[str, Dict[int, Vec3]] = {ch: {} for ch in MORPH_CHANNELS}

    def _add(mname: str, idx: int, dp: Vec3) -> None:
        if dp[0] == 0.0 and dp[1] == 0.0 and dp[2] == 0.0:
            return
        cur = dpos_by_name[mname].get(idx)
        if cur is None:
            dpos_by_name[mname][idx] = dp
        else:
            dpos_by_name[mname][idx] = (cur[0] + dp[0], cur[1] + dp[1], cur[2] + dp[2])

    # --- 1..7: Oral & Cheek Morphs ---
    if oral_rim_rings and mouth_phis:
        # 1. oral_open_jaw: smooth TMJ rotation around +X of lower jaw, chin, lower lip & lower oral floor
        jaw_ang = math.radians(18.5)
        cj, sj = math.cos(jaw_ang), math.sin(jaw_ang)
        oral_lower_lip_map: Dict[int, float] = {}
        for r_idx, ring in enumerate(oral_rim_rings):
            ring_w = (0.72, 0.90, 1.00, 1.00)[min(r_idx, 3)]
            for v_i, phi in zip(ring, mouth_phis):
                sp = math.sin(phi)
                if sp < -0.02:
                    oral_lower_lip_map[v_i] = max(oral_lower_lip_map.get(v_i, 0.0), ring_w * ((-sp) ** 0.75))
                elif r_idx >= 1 and abs(sp) <= 0.15:
                    oral_lower_lip_map[v_i] = max(oral_lower_lip_map.get(v_i, 0.0), ring_w * 0.15)
        for c_idx, ring in enumerate(oral_canal_rings[:6]):
            taper = 1.0 - (c_idx / 6.0)
            for v_i, phi in zip(ring, mouth_phis):
                sp = math.sin(phi)
                if sp < -0.05:
                    oral_lower_lip_map[v_i] = max(oral_lower_lip_map.get(v_i, 0.0), taper * ((-sp) ** 0.8))

        mz = mouth_center[2]
        my = mouth_center[1]
        for idx, (vx, vy, vz) in enumerate(verts):
            if vz < mz - 0.082 or vz > mz + 0.015 or vy > jaw_pivot[1] + 0.024:
                continue
            w_lip = oral_lower_lip_map.get(idx)
            if w_lip is not None:
                w = w_lip
            elif idx in oral_set:
                continue
            else:
                w = (
                    (1.0 - _smoothstep(mz - 0.008, mz + 0.003, vz))
                    * _smoothstep(mz - 0.078, mz - 0.050, vz)
                    * (1.0 - _smoothstep(jaw_pivot[1] - 0.002, jaw_pivot[1] + 0.024, vy))
                )
            if w <= 1e-4:
                continue
            rx = vx - jaw_pivot[0]
            ry = vy - jaw_pivot[1]
            rz = vz - jaw_pivot[2]
            ny = ry * cj - rz * sj + jaw_pivot[1]
            nz = ry * sj + rz * cj + jaw_pivot[2]
            _add("oral_open_jaw", idx, (0.0, (ny - vy) * w, (nz - vz) * w))

        # 2. oral_dilate: radial expansion around mouth centerline + smooth perioral blend
        rim_weights_o = (0.45, 0.78, 0.95, 1.00)
        for r_idx, ring in enumerate(oral_rim_rings):
            rw = rim_weights_o[min(r_idx, 3)]
            for v_i, phi in zip(ring, mouth_phis):
                cp, sp = math.cos(phi), math.sin(phi)
                _add("oral_dilate", v_i, (0.011 * rw * cp, 0.0, 0.014 * rw * sp))
        for c_idx, ring in enumerate(oral_canal_rings[:6]):
            rw = 0.90 * (1.0 - c_idx / 6.5)
            for v_i, phi in zip(ring, mouth_phis):
                cp, sp = math.cos(phi), math.sin(phi)
                _add("oral_dilate", v_i, (0.010 * rw * cp, 0.0, 0.012 * rw * sp))
        for idx, (vx, vy, vz) in enumerate(verts):
            if idx in oral_set or vz < mz - 0.032 or vz > mz + 0.022 or vy > my + 0.035:
                continue
            dx = vx - mouth_center[0]
            dz = vz - mz
            d_perp = math.hypot(dx / 1.2, dz)
            if 0.005 < d_perp < 0.036:
                kw = wendland_c2(max(0.0, (d_perp - 0.012) / 0.024)) * 0.55
                if kw > 1e-4:
                    inv = 1.0 / d_perp
                    _add("oral_dilate", idx, (0.008 * kw * dx * inv, 0.0, 0.010 * kw * dz * inv))

        # 3. oral_lip_seal_o: purse corners inward and project vermilion forward into an O-seal cuff
        seal_weights = (0.45, 0.80, 1.00, 0.85)
        for r_idx, ring in enumerate(oral_rim_rings):
            rw = seal_weights[min(r_idx, 3)]
            for v_i, phi in zip(ring, mouth_phis):
                cp, sp = math.cos(phi), math.sin(phi)
                _add(
                    "oral_lip_seal_o",
                    v_i,
                    (-0.0045 * rw * cp, -0.0065 * rw, 0.0032 * rw * sp),
                )

        # 4. oral_drag_in (+Y inward) & 5. oral_evert_out (-Y outward + radial flare)
        drag_w_o = (0.45, 0.85, 1.00, 0.78)
        for r_idx, ring in enumerate(oral_rim_rings):
            rw = drag_w_o[min(r_idx, 3)]
            for v_i, phi in zip(ring, mouth_phis):
                cp, sp = math.cos(phi), math.sin(phi)
                _add("oral_drag_in", v_i, (-0.0012 * rw * cp, 0.0072 * rw, -0.0012 * rw * sp))
                _add("oral_evert_out", v_i, (0.0032 * rw * cp, -0.0072 * rw, 0.0032 * rw * sp))
        for c_idx, ring in enumerate(oral_canal_rings[:4]):
            cw_in = (0.55, 0.38, 0.22, 0.10)[c_idx]
            for v_i, phi in zip(ring, mouth_phis):
                cp, sp = math.cos(phi), math.sin(phi)
                _add("oral_drag_in", v_i, (0.0, 0.0072 * cw_in, 0.0))
                _add("oral_evert_out", v_i, (0.0015 * cw_in * cp, -0.0072 * cw_in, 0.0015 * cw_in * sp))

        # 6. cheek_bulge_l (+X) & 7. cheek_bulge_r (-X)
        cheek_l_center = (mouth_center[0] + 0.048, mouth_center[1] + 0.032, mz - 0.002)
        cheek_r_center = (mouth_center[0] - 0.048, mouth_center[1] + 0.032, mz - 0.002)
        for idx, v in enumerate(verts):
            if idx in oral_set or v[1] > mouth_center[1] + 0.090 or v[2] < mz - 0.045 or v[2] > mz + 0.048:
                continue
            if v[0] > 0.005:
                dl = _v_len(_v_sub(v, cheek_l_center))
                if dl < 0.038:
                    kw = wendland_c2(dl / 0.038) * _side_gate(v[0], "l", margin=0.010)
                    _add("cheek_bulge_l", idx, (0.0092 * kw, -0.0058 * kw, -0.0008 * kw))
            elif v[0] < -0.005:
                dr = _v_len(_v_sub(v, cheek_r_center))
                if dr < 0.038:
                    kw = wendland_c2(dr / 0.038) * _side_gate(v[0], "r", margin=0.010)
                    _add("cheek_bulge_r", idx, (-0.0092 * kw, -0.0058 * kw, -0.0008 * kw))

    # --- 8..12: Vaginal & Belly Bulge Morphs ---
    if vag_rim_rings and vag_phis:
        vag_entry = _mean_pt(vag_rim_rings[0])
        vag_deep = _mean_pt(vag_canal_rings[-1]) if vag_canal_rings else _v_add(vag_entry, (0.0, 0.072, 0.069))
        vag_ax = _unit(_v_sub(vag_deep, vag_entry), (0.0, 0.72, 0.69))
        vag_up = _unit((0.0, -vag_ax[2], vag_ax[1]), (0.0, -0.69, 0.72))

        rim_w_v = (0.45, 0.82, 0.96, 1.00)
        for r_idx, ring in enumerate(vag_rim_rings):
            rw = rim_w_v[min(r_idx, 3)]
            for v_i, phi in zip(ring, vag_phis):
                cp, sp = math.cos(phi), math.sin(phi)
                _add(
                    "vaginal_dilate",
                    v_i,
                    (0.013 * rw * cp, 0.0105 * rw * sp * vag_up[1], 0.0105 * rw * sp * vag_up[2]),
                )
        for c_idx, ring in enumerate(vag_canal_rings):
            taper = 1.0 - 0.45 * (c_idx / max(len(vag_canal_rings) - 1, 1))
            for v_i, phi in zip(ring, vag_phis):
                cp, sp = math.cos(phi), math.sin(phi)
                _add(
                    "vaginal_dilate",
                    v_i,
                    (
                        0.011 * taper * cp,
                        0.0095 * taper * sp * vag_up[1],
                        0.0095 * taper * sp * vag_up[2],
                    ),
                )
        for idx, v in enumerate(verts):
            if idx in all_orifice_set or abs(v[0]) > 0.054 or v[1] > vag_entry[1] + 0.036:
                continue
            d = _v_len(_v_sub(v, vag_entry))
            if 0.005 < d < 0.042:
                kw = wendland_c2(max(0.0, (d - 0.012) / 0.030)) * 0.50
                if kw > 1e-4:
                    rel = _v_sub(v, vag_entry)
                    ax_p = _v_dot(rel, vag_ax)
                    perp = _unit(_v_sub(rel, _v_scale(vag_ax, ax_p)), (1.0, 0.0, 0.0))
                    _add("vaginal_dilate", idx, _v_scale(perp, 0.0075 * kw))

        # 9. vaginal_labia_spread
        lab_w = (0.55, 0.95, 1.00, 0.78)
        for r_idx, ring in enumerate(vag_rim_rings):
            rw = lab_w[min(r_idx, 3)]
            for v_i, phi in zip(ring, vag_phis):
                cp = math.cos(phi)
                _add("vaginal_labia_spread", v_i, (0.0115 * rw * cp, -0.0035 * rw * abs(cp), 0.0))
        for idx, v in enumerate(verts):
            if idx in all_orifice_set or abs(v[0]) < 0.004 or abs(v[0]) > 0.052 or v[1] > vag_entry[1] + 0.036:
                continue
            d = _v_len(_v_sub(v, vag_entry))
            if d < 0.044:
                kw = wendland_c2(d / 0.044)
                _add("vaginal_labia_spread", idx, (math.copysign(0.0075 * kw, v[0]), -0.0020 * kw, 0.0))

        # 10. vaginal_drag_in & 11. vaginal_evert_out
        for r_idx, ring in enumerate(vag_rim_rings):
            rw = (0.45, 0.85, 1.00, 0.75)[min(r_idx, 3)]
            for v_i, phi in zip(ring, vag_phis):
                cp, sp = math.cos(phi), math.sin(phi)
                _add("vaginal_drag_in", v_i, _v_scale(vag_ax, 0.0085 * rw))
                ev = _v_add(
                    _v_scale(vag_ax, -0.0085 * rw),
                    (0.0030 * rw * cp, 0.0030 * rw * sp * vag_up[1], 0.0030 * rw * sp * vag_up[2]),
                )
                _add("vaginal_evert_out", v_i, ev)
        for c_idx, ring in enumerate(vag_canal_rings[:4]):
            cw_in = (0.55, 0.38, 0.22, 0.10)[c_idx]
            for v_i, phi in zip(ring, vag_phis):
                cp, sp = math.cos(phi), math.sin(phi)
                _add("vaginal_drag_in", v_i, _v_scale(vag_ax, 0.0085 * cw_in))
                ev = _v_add(
                    _v_scale(vag_ax, -0.0085 * cw_in),
                    (0.0015 * cw_in * cp, 0.0015 * cw_in * sp * vag_up[1], 0.0015 * cw_in * sp * vag_up[2]),
                )
                _add("vaginal_evert_out", v_i, ev)

        # 12. belly_bulge (anterior lower abdomen above pubic symphysis)
        belly_center = (0.0, vag_entry[1] - 0.032, vag_entry[2] + 0.160)
        for idx, (vx, vy, vz) in enumerate(verts):
            if idx in all_orifice_set or vy > vag_entry[1] + 0.045:
                continue
            if vz < vag_entry[2] + 0.048 or vz > vag_entry[2] + 0.320 or abs(vx) > 0.145:
                continue
            rn = math.sqrt(
                (vx / 0.125) ** 2
                + ((vy - belly_center[1]) / 0.085) ** 2
                + ((vz - belly_center[2]) / 0.135) ** 2
            )
            if rn < 1.0:
                kw = wendland_c2(rn)
                _add("belly_bulge", idx, (0.0, -0.0165 * kw, 0.0022 * kw))

    # --- 13..15: Anal Morphs ---
    if anal_rim_rings and anal_phis:
        anal_entry = _mean_pt(anal_rim_rings[0])
        anal_deep = _mean_pt(anal_canal_rings[-1]) if anal_canal_rings else _v_add(anal_entry, (0.0, -0.10, 0.006))
        anal_ax = _unit(_v_sub(anal_deep, anal_entry), (0.0, -0.998, 0.06))
        anal_up = _unit((0.0, anal_ax[2], -anal_ax[1]), (0.0, 0.06, 0.998))

        rim_w_a = (0.45, 0.82, 0.96, 1.00)
        for r_idx, ring in enumerate(anal_rim_rings):
            rw = rim_w_a[min(r_idx, 3)]
            for v_i, phi in zip(ring, anal_phis):
                cp, sp = math.cos(phi), math.sin(phi)
                _add(
                    "anal_dilate",
                    v_i,
                    (0.012 * rw * cp, 0.0115 * rw * sp * anal_up[1], 0.0115 * rw * sp * anal_up[2]),
                )
        for c_idx, ring in enumerate(anal_canal_rings):
            taper = 1.0 - 0.45 * (c_idx / max(len(anal_canal_rings) - 1, 1))
            for v_i, phi in zip(ring, anal_phis):
                cp, sp = math.cos(phi), math.sin(phi)
                _add(
                    "anal_dilate",
                    v_i,
                    (
                        0.0105 * taper * cp,
                        0.0090 * taper * sp * anal_up[1],
                        0.0090 * taper * sp * anal_up[2],
                    ),
                )
        for idx, v in enumerate(verts):
            if idx in all_orifice_set or abs(v[0]) > 0.056 or v[1] < anal_entry[1] - 0.036:
                continue
            d = _v_len(_v_sub(v, anal_entry))
            if 0.004 < d < 0.044:
                kw = wendland_c2(max(0.0, (d - 0.010) / 0.034)) * 0.55
                if kw > 1e-4:
                    side_part = math.copysign(0.0060 * kw, v[0]) if abs(v[0]) > 0.003 else 0.0
                    _add("anal_dilate", idx, (side_part, 0.0, (v[2] - anal_entry[2]) * 0.15 * kw))

        for r_idx, ring in enumerate(anal_rim_rings):
            rw = (0.45, 0.85, 1.00, 0.75)[min(r_idx, 3)]
            for v_i, phi in zip(ring, anal_phis):
                cp, sp = math.cos(phi), math.sin(phi)
                _add("anal_drag_in", v_i, _v_scale(anal_ax, 0.0080 * rw))
                ev = _v_add(
                    _v_scale(anal_ax, -0.0080 * rw),
                    (0.0030 * rw * cp, 0.0030 * rw * sp * anal_up[1], 0.0030 * rw * sp * anal_up[2]),
                )
                _add("anal_evert_out", v_i, ev)
        for c_idx, ring in enumerate(anal_canal_rings[:4]):
            cw_in = (0.52, 0.34, 0.18, 0.08)[c_idx]
            for v_i, phi in zip(ring, anal_phis):
                cp, sp = math.cos(phi), math.sin(phi)
                _add("anal_drag_in", v_i, _v_scale(anal_ax, 0.0080 * cw_in))
                ev = _v_add(
                    _v_scale(anal_ax, -0.0080 * cw_in),
                    (0.0014 * cw_in * cp, 0.0014 * cw_in * sp * anal_up[1], 0.0014 * cw_in * sp * anal_up[2]),
                )
                _add("anal_evert_out", v_i, ev)

    # Convert displacement maps -> exact `(vert_idx, dpos, dnorm)` sparse deltas via face normal recomputation.
    morphs: Dict[str, List[Tuple[int, Vec3, Vec3]]] = {}
    for ch in MORPH_CHANNELS:
        dmap = dpos_by_name[ch]
        active = {i: dp for i, dp in dmap.items() if 0 <= i < n_verts and _v_len(dp) > 1e-5}
        if not active:
            morphs[ch] = []
            continue
        morphed_verts = [
            _v_add(verts[i], active[i]) if i in active else verts[i]
            for i in range(n_verts)
        ]
        morphed_normals = _compute_smooth_vertex_normals(morphed_verts, faces)
        deltas: List[Tuple[int, Vec3, Vec3]] = []
        for idx in sorted(active.keys()):
            dp = active[idx]
            dn = _v_sub(morphed_normals[idx], rest_normals[idx])
            deltas.append((idx, dp, dn))
        morphs[ch] = deltas

    return morphs


def _build_mannequin_geometry(
    variant: str = "receiver",
    include_probe: Optional[bool] = None,
) -> Tuple[List[Vec3], List[Tuple[int, ...]], List[int], Dict[str, Any]]:
    """Internal builder returning `(verts, faces, face_mats, orifice_topology_info)`."""
    var = str(variant or "receiver").strip().lower()
    has_probe = (var in ("initiator", "dual")) if include_probe is None else bool(include_probe)
    has_pelvic_corridor = var in ("receiver", "dual")

    verts: List[Vec3] = []
    faces: List[Tuple[int, ...]] = []
    face_mats: List[int] = []

    n_ang = 56
    ang_deltas: List[float] = []
    for s in range(n_ang):
        d = 2.0 * math.pi * s / float(n_ang)
        ang_deltas.append(d - 0.18 * math.sin(2.0 * d))

    prof_z = (
        0.880, 0.896, 0.916, 0.936, 0.968, 1.020, 1.095, 1.175,
        1.255, 1.340, 1.410, 1.465, 1.500, 1.525, 1.555, 1.588,
        1.598, 1.610, 1.622, 1.638, 1.656, 1.682, 1.715, 1.745,
        1.775, 1.798, 1.810,
    )
    prof_rx = (
        0.178, 0.179, 0.179, 0.179, 0.178, 0.170, 0.148, 0.136,
        0.146, 0.160, 0.174, 0.182, 0.136, 0.076, 0.056, 0.054,
        0.055, 0.060, 0.064, 0.068, 0.073, 0.077, 0.080, 0.080,
        0.073, 0.052, 0.025,
    )
    prof_ry_ant = (
        0.068, 0.072, 0.080, 0.095, 0.107, 0.110, 0.106, 0.103,
        0.109, 0.114, 0.114, 0.102, 0.080, 0.062, 0.054, 0.052,
        0.056, 0.074, 0.091, 0.090, 0.094, 0.095, 0.096, 0.097,
        0.086, 0.060, 0.028,
    )
    prof_ry_post = (
        0.114, 0.120, 0.126, 0.130, 0.130, 0.116, 0.102, 0.095,
        0.100, 0.106, 0.108, 0.100, 0.082, 0.064, 0.056, 0.055,
        0.058, 0.064, 0.072, 0.080, 0.088, 0.095, 0.100, 0.100,
        0.092, 0.064, 0.030,
    )
    prof_yc = (
        0.004, 0.003, 0.002, 0.002, 0.001, 0.000, 0.000, 0.000,
        0.000, 0.000, 0.000, 0.000, -0.001, -0.002, -0.005, -0.008,
        -0.008, -0.010, -0.012, -0.012, -0.012, -0.012, -0.010, -0.008,
        -0.005, -0.002, 0.000,
    )

    z_levels: List[float] = [
        0.880, 0.896, 0.916, 0.936, 0.956, 0.980, 1.010,
        1.045, 1.085, 1.125, 1.165, 1.205, 1.245, 1.285,
        1.325, 1.360, 1.388, 1.412, 1.434, 1.456, 1.476, 1.495,
        1.512, 1.528, 1.546, 1.564, 1.580, 1.594,
        1.604, 1.613, 1.622, 1.633,
        1.644, 1.656, 1.668,
        1.677, 1.683, 1.688, 1.693, 1.699, 1.706, 1.715, 1.726,
        1.738, 1.752, 1.768, 1.784, 1.798, 1.810,
    ]
    r_pel_lo = z_levels.index(0.896)
    r_pel_mid = z_levels.index(0.916)
    r_pel_hi = z_levels.index(0.936)
    r_arm_lo = z_levels.index(1.412)
    r_arm_hi = z_levels.index(1.495)
    r_mouth_lo = z_levels.index(1.644)
    r_mouth_mid = z_levels.index(1.656)
    r_mouth_hi = z_levels.index(1.668)

    grid: List[List[int]] = []
    for z in z_levels:
        rx = _pchip_eval(prof_z, prof_rx, z)
        ry_ant = _pchip_eval(prof_z, prof_ry_ant, z)
        ry_post = _pchip_eval(prof_z, prof_ry_post, z)
        yc = _pchip_eval(prof_z, prof_yc, z)
        box_f = 0.055 * (1.0 - _smoothstep(1.45, 1.53, z)) * _smoothstep(0.88, 0.96, z)

        row_indices: List[int] = []
        for s in range(n_ang):
            w_d = ang_deltas[s]
            sw = math.sin(w_d)
            cw = math.cos(w_d)
            sq = 1.0 + box_f * (sw * sw * cw * cw) * 4.0
            x = rx * sw * sq
            ry_local = ry_ant if cw >= 0.0 else ry_post
            y = yc - ry_local * cw * sq

            if z < 1.595:
                if cw > 0.0:
                    if z < 0.955:
                        hip_low = 1.0 - _smoothstep(0.880, 0.955, z)
                        quad_root = _gauss(abs(x), 0.102, 0.052)
                        mid_recess = _gauss(x, 0.0, 0.036)
                        y -= (0.015 * quad_root - 0.008 * mid_recess) * hip_low * cw

                    chest_z = _gauss(z, 1.384, 0.044)
                    chest_lr = _gauss(abs(x), 0.080, 0.042)
                    y -= 0.029 * chest_z * chest_lr * cw

                    belly_z = _gauss(z, 1.165, 0.078)
                    belly_x = _gauss(x, 0.0, 0.088)
                    y -= 0.008 * belly_z * belly_x * cw

                    mons_z = _gauss(z, 0.978, 0.036)
                    mons_x = _gauss(x, 0.0, 0.064)
                    y -= 0.006 * mons_z * mons_x * cw

                    clav_z = _gauss(z, 1.484, 0.011)
                    clav_x = _gauss(abs(x), 0.082, 0.045)
                    y -= 0.004 * clav_z * clav_x * cw

                    throat_z = _gauss(z, 1.566, 0.022)
                    throat_x = _gauss(x, 0.0, 0.026)
                    y -= 0.005 * throat_z * throat_x * cw
                else:
                    post_w = -cw
                    glute_z = _gauss(z, 0.946, 0.058)
                    glute_lr = _gauss(abs(x), 0.078, 0.048)
                    y += 0.020 * glute_z * glute_lr * post_w

                    # Intergluteal cleft & lower perineal-anal recess cleanly between bilateral glutes
                    cleft_z = _gauss(z, 0.935, 0.052)
                    cleft_x = _gauss(x, 0.0, 0.022)
                    y -= 0.010 * cleft_z * cleft_x * post_w
                    cleft_deep_z = _gauss(z, 0.912, 0.028)
                    cleft_deep_x = _gauss(x, 0.0, 0.028)
                    y -= 0.026 * cleft_deep_z * cleft_deep_x * post_w

                    spine_z = _smoothstep(1.00, 1.08, z) * (1.0 - _smoothstep(1.40, 1.50, z))
                    spine_x = _gauss(x, 0.0, 0.024)
                    y -= 0.006 * spine_z * spine_x * post_w

            if z >= 1.595:
                head_blend = _smoothstep(1.595, 1.615, z)
                if z < 1.680 and cw > 0.0:
                    chin_z = 1.0 - _smoothstep(1.612, 1.675, z)
                    x *= 1.0 - 0.22 * chin_z * (cw ** 1.4) * head_blend
                    jaw_ang_z = _gauss(z, 1.638, 0.016)
                    jaw_ang_a = _gauss(abs(sw), 0.85, 0.18) * _smoothstep(-0.15, 0.35, cw)
                    x += math.copysign(0.0045 * jaw_ang_z * jaw_ang_a * head_blend, x)

                if cw > 0.0:
                    ax = abs(x)
                    front_w = cw ** 1.2

                    chin_p = _gauss(z, 1.622, 0.011) * _gauss(x, 0.0, 0.020)
                    sulcus = _gauss(z, 1.635, 0.0065) * _gauss(x, 0.0, 0.022)
                    y -= (0.0055 * chin_p - 0.0026 * sulcus) * front_w * head_blend

                    zygo = _gauss(z, 1.698, 0.015) * _gauss(ax, 0.048, 0.018)
                    cheek_soft = _gauss(z, 1.662, 0.020) * _gauss(ax, 0.050, 0.019)
                    y -= (0.0055 * zygo + 0.0045 * cheek_soft) * front_w * head_blend

                    phil_z = _gauss(z, 1.675, 0.0055)
                    phil_groove = _gauss(x, 0.0, 0.004)
                    phil_ridge = _gauss(ax, 0.008, 0.004)
                    y -= (0.0016 * phil_ridge - 0.0016 * phil_groove) * phil_z * front_w

                    if 1.677 <= z <= 1.742 and ax < 0.032:
                        nose_rise = _smoothstep(1.678, 1.691, z)
                        nose_tip_round = 1.0 - 0.56 * _smoothstep(1.693, 1.728, z)
                        nose_top = 1.0 - _smoothstep(1.724, 1.740, z)
                        nose_h = 0.0150 * nose_rise * nose_tip_round * nose_top
                        bridge_sig = 0.0108 - 0.0026 * _smoothstep(1.692, 1.724, z)
                        nose_profile = nose_h * _gauss(x, 0.0, bridge_sig)
                        alae = 0.0052 * _gauss(z, 1.688, 0.0055) * _gauss(ax, 0.0120, 0.0058)
                        y -= (nose_profile + alae) * (cw ** 1.5)

                    if 1.698 <= z <= 1.742 and 0.007 <= ax <= 0.056:
                        orbit = _gauss(z, 1.716, 0.0095) * _gauss(ax, 0.029, 0.0135)
                        eyelid = _gauss(z, 1.714, 0.0055) * _gauss(ax, 0.029, 0.0085)
                        y += (0.0088 * orbit - 0.0036 * eyelid) * front_w

                    if 1.724 <= z <= 1.758:
                        brow_z = _gauss(z, 1.738, 0.0085)
                        brow_x = _gauss(ax, 0.024, 0.024)
                        y -= 0.0056 * brow_z * brow_x * front_w

                if 1.662 <= z <= 1.732 and abs(sw) > 0.78:
                    ear_z = _gauss(z, 1.696, 0.019)
                    ear_y = _gauss(y - (-0.005), 0.0, 0.012)
                    x += math.copysign(0.0065 * ear_z * ear_y * (abs(sw) ** 2), x)

            row_indices.append(len(verts))
            verts.append((x, y, z))
        grid.append(row_indices)

    # 2. Shape Mouth, Anterior Vaginal, & Posterior Anal Boundary Loops
    mouth_s_half = 4
    mouth_s_start = (n_ang - mouth_s_half) % n_ang
    mouth_width = 2 * mouth_s_half
    mouth_loop = _extract_grid_window_loop(
        grid, n_ang, r_mouth_lo, r_mouth_hi, mouth_s_start, mouth_width
    )
    for k in range(-mouth_s_half, mouth_s_half + 1):
        s_idx = k % n_ang
        u = k / float(mouth_s_half)
        almond = max(0.28, 1.0 - 0.70 * u * u)
        x_lip = 0.0265 * u
        vx_lo, vy_lo, _ = verts[grid[r_mouth_lo][s_idx]]
        vx_hi, vy_hi, _ = verts[grid[r_mouth_hi][s_idx]]
        y_lo = vy_lo - 0.0022 * (1.0 - 0.75 * u * u)
        y_hi = vy_hi - 0.0026 * (1.0 - 0.75 * u * u)
        z_lo = 1.6560 - 0.0122 * almond
        cupid = 1.0 - 0.13 * _gauss(u, 0.0, 0.25) + 0.09 * _gauss(abs(u), 0.30, 0.22)
        z_hi = 1.6560 + 0.0124 * cupid * almond
        verts[grid[r_mouth_lo][s_idx]] = (0.35 * vx_lo + 0.65 * x_lip, y_lo, z_lo)
        verts[grid[r_mouth_hi][s_idx]] = (0.35 * vx_hi + 0.65 * x_lip, y_hi, z_hi)
    for s_sign, s_idx in ((1.0, mouth_s_half % n_ang), (-1.0, (-mouth_s_half) % n_ang)):
        vx_c, vy_c, _ = verts[grid[r_mouth_mid][s_idx]]
        verts[grid[r_mouth_mid][s_idx]] = (0.5 * vx_c + 0.5 * (s_sign * 0.0265), vy_c + 0.0025, 1.6560)

    pel_s_half = 3
    pel_s_start = (n_ang - pel_s_half) % n_ang
    pel_width = 2 * pel_s_half
    pel_loop: List[int] = []

    anal_s_half = 3
    anal_s_start = 28 - anal_s_half  # s = 25 .. 31 centered at exact back s = 28 (+Y)
    anal_width = 2 * anal_s_half
    anal_loop: List[int] = []

    if has_pelvic_corridor:
        pel_loop = _extract_grid_window_loop(
            grid, n_ang, r_pel_lo, r_pel_hi, pel_s_start, pel_width
        )
        for k in range(-pel_s_half, pel_s_half + 1):
            s_idx = k % n_ang
            u = k / float(pel_s_half)
            oval = max(0.45, 1.0 - 0.52 * u * u)
            vx_lo, vy_lo, _ = verts[grid[r_pel_lo][s_idx]]
            vx_hi, vy_hi, _ = verts[grid[r_pel_hi][s_idx]]
            x_t = 0.0295 * u
            z_lo = 0.9160 - 0.0195 * oval
            z_hi = 0.9160 + 0.0195 * oval
            verts[grid[r_pel_lo][s_idx]] = (0.45 * vx_lo + 0.55 * x_t, vy_lo + 0.0025 * (1.0 - u * u), z_lo)
            verts[grid[r_pel_hi][s_idx]] = (0.45 * vx_hi + 0.55 * x_t, vy_hi + 0.0025 * (1.0 - u * u), z_hi)
        for s_sign, s_idx in ((1.0, pel_s_half % n_ang), (-1.0, (-pel_s_half) % n_ang)):
            vx_m, vy_m, _ = verts[grid[r_pel_mid][s_idx]]
            verts[grid[r_pel_mid][s_idx]] = (0.45 * vx_m + 0.55 * (s_sign * 0.0300), vy_m, 0.9160)

        anal_loop = _extract_grid_window_loop(
            grid, n_ang, r_pel_lo, r_pel_hi, anal_s_start, anal_width
        )
        for k in range(-anal_s_half, anal_s_half + 1):
            s_idx = 28 + k
            u = k / float(anal_s_half)
            oval = max(0.45, 1.0 - 0.52 * u * u)
            vx_lo, vy_lo, _ = verts[grid[r_pel_lo][s_idx]]
            vx_hi, vy_hi, _ = verts[grid[r_pel_hi][s_idx]]
            # Note: around s = 28 (+Y), increasing s moves from +X (left) to -X (right)
            x_t = -0.0245 * u
            z_lo = 0.9080 - 0.0155 * oval
            z_hi = 0.9080 + 0.0155 * oval
            verts[grid[r_pel_lo][s_idx]] = (0.45 * vx_lo + 0.55 * x_t, vy_lo - 0.0020 * (1.0 - u * u), z_lo)
            verts[grid[r_pel_hi][s_idx]] = (0.45 * vx_hi + 0.55 * x_t, vy_hi - 0.0020 * (1.0 - u * u), z_hi)
        for s_sign, s_idx in ((1.0, 28 - anal_s_half), (-1.0, 28 + anal_s_half)):
            vx_m, vy_m, _ = verts[grid[r_pel_mid][s_idx]]
            verts[grid[r_pel_mid][s_idx]] = (0.45 * vx_m + 0.55 * (s_sign * 0.0250), vy_m, 0.9080)

    arm_w = 6
    arm_l_s0 = 14 - (arm_w // 2)
    arm_r_s0 = 42 - (arm_w // 2)
    arm_l_loop = _extract_grid_window_loop(grid, n_ang, r_arm_lo, r_arm_hi, arm_l_s0, arm_w)
    arm_r_loop = _extract_grid_window_loop(grid, n_ang, r_arm_lo, r_arm_hi, arm_r_s0, arm_w)

    # 3. Torso-Neck-Head Exterior Quads (Skipping Cut Windows) + Crown Cap (`MAT_SKIN = 0`)
    skipped_quads = set()
    for r in range(r_mouth_lo, r_mouth_hi):
        for k in range(mouth_width):
            skipped_quads.add((r, (mouth_s_start + k) % n_ang))
    if has_pelvic_corridor:
        for r in range(r_pel_lo, r_pel_hi):
            for k in range(pel_width):
                skipped_quads.add((r, (pel_s_start + k) % n_ang))
            for k in range(anal_width):
                skipped_quads.add((r, (anal_s_start + k) % n_ang))
    for r in range(r_arm_lo, r_arm_hi):
        for k in range(arm_w):
            skipped_quads.add((r, (arm_l_s0 + k) % n_ang))
            skipped_quads.add((r, (arm_r_s0 + k) % n_ang))

    n_rows = len(z_levels)
    for r in range(n_rows - 1):
        row0 = grid[r]
        row1 = grid[r + 1]
        for s in range(n_ang):
            if (r, s) in skipped_quads:
                continue
            sn = (s + 1) % n_ang
            faces.append((row0[s], row0[sn], row1[sn], row1[s]))
            face_mats.append(MAT_SKIN)

    crown_idx = len(verts)
    verts.append((0.0, 0.0, 1.818))
    top_row = grid[-1]
    for s in range(n_ang):
        sn = (s + 1) % n_ang
        faces.append((crown_idx, top_row[s], top_row[sn]))
        face_mats.append(MAT_SKIN)

    # 4. Oral Orifice: Concentric Lip Rings (`MAT_ORAL_LIP = 1`) + Interior Mucosa (`MAT_ORAL_MUCOSA = 2`)
    p_mouth = len(mouth_loop)
    mouth_phis = [(i - 9) * (2.0 * math.pi / float(p_mouth)) for i in range(p_mouth)]
    oral_ring_coords: List[List[Vec3]] = []
    oral_ring_mats: List[int] = []
    mouth_border_pts = [verts[idx] for idx in mouth_loop]

    ring_l1a: List[Vec3] = []
    for i, phi in enumerate(mouth_phis):
        cp, sp = math.cos(phi), math.sin(phi)
        bx, by, _bz = mouth_border_pts[i]
        lip_mid = abs(sp)
        x = bx * (1.0 - 0.14 * lip_mid) + (0.0256 * cp) * (0.14 * lip_mid)
        if sp >= 0.0:
            cupid = 1.0 - 0.12 * _gauss(cp, 0.0, 0.24) + 0.08 * _gauss(abs(cp), 0.28, 0.20)
            z = 1.6565 + 0.0086 * sp * cupid
            y = by - 0.0046 * (lip_mid ** 1.1) + 0.0012 * (1.0 - lip_mid)
        else:
            z = 1.6555 + 0.0082 * sp
            y = by - 0.0040 * (lip_mid ** 1.1) + 0.0012 * (1.0 - lip_mid)
        ring_l1a.append((x, y, z))
    oral_ring_coords.append(ring_l1a)
    oral_ring_mats.append(MAT_ORAL_LIP)

    ring_l1b: List[Vec3] = []
    for i, phi in enumerate(mouth_phis):
        cp, sp = math.cos(phi), math.sin(phi)
        bx, by, _bz = mouth_border_pts[i]
        lip_mid = abs(sp)
        x = 0.0246 * cp
        if sp >= 0.0:
            cupid = 1.0 - 0.08 * _gauss(cp, 0.0, 0.24)
            z = 1.6563 + 0.0052 * sp * cupid
            y = by - 0.0042 * (lip_mid ** 1.2) + 0.0028 * (1.0 - lip_mid)
        else:
            z = 1.6557 + 0.0050 * sp
            y = by - 0.0034 * (lip_mid ** 1.2) + 0.0028 * (1.0 - lip_mid)
        ring_l1b.append((x, y, z))
    oral_ring_coords.append(ring_l1b)
    oral_ring_mats.append(MAT_ORAL_LIP)

    ring_l2: List[Vec3] = []
    for i, phi in enumerate(mouth_phis):
        cp, sp = math.cos(phi), math.sin(phi)
        _bx, by, _bz = mouth_border_pts[i]
        lip_mid = abs(sp)
        x = 0.0235 * cp
        z = 1.6560 + 0.0024 * sp
        y = by + 0.0022 * lip_mid + 0.0048 * (1.0 - lip_mid)
        ring_l2.append((x, y, z))
    oral_ring_coords.append(ring_l2)
    oral_ring_mats.append(MAT_ORAL_LIP)

    oral_stations: Tuple[Tuple[float, float, float, float], ...] = (
        (-0.0960, 1.6558, 0.0232, 0.0092),
        (-0.0850, 1.6554, 0.0242, 0.0135),
        (-0.0710, 1.6548, 0.0248, 0.0154),
        (-0.0550, 1.6536, 0.0242, 0.0158),
        (-0.0390, 1.6512, 0.0232, 0.0154),
        (-0.0230, 1.6462, 0.0218, 0.0148),
        (-0.0110, 1.6378, 0.0204, 0.0142),
        (-0.0030, 1.6258, 0.0188, 0.0136),
        (0.0010, 1.6118, 0.0172, 0.0126),
        (0.0025, 1.5980, 0.0145, 0.0108),
    )
    for idx_st, (cy, cz, rx_o, rz_o) in enumerate(oral_stations):
        if idx_st == 0:
            dy, dz = oral_stations[1][0] - cy, oral_stations[1][1] - cz
        elif idx_st == len(oral_stations) - 1:
            dy, dz = cy - oral_stations[-2][0], cz - oral_stations[-2][1]
        else:
            dy = oral_stations[idx_st + 1][0] - oral_stations[idx_st - 1][0]
            dz = oral_stations[idx_st + 1][1] - oral_stations[idx_st - 1][1]
        tl = max(math.hypot(dy, dz), 1e-8)
        ty, tz = dy / tl, dz / tl
        ny, nz = -tz, ty
        ring_in: List[Vec3] = []
        for phi in mouth_phis:
            cp, sp = math.cos(phi), math.sin(phi)
            ring_in.append((rx_o * cp, cy + rz_o * sp * ny, cz + rz_o * sp * nz))
        oral_ring_coords.append(ring_in)
        oral_ring_mats.append(MAT_ORAL_MUCOSA)

    oral_v_start = len(verts)
    _append_extruded_loop(
        verts,
        faces,
        face_mats,
        start_loop=mouth_loop,
        ring_coords=oral_ring_coords,
        ring_mat_indices=oral_ring_mats,
        cap_center=(0.0, 0.0030, 1.5900),
        cap_mat=MAT_ORAL_MUCOSA,
        reverse_winding=False,
    )
    oral_rim_rings: List[List[int]] = [mouth_loop] + [
        list(range(oral_v_start + r_i * p_mouth, oral_v_start + (r_i + 1) * p_mouth))
        for r_i in range(3)
    ]
    oral_canal_rings: List[List[int]] = [
        list(range(oral_v_start + (3 + c_i) * p_mouth, oral_v_start + (4 + c_i) * p_mouth))
        for c_i in range(len(oral_stations))
    ]

    # 5. Vaginal & Anal Recessed Orifices (`receiver` / `dual`)
    pel_bevel_vert_ids: List[int] = []
    anal_bevel_vert_ids: List[int] = []
    vag_rim_rings: List[List[int]] = []
    vag_canal_rings: List[List[int]] = []
    vag_phis: List[float] = []
    anal_rim_rings: List[List[int]] = []
    anal_canal_rings: List[List[int]] = []
    anal_phis: List[float] = []

    if has_pelvic_corridor:
        # 5A. Anterior Vaginal Rim (`MAT_VAGINAL_RIM = 3`) + Internal Canal (`MAT_VAGINAL_CANAL = 4`)
        p_pel = len(pel_loop)  # 16 vertices
        vag_phis = [(i - 7) * (2.0 * math.pi / float(p_pel)) for i in range(p_pel)]
        pel_ring_coords: List[List[Vec3]] = []
        pel_ring_mats: List[int] = []

        # Steeper anatomical vaginal axis (~47 deg upward/inward) keeps the septum above the anal canal
        # clear of `SEPTUM_MIN_REST_MM` / `SEPTUM_MIN_DILATED_MM` (enforced by test_backlot_body_kit.py)
        pel_stations: Tuple[Tuple[float, float, float, float, int], ...] = (
            (-0.0770, 0.9180, 0.0205, 0.0205, MAT_VAGINAL_RIM),   # Outer vestibule bevel
            (-0.0720, 0.9205, 0.0145, 0.0185, MAT_VAGINAL_RIM),   # Labial rim crest
            (-0.0650, 0.9245, 0.0115, 0.0160, MAT_VAGINAL_RIM),   # Inner introitus margin
            (-0.0560, 0.9330, 0.0160, 0.0170, MAT_VAGINAL_CANAL), # Canal entry
            (-0.0450, 0.9445, 0.0190, 0.0190, MAT_VAGINAL_CANAL), # AUX_pelvis_canal_01
            (-0.0340, 0.9570, 0.0200, 0.0195, MAT_VAGINAL_CANAL),
            (-0.0220, 0.9700, 0.0200, 0.0195, MAT_VAGINAL_CANAL),
            (-0.0110, 0.9825, 0.0195, 0.0190, MAT_VAGINAL_CANAL), # AUX_pelvis_canal_01 -> 02
            (-0.0015, 0.9935, 0.0185, 0.0180, MAT_VAGINAL_CANAL),
            (0.0055, 1.0020, 0.0172, 0.0168, MAT_VAGINAL_CANAL),  # AUX_pelvis_canal_02 tail
            (0.0105, 1.0085, 0.0142, 0.0138, MAT_VAGINAL_CANAL),
        )
        for idx_st, (cy, cz, rx_p, rz_p, m_idx) in enumerate(pel_stations):
            if idx_st == 0:
                dy, dz = pel_stations[1][0] - cy, pel_stations[1][1] - cz
            elif idx_st == len(pel_stations) - 1:
                dy, dz = cy - pel_stations[-2][0], cz - pel_stations[-2][1]
            else:
                dy = pel_stations[idx_st + 1][0] - pel_stations[idx_st - 1][0]
                dz = pel_stations[idx_st + 1][1] - pel_stations[idx_st - 1][1]
            tl = max(math.hypot(dy, dz), 1e-8)
            ty, tz = dy / tl, dz / tl
            ny, nz = -tz, ty
            ring_p: List[Vec3] = []
            for phi in vag_phis:
                cp, sp = math.cos(phi), math.sin(phi)
                ring_p.append((rx_p * cp, cy + rz_p * sp * ny, cz + rz_p * sp * nz))
            pel_ring_coords.append(ring_p)
            pel_ring_mats.append(m_idx)

        pel_v_start = len(verts)
        _append_extruded_loop(
            verts,
            faces,
            face_mats,
            start_loop=pel_loop,
            ring_coords=pel_ring_coords,
            ring_mat_indices=pel_ring_mats,
            cap_center=(0.0, 0.0145, 1.0135),
            cap_mat=MAT_VAGINAL_CANAL,
            reverse_winding=False,
        )
        pel_bevel_vert_ids = list(range(pel_v_start, pel_v_start + p_pel))
        vag_rim_rings = [pel_loop] + [
            list(range(pel_v_start + r_i * p_pel, pel_v_start + (r_i + 1) * p_pel))
            for r_i in range(3)
        ]
        vag_canal_rings = [
            list(range(pel_v_start + (3 + c_i) * p_pel, pel_v_start + (4 + c_i) * p_pel))
            for c_i in range(len(pel_stations) - 3)
        ]

        # 5B. Posterior Anal Sphincter Rim (`MAT_ANAL_RIM = 5`) + Internal Canal (`MAT_ANAL_CANAL = 6`)
        p_anal = len(anal_loop)  # 16 vertices
        # Around s = 28 (+Y), i=7 is at s=28-3=25 (+X left), i=15 is at s=31 (-X right),
        # i=11 is top (r_pel_hi -> +Z), i=3 is bottom (r_pel_lo -> -Z).
        anal_phis = [(i - 7) * (2.0 * math.pi / float(p_anal)) for i in range(p_anal)]
        anal_ring_coords: List[List[Vec3]] = []
        anal_ring_mats: List[int] = []

        anal_stations: Tuple[Tuple[float, float, float, float, int], ...] = (
            (0.0870, 0.9040, 0.0170, 0.0155, MAT_ANAL_RIM),   # Outer cleft bevel
            (0.0785, 0.9042, 0.0120, 0.0115, MAT_ANAL_RIM),   # Rolled sphincter rim
            (0.0695, 0.9045, 0.0085, 0.0085, MAT_ANAL_RIM),   # Closed sphincter pinch
            (0.0595, 0.9048, 0.0110, 0.0110, MAT_ANAL_CANAL), # Anal canal entry
            (0.0475, 0.9052, 0.0145, 0.0145, MAT_ANAL_CANAL),
            (0.0350, 0.9056, 0.0165, 0.0165, MAT_ANAL_CANAL),
            (0.0225, 0.9060, 0.0172, 0.0172, MAT_ANAL_CANAL),
            (0.0110, 0.9064, 0.0160, 0.0160, MAT_ANAL_CANAL),
            (0.0020, 0.9068, 0.0135, 0.0135, MAT_ANAL_CANAL),
        )
        for idx_st, (cy, cz, rx_a, rz_a, m_idx) in enumerate(anal_stations):
            if idx_st == 0:
                dy, dz = anal_stations[1][0] - cy, anal_stations[1][1] - cz
            elif idx_st == len(anal_stations) - 1:
                dy, dz = cy - anal_stations[-2][0], cz - anal_stations[-2][1]
            else:
                dy = anal_stations[idx_st + 1][0] - anal_stations[idx_st - 1][0]
                dz = anal_stations[idx_st + 1][1] - anal_stations[idx_st - 1][1]
            tl = max(math.hypot(dy, dz), 1e-8)
            ty, tz = dy / tl, dz / tl  # inward direction (~(0, -1, 0))
            # Perpendicular up axis (~(0, 0, +1)): (-tz, ty) would point -Z when ty=-1! So use (tz, -ty).
            ny, nz = tz, -ty
            ring_a: List[Vec3] = []
            for phi in anal_phis:
                cp, sp = math.cos(phi), math.sin(phi)
                ring_a.append((rx_a * cp, cy + rz_a * sp * ny, cz + rz_a * sp * nz))
            anal_ring_coords.append(ring_a)
            anal_ring_mats.append(m_idx)

        anal_v_start = len(verts)
        _append_extruded_loop(
            verts,
            faces,
            face_mats,
            start_loop=anal_loop,
            ring_coords=anal_ring_coords,
            ring_mat_indices=anal_ring_mats,
            cap_center=(0.0, -0.0030, 0.9070),
            cap_mat=MAT_ANAL_CANAL,
            reverse_winding=False,
        )
        anal_bevel_vert_ids = list(range(anal_v_start, anal_v_start + p_anal))
        anal_rim_rings = [anal_loop] + [
            list(range(anal_v_start + r_i * p_anal, anal_v_start + (r_i + 1) * p_anal))
            for r_i in range(3)
        ]
        anal_canal_rings = [
            list(range(anal_v_start + (3 + c_i) * p_anal, anal_v_start + (4 + c_i) * p_anal))
            for c_i in range(len(anal_stations) - 3)
        ]

    # 6. Topologically Stitched Left & Right Arms + Sculpted Mitten Hands (`MAT_LIMBS = 7`)
    arm_stations: Tuple[Tuple[float, float, float, float, float, float, float], ...] = (
        (0.184, 0.000, 1.466, 0.052, 0.051, 0.38, 0.00),
        (0.205, 0.000, 1.464, 0.050, 0.050, 0.78, 0.00),
        (0.245, 0.000, 1.458, 0.047, 0.048, 1.00, 0.00),
        (0.305, 0.000, 1.450, 0.045, 0.047, 1.00, 0.00),
        (0.375, 0.000, 1.440, 0.042, 0.043, 1.00, 0.00),
        (0.440, 0.000, 1.430, 0.039, 0.040, 1.00, 0.00),
        (0.505, -0.006, 1.422, 0.041, 0.040, 1.00, 0.00),
        (0.575, -0.012, 1.412, 0.035, 0.033, 1.00, 0.00),
        (0.635, -0.017, 1.404, 0.030, 0.025, 1.00, 0.00),
        (0.680, -0.020, 1.400, 0.029, 0.021, 1.00, 0.00),
        (0.715, -0.022, 1.398, 0.038, 0.016, 1.00, 0.65),
        (0.750, -0.024, 1.395, 0.042, 0.014, 1.00, 1.00),
        (0.778, -0.022, 1.391, 0.038, 0.012, 1.00, 0.35),
        (0.805, -0.020, 1.384, 0.031, 0.010, 1.00, 0.00),
        (0.826, -0.019, 1.377, 0.021, 0.007, 1.00, 0.00),
    )
    shoulder_collar_verts: List[int] = []
    for sign, start_loop in ((1.0, arm_l_loop), (-1.0, arm_r_loop)):
        p_arm = len(start_loop)
        socket_pts = [verts[idx] for idx in start_loop]
        arm_rings: List[List[Vec3]] = []
        for x_abs, cy, cz, ry, rz, blend, thumb_w in arm_stations:
            ring_a: List[Vec3] = []
            for i in range(p_arm):
                ang = (i - 8) * (2.0 * math.pi / float(p_arm))
                ca, sa = math.cos(ang), math.sin(ang)
                y_dir = sign * ca
                palm_flat = 1.0 + (0.08 if x_abs > 0.69 else 0.0) * (ca * ca * sa * sa) * 4.0
                y_off = ry * y_dir * palm_flat
                z_off = rz * sa * palm_flat
                if thumb_w > 0.0 and y_dir < -0.25:
                    t_lobe = ((-y_dir - 0.25) / 0.75) ** 1.4
                    y_off -= 0.019 * thumb_w * t_lobe
                    z_off -= 0.006 * thumb_w * t_lobe
                if x_abs > 0.75:
                    z_off -= 0.003 * (ca * ca)

                target_pt = (sign * x_abs, cy + y_off, cz + z_off)
                if blend < 1.0:
                    sp = socket_pts[i]
                    pt = (
                        sp[0] * (1.0 - blend) + target_pt[0] * blend,
                        sp[1] * (1.0 - blend) + target_pt[1] * blend,
                        sp[2] * (1.0 - blend) + target_pt[2] * blend,
                    )
                else:
                    pt = target_pt
                ring_a.append(pt)
            arm_rings.append(ring_a)

        arm_v_start = len(verts)
        _append_extruded_loop(
            verts,
            faces,
            face_mats,
            start_loop=start_loop,
            ring_coords=arm_rings,
            ring_mat_indices=[MAT_LIMBS] * len(arm_rings),
            cap_center=(sign * 0.836, -0.018, 1.373),
            cap_mat=MAT_LIMBS,
            reverse_winding=False,
        )
        shoulder_collar_verts.extend(start_loop)
        shoulder_collar_verts.extend(range(arm_v_start, arm_v_start + p_arm))

    # 7. Seamless Perineal Crotch Bridge (`MAT_SKIN = 0`) -> Stitched Legs & Flat Feet (`MAT_LIMBS = 7`)
    hip_row = grid[0]
    p_front_c, p_front_l = verts[hip_row[0]], verts[hip_row[1]]
    p_back_c, p_back_l = verts[hip_row[28]], verts[hip_row[27]]

    bridge_rows: List[Tuple[int, int, int]] = [(hip_row[n_ang - 1], hip_row[0], hip_row[1])]
    bridge_inner_verts: List[int] = []
    for frac in (0.25, 0.50, 0.75):
        arch_z = 0.880 - 0.018 * math.sin(frac * math.pi)
        y_mid = p_front_c[1] * (1.0 - frac) + p_back_c[1] * frac
        x_side = 0.0180 + 0.0025 * math.sin(frac * math.pi)
        y_side = (p_front_l[1] * (1.0 - frac) + p_back_l[1] * frac) * 0.5 + y_mid * 0.5
        z_side = arch_z + 0.003
        idx_r = len(verts)
        verts.append((-x_side, y_side, z_side))
        idx_c = len(verts)
        verts.append((0.0, y_mid, arch_z))
        idx_l = len(verts)
        verts.append((x_side, y_side, z_side))
        bridge_rows.append((idx_r, idx_c, idx_l))
        bridge_inner_verts.extend((idx_r, idx_c, idx_l))
    bridge_rows.append((hip_row[29], hip_row[28], hip_row[27]))

    for b in range(len(bridge_rows) - 1):
        r0_b, r1_b = bridge_rows[b], bridge_rows[b + 1]
        faces.append((r0_b[0], r1_b[0], r1_b[1], r0_b[1]))
        face_mats.append(MAT_SKIN)
        faces.append((r0_b[1], r1_b[1], r1_b[2], r0_b[2]))
        face_mats.append(MAT_SKIN)

    leg_l_start: List[int] = [hip_row[s] for s in range(1, 28)] + [
        bridge_rows[3][2],
        bridge_rows[2][2],
        bridge_rows[1][2],
    ]
    leg_r_start: List[int] = [hip_row[s] for s in range(29, n_ang)] + [
        bridge_rows[1][0],
        bridge_rows[2][0],
        bridge_rows[3][0],
    ]
    n_leg = len(leg_l_start)

    l_pts0 = [verts[idx] for idx in leg_l_start]
    raw_th = [math.atan2(p[1] - 0.0, p[0] - 0.102) for p in l_pts0]
    th_unwrapped: List[float] = [raw_th[0]]
    for k in range(1, n_leg):
        a = raw_th[k]
        while a <= th_unwrapped[-1] - 1e-6:
            a += 2.0 * math.pi
        th_unwrapped.append(a)
    th_uniform = [th_unwrapped[0] + 2.0 * math.pi * (k / float(n_leg)) for k in range(n_leg)]

    leg_stations: Tuple[Tuple[float, float, float, float, float, float, float, float, float, bool], ...] = (
        (0.101, 0.006, 0.860, 0.077, 0.076, 0.096, 0.00, 0.32, 0.18, False),
        (0.102, 0.004, 0.832, 0.077, 0.077, 0.091, 0.00, 0.68, 0.48, False),
        (0.102, 0.001, 0.795, 0.076, 0.076, 0.084, 0.00, 0.94, 0.78, False),
        (0.102, -0.002, 0.742, 0.073, 0.074, 0.076, 0.00, 1.00, 0.95, False),
        (0.101, -0.005, 0.680, 0.067, 0.069, 0.069, 0.00, 1.00, 1.00, False),
        (0.101, -0.008, 0.600, 0.059, 0.061, 0.059, 0.00, 1.00, 1.00, False),
        (0.100, -0.010, 0.500, 0.052, 0.054, 0.050, 0.00, 1.00, 1.00, False),
        (0.100, -0.004, 0.425, 0.049, 0.048, 0.052, 0.00, 1.00, 1.00, False),
        (0.100, 0.005, 0.345, 0.052, 0.045, 0.060, 0.00, 1.00, 1.00, False),
        (0.100, 0.008, 0.250, 0.044, 0.042, 0.051, 0.00, 1.00, 1.00, False),
        (0.100, 0.009, 0.160, 0.036, 0.038, 0.042, 0.00, 1.00, 1.00, False),
        (0.100, 0.010, 0.088, 0.035, 0.040, 0.040, 0.00, 1.00, 1.00, False),
        (0.100, 0.012, 0.056, 0.036, 0.038, 0.042, 0.36, 1.00, 1.00, True),
        (0.100, -0.008, 0.036, 0.037, 0.034, 0.038, 0.90, 1.00, 1.00, True),
        (0.100, -0.045, 0.030, 0.039, 0.030, 0.032, 1.38, 1.00, 1.00, True),
        (0.100, -0.092, 0.024, 0.043, 0.024, 0.025, 1.5708, 1.00, 1.00, True),
        (0.100, -0.130, 0.019, 0.042, 0.019, 0.020, 1.5708, 1.00, 1.00, True),
        (0.100, -0.154, 0.015, 0.033, 0.015, 0.016, 1.5708, 1.00, 1.00, True),
        (0.100, -0.166, 0.012, 0.019, 0.011, 0.012, 1.5708, 1.00, 1.00, True),
    )

    left_leg_rings: List[List[Vec3]] = []
    for cx, cy, cz, rx_l, ry_ant_l, ry_post_l, beta, p_blend, a_blend, clamp_sole in leg_stations:
        cb, sb = math.cos(beta), math.sin(beta)
        ring_l: List[Vec3] = []
        for k in range(n_leg):
            th = th_unwrapped[k] * (1.0 - a_blend) + th_uniform[k] * a_blend
            ct, st = math.cos(th), math.sin(th)
            rad_b = ry_post_l if st >= 0.0 else ry_ant_l
            px = cx + rx_l * ct
            py = cy + rad_b * st * cb
            pz = cz - rad_b * st * sb
            if clamp_sole:
                if pz < 0.0:
                    pz = 0.0
                elif beta >= 1.3 and st > 0.35:
                    sole_pull = _smoothstep(0.35, 0.72, st)
                    pz = pz * (1.0 - sole_pull)
            if p_blend < 1.0:
                p0 = l_pts0[k]
                px = p0[0] * (1.0 - p_blend) + px * p_blend
                py = p0[1] * (1.0 - p_blend) + py * p_blend
                pz = p0[2] * (1.0 - p_blend) + pz * p_blend
            ring_l.append((px, py, pz))
        left_leg_rings.append(ring_l)

    right_leg_rings: List[List[Vec3]] = []
    for ring_l in left_leg_rings:
        ring_r: List[Vec3] = []
        for j in range(n_leg):
            mx, my, mz = ring_l[(26 - j) % n_leg]
            ring_r.append((-mx, my, mz))
        right_leg_rings.append(ring_r)

    leg_l_vstart = len(verts)
    _append_extruded_loop(
        verts,
        faces,
        face_mats,
        start_loop=leg_l_start,
        ring_coords=left_leg_rings,
        ring_mat_indices=[MAT_LIMBS] * len(left_leg_rings),
        cap_center=(0.100, -0.171, 0.010),
        cap_mat=MAT_LIMBS,
        reverse_winding=True,
    )
    leg_r_vstart = len(verts)
    _append_extruded_loop(
        verts,
        faces,
        face_mats,
        start_loop=leg_r_start,
        ring_coords=right_leg_rings,
        ring_mat_indices=[MAT_LIMBS] * len(right_leg_rings),
        cap_center=(-0.100, -0.171, 0.010),
        cap_mat=MAT_LIMBS,
        reverse_winding=True,
    )

    # 7b. Targeted Shrink-Free Taubin Smoothing on Seam Collars
    hip_smooth_set: List[int] = (
        list(hip_row)
        + bridge_inner_verts
        + list(range(leg_l_vstart, leg_l_vstart + 2 * n_leg))
        + list(range(leg_r_vstart, leg_r_vstart + 2 * n_leg))
    )
    _smooth_vertex_subset(verts, faces, hip_smooth_set, iterations=4, lam=0.45, mu=-0.36)

    shoulder_smooth_set = list(shoulder_collar_verts)
    for r in range(max(0, r_arm_lo - 1), min(n_rows, r_arm_hi + 2)):
        for s_off in (-1, arm_w + 1):
            shoulder_smooth_set.append(grid[r][(arm_l_s0 + s_off) % n_ang])
            shoulder_smooth_set.append(grid[r][(arm_r_s0 + s_off) % n_ang])
    _smooth_vertex_subset(verts, faces, shoulder_smooth_set, iterations=3, lam=0.40, mu=-0.32)

    mouth_surround: List[int] = []
    for r in (r_mouth_lo - 1, r_mouth_lo, r_mouth_mid, r_mouth_hi, r_mouth_hi + 1):
        for k in (-mouth_s_half - 1, -mouth_s_half, mouth_s_half, mouth_s_half + 1):
            mouth_surround.append(grid[r][k % n_ang])
    _smooth_vertex_subset(verts, faces, mouth_surround, iterations=3, lam=0.38, mu=-0.30)

    if has_pelvic_corridor:
        pel_surround: List[int] = list(pel_loop) + pel_bevel_vert_ids
        for r in (0, r_pel_lo, r_pel_mid, r_pel_hi, r_pel_hi + 1):
            for k in (-pel_s_half - 2, -pel_s_half - 1, pel_s_half + 1, pel_s_half + 2):
                pel_surround.append(grid[r][k % n_ang])
        _smooth_vertex_subset(verts, faces, pel_surround, iterations=3, lam=0.42, mu=-0.34)

        anal_surround: List[int] = list(anal_loop) + anal_bevel_vert_ids
        for r in (0, r_pel_lo, r_pel_mid, r_pel_hi, r_pel_hi + 1):
            for k in (-anal_s_half - 2, -anal_s_half - 1, anal_s_half + 1, anal_s_half + 2):
                anal_surround.append(grid[r][(28 + k) % n_ang])
        _smooth_vertex_subset(verts, faces, anal_surround, iterations=3, lam=0.42, mu=-0.34)

    # 8. Optional 3-Segment Articulated Probe (`AUX_genital_01/02/03`)
    if has_probe:
        probe_face_start = len(faces)
        _add_capsule_limb(
            verts,
            faces,
            [
                ((0.0, -0.098, 0.948), 0.0225),
                ((0.0, -0.153, 0.954), 0.0200),
                ((0.0, -0.200, 0.960), 0.0185),
                ((0.0, -0.244, 0.966), 0.0165),
            ],
            radial_segs=16,
            subdivs_per_seg=4,
        )
        face_mats.extend([MAT_SKIN] * (len(faces) - probe_face_start))

    # Compact away unreferenced vertices inside cut window interiors and remap orifice ring indices.
    used_indices = sorted({idx for f in faces for idx in f})
    remap = {old_idx: new_idx for new_idx, old_idx in enumerate(used_indices)}
    compact_verts = [verts[idx] for idx in used_indices]
    compact_faces = [tuple(remap[idx] for idx in f) for f in faces]

    def _remap_rings(rings: Sequence[Sequence[int]]) -> List[List[int]]:
        return [[remap[idx] for idx in r if idx in remap] for r in rings]

    topo = {
        "oral_rim_rings": _remap_rings(oral_rim_rings),
        "oral_canal_rings": _remap_rings(oral_canal_rings),
        "mouth_phis": mouth_phis,
        "vag_rim_rings": _remap_rings(vag_rim_rings),
        "vag_canal_rings": _remap_rings(vag_canal_rings),
        "vag_phis": vag_phis,
        "anal_rim_rings": _remap_rings(anal_rim_rings),
        "anal_canal_rings": _remap_rings(anal_canal_rings),
        "anal_phis": anal_phis,
    }
    return (compact_verts, compact_faces, face_mats, topo)


def generate_mannequin_with_morphs(
    variant: str = "receiver",
    include_probe: Optional[bool] = None,
    calibration: Optional[Dict[str, Any]] = None,
) -> Tuple[List[Vec3], List[Tuple[int, ...]], List[int], Dict[str, List[Tuple[int, Vec3, Vec3]]]]:
    """Generate the 3-orifice watertight anatomical mannequin mesh + materials + all 15 sparse morphs."""
    verts, faces, face_mats, topo = _build_mannequin_geometry(
        variant=variant, include_probe=include_probe
    )
    if calibration is not None:
        inc_p = (str(variant or "receiver").strip().lower() in ("initiator", "dual")) if include_probe is None else bool(include_probe)
        verts = calibrate_template_mesh(verts, calibration, include_probe_chain=inc_p)
    morphs = _compute_morph_targets_from_topology(verts, faces, topo)
    return (verts, faces, face_mats, morphs)


def generate_mannequin_mesh_with_materials(
    variant: str = "receiver",
    include_probe: Optional[bool] = None,
) -> Tuple[List[Vec3], List[Tuple[int, ...]], List[int]]:
    """Generate a watertight, seamlessly sculpted 3-orifice anatomical mannequin mesh + per-face material IDs.

    Material slots (`0..7`):
    - `0`: exterior matte studio clay skin,
    - `1`: oral lip ring vermilion,
    - `2`: oral interior mucosa,
    - `3`: anterior vaginal rim,
    - `4`: vaginal internal canal,
    - `5`: posterior anal sphincter rim,
    - `6`: anal internal canal,
    - `7`: limbs (arms, hands, legs, feet).
    """
    verts, faces, face_mats, _topo = _build_mannequin_geometry(
        variant=variant, include_probe=include_probe
    )
    return (verts, faces, face_mats)


def generate_mannequin_mesh_data(
    variant: str = "receiver",
    include_probe: Optional[bool] = None,
) -> Tuple[List[Vec3], List[Tuple[int, ...]]]:
    """Generate a clean, non-explicit, watertight high-resolution anatomical mannequin mesh.

    Variants:
    - `"receiver"`: includes recessed oral cavity + recessed pelvic corridor & canal (no probe).
    - `"initiator"`: includes recessed oral cavity + 3-segment articulated probe geometry.
    - `"dual"`: includes oral cavity, pelvic corridor recess, AND 3-segment probe (ideal for
      verifying ALL 24 Tier 1 helper bones on a single test mannequin!).
    """
    verts, faces, _face_mats = generate_mannequin_mesh_with_materials(
        variant=variant, include_probe=include_probe
    )
    return (verts, faces)


# ---------------------------------------------------------------------------
# Rectovaginal Septum Clearance Measurement & Fail-Closed Check
# ---------------------------------------------------------------------------
class SeptumClearanceError(RuntimeError):
    """The rectovaginal septum is thinner than the contract minimum, or could not be measured."""


def septum_canal_vertex_ids(
    faces: Sequence[Sequence[int]],
    face_mats: Sequence[int],
) -> Tuple[List[int], List[int]]:
    """Sorted vertex ids of the vaginal and anal canal surfaces, taken from per-face material ids."""
    vag_ids = {vi for f, m in zip(faces, face_mats) if m == MAT_VAGINAL_CANAL for vi in f}
    anal_ids = {vi for f, m in zip(faces, face_mats) if m == MAT_ANAL_CANAL for vi in f}
    return (sorted(vag_ids), sorted(anal_ids))


def measure_septum_clearance_mm(
    positions: Any,
    vag_ids: Sequence[int],
    anal_ids: Sequence[int],
    morph_deltas: Optional[Any] = None,
) -> Tuple[Optional[float], Optional[float]]:
    """Measure the rectovaginal septum as `(rest_mm, dilated_mm)`.

    Each value is the smallest distance between any vaginal canal vertex and any anal canal
    vertex of the unposed mesh: `rest_mm` with all morphs at `0.0`, `dilated_mm` with every morph
    in `SEPTUM_DILATION_MORPHS` at `1.0` simultaneously.

    - `positions`: rest positions in meters, indexable by vertex id (list or dict).
    - `morph_deltas`: morph name -> iterable of `(vertex_id, (dx, dy, dz), ...)` entries.

    A value that cannot be measured is returned as `None` (never as a passing number):
    `(None, None)` when either canal has no vertices, and `dilated_mm = None` when
    `morph_deltas` is missing any of `SEPTUM_DILATION_MORPHS`. `assert_septum_clearance` treats
    `None` as a failure.
    """
    if not vag_ids or not anal_ids:
        return (None, None)

    def _min_distance_mm(pos: Any) -> float:
        anal_pts = [pos[ai] for ai in anal_ids]
        best = min(math.dist(pos[vi], a) for vi in vag_ids for a in anal_pts)
        return best * 1000.0

    rest_pos = {i: tuple(float(c) for c in positions[i]) for i in (*vag_ids, *anal_ids)}
    rest_mm = _min_distance_mm(rest_pos)

    if morph_deltas is None or any(name not in morph_deltas for name in SEPTUM_DILATION_MORPHS):
        return (rest_mm, None)
    dilated_pos = {i: list(p) for i, p in rest_pos.items()}
    for name in SEPTUM_DILATION_MORPHS:
        for entry in morph_deltas[name]:
            target = dilated_pos.get(entry[0])
            if target is not None:
                dpos = entry[1]
                target[0] += float(dpos[0])
                target[1] += float(dpos[1])
                target[2] += float(dpos[2])
    return (rest_mm, _min_distance_mm(dilated_pos))


def assert_septum_clearance(
    label: str,
    rest_mm: Optional[float],
    dilated_mm: Optional[float],
) -> None:
    """Raise `SeptumClearanceError` unless both septum measurements meet the contract minimums.

    Fails closed: a missing (`None`) or non-finite measurement is an error, not a skip. Call this
    only for bodies that have both canals; a body without them has no septum to check.
    """
    checks = (
        ("rest", rest_mm, SEPTUM_MIN_REST_MM),
        ("dilated", dilated_mm, SEPTUM_MIN_DILATED_MM),
    )
    for pose, measured_mm, minimum_mm in checks:
        if measured_mm is None or not math.isfinite(measured_mm):
            raise SeptumClearanceError(
                f"{label} {pose} rectovaginal septum could not be measured "
                f"(canal vertices or dilation morphs {SEPTUM_DILATION_MORPHS} missing); "
                f"the check requires >= {minimum_mm:.1f} mm and does not pass unmeasured bodies"
            )
        if measured_mm < minimum_mm:
            raise SeptumClearanceError(
                f"{label} {pose} rectovaginal septum too thin: "
                f"{measured_mm:.2f} mm < {minimum_mm:.1f} mm"
            )


# ---------------------------------------------------------------------------
# 1-Click `.bsdf` v1 Binary Local SDF Baker (exact Rust LocalSdfGrid compatibility)
# ---------------------------------------------------------------------------
def _rust_round_i8(val: float) -> int:
    """Exact mirror of Rust `(dist_m / voxel_m).round().clamp(-127.0, 127.0) as i8`."""
    if math.isnan(val):
        return 0
    if math.isinf(val):
        return 127 if val > 0.0 else -127
    # Rust f32::round() rounds half-way cases away from 0.0
    rounded = int(math.copysign(math.floor(abs(val) + 0.5), val))
    if rounded < -127:
        return -127
    if rounded > 127:
        return 127
    return rounded


def bake_bsdf_bytes(
    dims: Tuple[int, int, int],
    voxel_size_mm: float,
    origin_local: Vec3,
    parent_bone_id: int,
    sdf_fn: Callable[[Vec3], float],
    flags: int = 0,
) -> bytes:
    """Bake a `.bsdf` v1 binary buffer bit-exact with `crates/backlot-stage/src/local_sdf.rs`."""
    dx, dy, dz = int(dims[0]), int(dims[1]), int(dims[2])
    if not all(BSDF_MIN_DIM <= d <= BSDF_MAX_DIM for d in (dx, dy, dz)):
        raise ValueError(f"invalid .bsdf dims {dims}: each axis must be in {BSDF_MIN_DIM}..={BSDF_MAX_DIM}")
    vsize = float(voxel_size_mm)
    if not math.isfinite(vsize) or not (BSDF_MIN_VOXEL_SIZE_MM <= vsize <= BSDF_MAX_VOXEL_SIZE_MM):
        raise ValueError(
            f"invalid voxel_size_mm {voxel_size_mm}: must be finite in {BSDF_MIN_VOXEL_SIZE_MM}..={BSDF_MAX_VOXEL_SIZE_MM}"
        )
    ox, oy, oz = float(origin_local[0]), float(origin_local[1]), float(origin_local[2])
    if not all(math.isfinite(c) for c in (ox, oy, oz)):
        raise ValueError(f"non-finite origin_local {origin_local}")
    if not (0 <= int(parent_bone_id) <= 0xFFFF):
        raise ValueError(f"parent_bone_id {parent_bone_id} out of u16 range")

    header = BSDF_HEADER_STRUCT.pack(
        BSDF_MAGIC,
        BSDF_VERSION,
        int(flags) & 0xFFFF,
        dx,
        dy,
        dz,
        0,  # reserved u8
        int(parent_bone_id) & 0xFFFF,
        0,  # reserved2 u16
        vsize,
        ox,
        oy,
        oz,
    )

    voxel_m = vsize * 0.001
    voxels = bytearray(dx * dy * dz)
    idx = 0
    for z in range(dz):
        pz = oz + z * voxel_m
        for y in range(dy):
            py = oy + y * voxel_m
            for x in range(dx):
                px = ox + x * voxel_m
                dist_m = float(sdf_fn((px, py, pz)))
                q = _rust_round_i8(dist_m / voxel_m)
                voxels[idx] = q & 0xFF
                idx += 1

    payload = header + bytes(voxels)
    checksum = fnv1a_64(payload)
    return payload + struct.pack("<Q", checksum)


def decode_bsdf_bytes(data: bytes) -> Dict[str, Any]:
    """Decode & validate a `.bsdf` v1 binary buffer (mirror of `LocalSdfGrid::from_bytes`)."""
    if len(data) < BSDF_HEADER_BYTES + BSDF_TRAILER_BYTES:
        raise ValueError("buffer too short for .bsdf header and trailer")
    (
        magic,
        version,
        flags,
        dx,
        dy,
        dz,
        _res1,
        parent_bone_id,
        _res2,
        voxel_size_mm,
        ox,
        oy,
        oz,
    ) = BSDF_HEADER_STRUCT.unpack_from(data, 0)
    if magic != BSDF_MAGIC:
        raise ValueError(f"bad .bsdf magic: {magic!r}")
    if version != BSDF_VERSION:
        raise ValueError(f"unsupported .bsdf version: {version}")
    if not all(BSDF_MIN_DIM <= d <= BSDF_MAX_DIM for d in (dx, dy, dz)):
        raise ValueError(f"invalid .bsdf dims: {(dx, dy, dz)}")
    if not math.isfinite(voxel_size_mm) or not (
        BSDF_MIN_VOXEL_SIZE_MM <= voxel_size_mm <= BSDF_MAX_VOXEL_SIZE_MM
    ):
        raise ValueError(f"invalid voxel_size_mm: {voxel_size_mm}")
    if not all(math.isfinite(c) for c in (ox, oy, oz)):
        raise ValueError("non-finite origin_local")

    payload_end = BSDF_HEADER_BYTES + dx * dy * dz
    if len(data) != payload_end + BSDF_TRAILER_BYTES:
        raise ValueError(f"size mismatch: expected {payload_end + BSDF_TRAILER_BYTES}, got {len(data)}")

    expected_crc = fnv1a_64(data[:payload_end])
    (stored_crc,) = struct.unpack_from("<Q", data, payload_end)
    if expected_crc != stored_crc:
        raise ValueError(f"checksum mismatch: expected 0x{expected_crc:016x}, got 0x{stored_crc:016x}")

    voxels = list(struct.unpack_from(f"<{dx * dy * dz}b", data, BSDF_HEADER_BYTES))
    return {
        "version": version,
        "flags": flags,
        "dims": (dx, dy, dz),
        "parent_bone_id": parent_bone_id,
        "voxel_size_mm": voxel_size_mm,
        "origin_local": (ox, oy, oz),
        "voxels": voxels,
        "checksum": stored_crc,
    }


def _analytical_corridor_sdf(
    pos_local: Vec3,
    entry_local: Vec3,
    inward_dir: Vec3,
    depth_m: float,
    entry_radius_m: float,
    canal_radius_m: float,
) -> float:
    """Smooth analytical signed distance for a recessed anatomical corridor cavity in bone-local space.

    Convention matching `LocalSdfGrid`:
    - Negative inside solid surrounding tissue wall,
    - Zero on the cavity lumen surface,
    - Positive inside the open corridor lumen (and open air in front of the entry).
    """
    d_len = max(_v_len(inward_dir), 1e-6)
    ax = _v_scale(inward_dir, 1.0 / d_len)
    rel = _v_sub(pos_local, entry_local)
    s = _v_dot(rel, ax)
    perp = _v_sub(rel, _v_scale(ax, s))
    radial = _v_len(perp)

    # Smooth tapered radius along corridor depth `s in [0, depth_m]`
    u = max(0.0, min(1.0, s / max(depth_m, 1e-4)))
    rad = entry_radius_m * (1.0 - u) + canal_radius_m * u

    if s < 0.0:
        # In front of entry aperture: positive open-air distance outside the surrounding tissue face.
        # Near the rim (`radial > entry_radius_m`), distance transitions smoothly to the front tissue plane.
        if radial <= entry_radius_m:
            return min(entry_radius_m - radial, math.hypot(-s, max(0.0, radial - entry_radius_m))) + (-s) * 0.5
        return -s - 0.004 * _smoothstep(entry_radius_m, entry_radius_m + 0.03, radial)
    if s <= depth_m:
        # Inside cylindrical corridor depth: positive inside lumen (`radial < rad`), negative in tissue wall.
        wall_dist = rad - radial
        end_dist = depth_m - s
        return min(wall_dist, end_dist)
    # Beyond closed bottom of canal: negative (inside solid tissue).
    return -math.hypot(s - depth_m, max(0.0, radial - canal_radius_m))


def corridor_frames(calibration: Optional[Dict[str, Any]] = None) -> Dict[str, Dict[str, Any]]:
    """Oral, vaginal, pelvic, and anal corridor frames in parent-bone-local space (`entry`, unit `inward`, `pitch_deg`).

    Uses the template defaults unless a live rig calibration supplies `face.mouth_center` /
    `pelvis.corridor_entry` landmarks (engine-true entry + inward axis).
    """
    oral_entry, oral_inward = _TEMPLATE_ORAL_ENTRY_LOCAL, _TEMPLATE_ORAL_INWARD
    pel_entry, pel_inward = _TEMPLATE_PELVIC_ENTRY_LOCAL, _TEMPLATE_PELVIC_INWARD
    pel_pitch = _TEMPLATE_PELVIC_PITCH_DEG
    vag_entry, vag_inward = _TEMPLATE_VAGINAL_ENTRY_LOCAL, _TEMPLATE_VAGINAL_INWARD
    vag_pitch = _TEMPLATE_VAGINAL_PITCH_DEG
    anal_entry, anal_inward = _TEMPLATE_ANAL_ENTRY_LOCAL, _TEMPLATE_ANAL_INWARD
    anal_pitch = _TEMPLATE_ANAL_PITCH_DEG
    oral_center, pel_center = _TEMPLATE_ORAL_CENTER_LOCAL, _TEMPLATE_PELVIC_CENTER_LOCAL
    vag_center, anal_center = _TEMPLATE_VAGINAL_CENTER_LOCAL, _TEMPLATE_ANAL_CENTER_LOCAL

    def _unit(v: Vec3) -> Vec3:
        n = max(_v_len(v), 1e-6)
        return (v[0] / n, v[1] / n, v[2] / n)

    if calibration is not None:
        # Keep the template's entry->grid-center distance, re-aimed along the engine-true inward axis.
        oral_reach = _v_len(_v_sub(_TEMPLATE_ORAL_CENTER_LOCAL, _TEMPLATE_ORAL_ENTRY_LOCAL))
        pel_reach = _v_len(_v_sub(_TEMPLATE_PELVIC_CENTER_LOCAL, _TEMPLATE_PELVIC_ENTRY_LOCAL))
        vag_reach = _v_len(_v_sub(_TEMPLATE_VAGINAL_CENTER_LOCAL, _TEMPLATE_VAGINAL_ENTRY_LOCAL))
        oral = _calibrated_corridor_frame(calibration, _MOUTH_LANDMARK_ID)
        if oral is not None:
            oral_entry, oral_inward = oral[0], _unit(oral[1])
            oral_center = _v_add(oral_entry, _v_scale(oral_inward, oral_reach))
        pel = _calibrated_corridor_frame(calibration, _CORRIDOR_LANDMARK_ID)
        if pel is not None:
            pel_entry, pel_inward = pel[0], _unit(pel[1])
            pel_center = _v_add(pel_entry, _v_scale(pel_inward, pel_reach))
            pel_pitch = round(math.degrees(math.atan2(pel_inward[2], max(abs(pel_inward[1]), 1e-6))), 1)
            vag_entry, vag_inward = pel_entry, pel_inward
            vag_center = _v_add(vag_entry, _v_scale(vag_inward, vag_reach))
            vag_pitch = pel_pitch
        anal = _calibrated_corridor_frame(calibration, "pelvis.anal_entry")
        if anal is not None:
            anal_reach = _v_len(_v_sub(_TEMPLATE_ANAL_CENTER_LOCAL, _TEMPLATE_ANAL_ENTRY_LOCAL))
            anal_entry, anal_inward = anal[0], _unit(anal[1])
            anal_center = _v_add(anal_entry, _v_scale(anal_inward, anal_reach))
            anal_pitch = round(math.degrees(math.atan2(anal_inward[2], max(abs(anal_inward[1]), 1e-6))), 1)

    return {
        "oral": {"entry": oral_entry, "inward": oral_inward, "center": oral_center, "pitch_deg": 0.0},
        "pelvic": {"entry": pel_entry, "inward": pel_inward, "center": pel_center, "pitch_deg": pel_pitch},
        "vaginal": {"entry": vag_entry, "inward": vag_inward, "center": vag_center, "pitch_deg": vag_pitch},
        "anal": {"entry": anal_entry, "inward": anal_inward, "center": anal_center, "pitch_deg": anal_pitch},
    }


def _bake_corridor_bsdf_entry(
    out_path: Path,
    rel_path: str,
    parent_bone: str,
    dims: Tuple[int, int, int],
    voxel_size_mm: float,
    entry_local: Vec3,
    inward_dir: Vec3,
    center_local: Vec3,
    depth_m: float,
    entry_radius_m: float,
    canal_radius_m: float,
) -> Dict[str, Any]:
    dx, dy, dz = dims
    half_x = 0.5 * (dx - 1) * voxel_size_mm * 0.001
    half_y = 0.5 * (dy - 1) * voxel_size_mm * 0.001
    half_z = 0.5 * (dz - 1) * voxel_size_mm * 0.001
    origin = (center_local[0] - half_x, center_local[1] - half_y, center_local[2] - half_z)
    parent_bone_id = RAGE9_BIPED_V1_BONE_IDS[parent_bone]
    raw = bake_bsdf_bytes(
        dims=dims,
        voxel_size_mm=voxel_size_mm,
        origin_local=origin,
        parent_bone_id=parent_bone_id,
        sdf_fn=lambda p: _analytical_corridor_sdf(
            pos_local=p,
            entry_local=entry_local,
            inward_dir=inward_dir,
            depth_m=depth_m,
            entry_radius_m=entry_radius_m,
            canal_radius_m=canal_radius_m,
        ),
    )
    out_path.write_bytes(raw)
    return {
        "rel_path": rel_path,
        "abs_path": str(out_path),
        "bytes": len(raw),
        "parent_bone": parent_bone,
        "parent_bone_id": parent_bone_id,
        "dims": list(dims),
        "voxel_size_mm": voxel_size_mm,
        "entry_local": list(entry_local),
        "checksum_hex": f"0x{decode_bsdf_bytes(raw)['checksum']:016x}",
    }


def bake_standard_corridor_bsdfs(
    out_sdfs_dir: Path,
    dims: Tuple[int, int, int] = (16, 16, 16),
    voxel_size_mm: float = 8.0,
    calibration: Optional[Dict[str, Any]] = None,
) -> Dict[str, Dict[str, Any]]:
    """Bake 3 canonical orifice `.bsdf` grids (`head_oral`, `vaginal_corridor`, `anal_corridor`)
    plus backward-compatible `pelvis_corridor.bsdf`.

    With `calibration`, corridor entries/axes come from the live `face.mouth_center` /
    `pelvis.corridor_entry` landmarks so the SDFs align with the engine skeleton.
    """
    out_sdfs_dir.mkdir(parents=True, exist_ok=True)
    frames = corridor_frames(calibration)

    specs = (
        ("head_oral", "sdfs/head_oral.bsdf", "SKEL_Head", frames["oral"], 0.110, 0.025, 0.019),
        ("pelvis_corridor", "sdfs/pelvis_corridor.bsdf", "SKEL_Pelvis", frames["pelvic"], 0.120, 0.024, 0.020),
        ("vaginal_corridor", "sdfs/vaginal_corridor.bsdf", "SKEL_Pelvis", frames["vaginal"], 0.115, 0.024, 0.019),
        ("anal_corridor", "sdfs/anal_corridor.bsdf", "SKEL_Pelvis", frames["anal"], 0.082, 0.017, 0.016),
    )
    report: Dict[str, Dict[str, Any]] = {}
    for key, rel, pbone, fr, depth_m, r_entry, r_canal in specs:
        report[key] = _bake_corridor_bsdf_entry(
            out_path=out_sdfs_dir / Path(rel).name,
            rel_path=rel,
            parent_bone=pbone,
            dims=dims,
            voxel_size_mm=voxel_size_mm,
            entry_local=fr["entry"],
            inward_dir=fr["inward"],
            center_local=fr["center"],
            depth_m=depth_m,
            entry_radius_m=r_entry,
            canal_radius_m=r_canal,
        )
    return report


# ---------------------------------------------------------------------------
# Binary `.bmesh` v1 Encoder / Decoder (exact Rust `body_mesh.rs` ABI parity)
# ---------------------------------------------------------------------------
def _translation_inv_bind_col_major(head: Vec3) -> Tuple[float, ...]:
    """Column-major 4x4 inverse bind matrix for a rest bone at `head` with identity rotation."""
    return (
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        -float(head[0]), -float(head[1]), -float(head[2]), 1.0,
    )


def export_bmesh_bytes(
    bone_palette: Sequence[Tuple[int, Sequence[float]]],
    vertices: Sequence[Dict[str, Any]],
    indices: Sequence[int],
    morph_targets: Sequence[Tuple[str, Sequence[Tuple[int, Vec3, Vec3]]]] = (),
    material_count: Optional[int] = None,
    flags: int = 0,
) -> bytes:
    """Serialize skinned mesh + sparse morph targets to canonical `.bmesh` v1 binary bytes."""
    v_count = len(vertices)
    i_count = len(indices)
    b_count = len(bone_palette)
    m_count = len(morph_targets)
    if i_count % 3 != 0:
        raise ValueError(f"triangle index_count {i_count} must be divisible by 3")
    if b_count == 0 or b_count > 512:
        raise ValueError(f"bone_count {b_count} must be in 1..=512")

    max_mat = max((int(v.get("material_id", 0)) for v in vertices), default=0)
    eff_mat_count = max(int(material_count) if material_count is not None else BMESH_MATERIAL_COUNT, max_mat + 1)
    if eff_mat_count < 1 or eff_mat_count > 256:
        raise ValueError(f"material_count {eff_mat_count} out of 1..=256")

    buf = bytearray()
    buf.extend(
        BMESH_HEADER_STRUCT.pack(
            BMESH_MAGIC,
            BMESH_VERSION,
            int(flags) & 0xFFFF,
            v_count,
            i_count,
            b_count,
            m_count,
            eff_mat_count,
            0,  # reserved u16
        )
    )

    for bone_id, inv_bind in bone_palette:
        if len(inv_bind) != 16 or not all(math.isfinite(float(x)) for x in inv_bind):
            raise ValueError(f"invalid 4x4 inv_bind matrix for bone_id={bone_id}")
        buf.extend(BMESH_BONE_STRUCT.pack(int(bone_id) & 0xFFFF, 0, *(float(x) for x in inv_bind)))

    for vi, v in enumerate(vertices):
        pos = v["pos"]
        nrm = v["normal"]
        uv = v["uv"]
        bids = v["bone_ids"]
        bwts = v["bone_weights"]
        rmask = int(v["region_mask"]) & 0xFFFFFFFF
        mat_id = int(v["material_id"])
        if not all(math.isfinite(float(c)) for c in (*pos, *nrm, *uv, *bwts)):
            raise ValueError(f"non-finite float in vertex {vi}")
        if not all(0 <= int(bi) < b_count for bi in bids):
            raise ValueError(f"vertex {vi} bone palette index out of bounds {bids} >= {b_count}")
        if mat_id < 0 or mat_id >= eff_mat_count:
            raise ValueError(f"vertex {vi} material_id {mat_id} >= material_count {eff_mat_count}")
        buf.extend(
            BMESH_VERTEX_STRUCT.pack(
                float(pos[0]), float(pos[1]), float(pos[2]),
                float(nrm[0]), float(nrm[1]), float(nrm[2]),
                float(uv[0]), float(uv[1]),
                int(bids[0]), int(bids[1]), int(bids[2]), int(bids[3]),
                float(bwts[0]), float(bwts[1]), float(bwts[2]), float(bwts[3]),
                rmask,
                mat_id,
                b"\x00\x00\x00",
            )
        )

    for tri_idx in indices:
        ti = int(tri_idx)
        if ti < 0 or ti >= v_count:
            raise ValueError(f"triangle index {ti} out of bounds for vertex_count={v_count}")
        buf.extend(BMESH_INDEX_STRUCT.pack(ti))

    for mname, deltas in morph_targets:
        name_bytes = str(mname).encode("utf-8")
        if not name_bytes or len(name_bytes) > MAX_MORPH_NAME_BYTES:
            raise ValueError(f"invalid morph name `{mname}` (len={len(name_bytes)})")
        buf.extend(BMESH_MORPH_HEADER_STRUCT.pack(len(name_bytes), len(deltas)))
        buf.extend(name_bytes)
        for dv_idx, dpos, dnorm in deltas:
            dvi = int(dv_idx)
            if dvi < 0 or dvi >= v_count:
                raise ValueError(f"morph `{mname}` vertex index {dvi} >= vertex_count {v_count}")
            if not all(math.isfinite(float(c)) for c in (*dpos, *dnorm)):
                raise ValueError(f"morph `{mname}` non-finite delta at vertex {dvi}")
            buf.extend(
                BMESH_MORPH_DELTA_STRUCT.pack(
                    dvi,
                    float(dpos[0]), float(dpos[1]), float(dpos[2]),
                    float(dnorm[0]), float(dnorm[1]), float(dnorm[2]),
                )
            )

    checksum = fnv1a_64(bytes(buf))
    buf.extend(struct.pack("<Q", checksum))
    return bytes(buf)


def decode_bmesh_bytes(raw: bytes) -> Dict[str, Any]:
    """Decode and strictly validate a `.bmesh` v1 binary buffer (checksum, bounds, finite floats)."""
    min_bytes = BMESH_HEADER_BYTES + BMESH_TRAILER_BYTES
    if len(raw) < min_bytes:
        raise ValueError(f".bmesh too short ({len(raw)} < {min_bytes} bytes)")

    payload = raw[:-BMESH_TRAILER_BYTES]
    stored_crc = struct.unpack_from("<Q", raw, len(raw) - BMESH_TRAILER_BYTES)[0]
    actual_crc = fnv1a_64(payload)
    if stored_crc != actual_crc:
        raise ValueError(f".bmesh checksum mismatch: expected 0x{actual_crc:016x}, got 0x{stored_crc:016x}")

    magic, version, flags, v_count, i_count, b_count, m_count, mat_count, reserved = BMESH_HEADER_STRUCT.unpack_from(
        payload, 0
    )
    if magic != BMESH_MAGIC:
        raise ValueError(f"invalid .bmesh magic {magic!r}")
    if version != BMESH_VERSION:
        raise ValueError(f"unsupported .bmesh version {version}")
    if reserved != 0:
        raise ValueError(f"non-zero .bmesh reserved header field {reserved}")
    if i_count % 3 != 0:
        raise ValueError(f"index_count {i_count} not divisible by 3")
    if mat_count < 1 or mat_count > 256:
        raise ValueError(f"material_count {mat_count} out of range")

    cursor = BMESH_HEADER_BYTES
    bones: List[Tuple[int, Tuple[float, ...]]] = []
    for _ in range(b_count):
        if cursor + BMESH_BONE_ENTRY_BYTES > len(payload):
            raise ValueError("truncated .bmesh bone palette")
        vals = BMESH_BONE_STRUCT.unpack_from(payload, cursor)
        cursor += BMESH_BONE_ENTRY_BYTES
        inv_bind = tuple(vals[2:])
        if not all(math.isfinite(x) for x in inv_bind):
            raise ValueError("non-finite inv_bind matrix in .bmesh")
        bones.append((int(vals[0]), inv_bind))

    vertices: List[Dict[str, Any]] = []
    for vi in range(v_count):
        if cursor + BMESH_VERTEX_BYTES > len(payload):
            raise ValueError("truncated .bmesh vertex table")
        u = BMESH_VERTEX_STRUCT.unpack_from(payload, cursor)
        cursor += BMESH_VERTEX_BYTES
        floats = u[0:8] + u[12:16]
        if not all(math.isfinite(x) for x in floats):
            raise ValueError(f"non-finite float in vertex {vi}")
        bids = (int(u[8]), int(u[9]), int(u[10]), int(u[11]))
        if not all(0 <= bi < b_count for bi in bids):
            raise ValueError(f"palette index out of range in vertex {vi}: {bids}")
        mat_id = int(u[17])
        if mat_id >= mat_count:
            raise ValueError(f"material_id {mat_id} >= material_count {mat_count} in vertex {vi}")
        vertices.append(
            {
                "pos": (float(u[0]), float(u[1]), float(u[2])),
                "normal": (float(u[3]), float(u[4]), float(u[5])),
                "uv": (float(u[6]), float(u[7])),
                "bone_ids": bids,
                "bone_weights": (float(u[12]), float(u[13]), float(u[14]), float(u[15])),
                "region_mask": int(u[16]),
                "material_id": mat_id,
            }
        )

    if cursor + i_count * 4 > len(payload):
        raise ValueError("truncated .bmesh index buffer")
    indices = list(struct.unpack_from(f"<{i_count}I", payload, cursor)) if i_count > 0 else []
    cursor += i_count * 4
    if any(idx >= v_count for idx in indices):
        raise ValueError("triangle index out of bounds in .bmesh")

    morphs: List[Tuple[str, List[Tuple[int, Vec3, Vec3]]]] = []
    for _ in range(m_count):
        if cursor + 6 > len(payload):
            raise ValueError("truncated .bmesh morph header")
        nlen, dcount = BMESH_MORPH_HEADER_STRUCT.unpack_from(payload, cursor)
        cursor += 6
        if nlen == 0 or nlen > MAX_MORPH_NAME_BYTES or cursor + nlen > len(payload):
            raise ValueError("invalid .bmesh morph name length")
        mname = payload[cursor : cursor + nlen].decode("utf-8")
        cursor += nlen
        if cursor + dcount * BMESH_MORPH_DELTA_BYTES > len(payload):
            raise ValueError(f"truncated deltas for morph `{mname}`")
        deltas: List[Tuple[int, Vec3, Vec3]] = []
        for _ in range(dcount):
            dvi, dx, dy, dz, nx, ny, nz = BMESH_MORPH_DELTA_STRUCT.unpack_from(payload, cursor)
            cursor += BMESH_MORPH_DELTA_BYTES
            if dvi >= v_count:
                raise ValueError(f"morph `{mname}` delta index {dvi} out of bounds")
            if not all(math.isfinite(c) for c in (dx, dy, dz, nx, ny, nz)):
                raise ValueError(f"morph `{mname}` non-finite delta")
            deltas.append((int(dvi), (dx, dy, dz), (nx, ny, nz)))
        morphs.append((mname, deltas))

    if cursor != len(payload):
        raise ValueError(f"unexpected trailing bytes in .bmesh payload: {len(payload) - cursor}")

    return {
        "version": int(version),
        "flags": int(flags),
        "vertex_count": int(v_count),
        "index_count": int(i_count),
        "bone_count": int(b_count),
        "morph_count": int(m_count),
        "material_count": int(mat_count),
        "bones": bones,
        "vertices": vertices,
        "indices": indices,
        "morphs": morphs,
        "checksum": int(stored_crc),
    }


def _build_mannequin_uvs(verts: Sequence[Vec3]) -> List[Tuple[float, float]]:
    """Deterministic cylindrical/planar UV projection in `[0, 1]^2` for mannequin vertices."""
    uvs: List[Tuple[float, float]] = []
    for x, y, z in verts:
        u = 0.5 + math.atan2(x, -y) / (2.0 * math.pi)
        v = max(0.0, min(1.0, z / 1.85))
        uvs.append((u, v))
    return uvs


def _derive_per_vertex_materials(
    vertex_count: int,
    faces: Sequence[Tuple[int, ...]],
    face_mats: Sequence[int],
) -> List[int]:
    """Assign each vertex the highest-priority anatomical material among its incident polygons.

    `MAT_SKIN = 0`, `MAT_ORAL_LIP = 1`, `MAT_ORAL_MUCOSA = 2`, `MAT_VAGINAL_RIM = 3`,
    `MAT_VAGINAL_CANAL = 4`, `MAT_ANAL_RIM = 5`, `MAT_ANAL_CANAL = 6`, `MAT_LIMBS = 7`.
    Wait: keep `MAT_SKIN = 0` > nothing, and keep `MAT_LIMBS = 7` lower priority than orifice
    mucosa/rims when vertices share a torso collar edge (`bridge_rows` / leg root), by weighting
    orifice materials (`1..6`) > skin (`0`), and `MAT_LIMBS (7)` only when all incident faces are limbs
    or via explicit precedence.
    """
    priority = {0: 0, 7: 1, 1: 2, 3: 3, 5: 4, 2: 5, 4: 6, 6: 7}
    v_mats = [0] * vertex_count
    v_prio = [-1] * vertex_count
    for f, m in zip(faces, face_mats):
        pm = priority.get(int(m), 0)
        for vi in f:
            if pm > v_prio[vi]:
                v_prio[vi] = pm
                v_mats[vi] = int(m)
    return v_mats


def build_pure_bmesh_from_mannequin(
    variant: str = "dual",
    calibration: Optional[Dict[str, Any]] = None,
    bone_segments: Optional[Dict[str, Tuple[Vec3, Vec3]]] = None,
    include_orifice_bones: bool = False,
) -> Tuple[bytes, Dict[str, Any]]:
    """Build `.bmesh` v1 bytes + metadata directly from the pure-Python 3-orifice mannequin generator."""
    include_probe = variant in ("initiator", "dual")
    verts, faces, face_mats, morph_dict = generate_mannequin_with_morphs(
        variant=variant, include_probe=include_probe, calibration=calibration
    )
    flat_indices = _triangulate_faces(faces)
    normals = _compute_smooth_vertex_normals(verts, faces)
    uvs = _build_mannequin_uvs(verts)
    v_mats = _derive_per_vertex_materials(len(verts), faces, face_mats)

    effective_segments = bone_segments
    if effective_segments is None and calibration is not None:
        effective_segments = calibrated_tier1_layout(calibration, include_probe_chain=include_probe)["segments"]

    capsules = build_default_bone_capsules(
        bone_segments=effective_segments,
        include_probe_chain=include_probe,
        include_orifice_bones=include_orifice_bones,
    )
    weights = compute_vertex_weights(verts, capsules, max_influences=4)

    bone_heads = (
        {k: v[0] for k, v in effective_segments.items()}
        if effective_segments is not None
        else {
            spec[0]: spec[2]
            for spec in get_tier1_bone_specs(
                include_probe_chain=include_probe,
                calibration=calibration,
                include_orifice_bones=include_orifice_bones,
            )
        }
    )
    if include_orifice_bones:
        for spec in get_orifice_helper_bone_specs(calibration=calibration):
            bone_heads.setdefault(spec[0], spec[2])

    ordered_bones = sorted(bone_heads.keys())
    bone_name_to_idx: Dict[str, int] = {}
    bone_palette: List[Tuple[int, Tuple[float, ...]]] = []
    used_ids: Set[int] = set()
    for bname in ordered_bones:
        bid = resolve_bmesh_bone_id(bname, used_ids=used_ids)
        bone_name_to_idx[bname] = len(bone_palette)
        bone_palette.append((bid, _translation_inv_bind_col_major(bone_heads[bname])))

    fallback_idx = bone_name_to_idx.get("SKEL_Pelvis", 0)
    bmesh_verts: List[Dict[str, Any]] = []
    for vi, (pos, nrm, uv, mat_id) in enumerate(zip(verts, normals, uvs, v_mats)):
        infs = [(bone_name_to_idx[bn], float(w)) for bn, w in weights[vi] if bn in bone_name_to_idx and w > 0.0]
        if not infs:
            infs = [(fallback_idx, 1.0)]
        infs.sort(key=lambda item: (-item[1], item[0]))
        infs = infs[:4]
        wsum = sum(w for _, w in infs)
        if wsum <= 1e-8:
            infs = [(fallback_idx, 1.0)]
            wsum = 1.0
        bids = [infs[k][0] if k < len(infs) else 0 for k in range(4)]
        bwts = [infs[k][1] / wsum if k < len(infs) else 0.0 for k in range(4)]

        rmask = 0
        for bn, w in weights[vi]:
            if w > 0.05:
                rmask |= deform_region_mask_for_bone(bn)
        if rmask == 0:
            rmask = DEFORM_REGION_PELVIS_LOWER
        if mat_id in (MAT_ORAL_LIP, MAT_ORAL_MUCOSA):
            rmask |= DEFORM_REGION_HEAD_FACE
        elif mat_id in (MAT_VAGINAL_RIM, MAT_VAGINAL_CANAL, MAT_ANAL_RIM, MAT_ANAL_CANAL):
            rmask |= DEFORM_REGION_PELVIS_LOWER
        elif mat_id == MAT_LIMBS:
            rmask |= DEFORM_REGION_LIMB

        bmesh_verts.append(
            {
                "pos": pos,
                "normal": nrm,
                "uv": uv,
                "bone_ids": bids,
                "bone_weights": bwts,
                "region_mask": rmask,
                "material_id": mat_id,
            }
        )

    ordered_morphs = [(mname, morph_dict[mname]) for mname in MORPH_CHANNELS if mname in morph_dict]
    raw = export_bmesh_bytes(
        bone_palette=bone_palette,
        vertices=bmesh_verts,
        indices=flat_indices,
        morph_targets=ordered_morphs,
        material_count=BMESH_MATERIAL_COUNT,
    )
    meta = {
        "vertex_count": len(bmesh_verts),
        "triangle_count": len(flat_indices) // 3,
        "bone_count": len(bone_palette),
        "morph_count": len(ordered_morphs),
        "material_count": BMESH_MATERIAL_COUNT,
        "checksum_hex": f"0x{fnv1a_64(raw[:-BMESH_TRAILER_BYTES]):016x}",
    }
    return (raw, meta)


# ---------------------------------------------------------------------------
# Directional Body Measurement & Lint-Clean `body_profile.toml` Exporter
# ---------------------------------------------------------------------------
def _quantize_mm_5(mm: float) -> int:
    q = int(round(max(0.0, mm)))
    return ((q + 2) // 5) * 5


def _percentile(vals: Sequence[float], q: float) -> Optional[float]:
    if not vals:
        return None
    s = sorted(vals)
    idx = min(len(s) - 1, max(0, int(round(q * (len(s) - 1)))))
    return s[idx]


def _clamp_mm(val_m: Optional[float], fallback_mm: float, lo: int, hi: int) -> int:
    raw = (val_m * 1000.0) if (val_m is not None and math.isfinite(val_m)) else fallback_mm
    return max(lo, min(hi, _quantize_mm_5(raw)))


def measure_body_metrics_mm(
    vertices: Sequence[Vec3],
    bone_heads: Optional[Dict[str, Vec3]] = None,
    calibration: Optional[Dict[str, Any]] = None,
) -> Dict[str, int]:
    """Auto-measure directional anatomical `metrics_mm` from Z-up meter vertices (`-Y` forward).

    With a live rig `calibration`, default bone pivots come from the engine skeleton and every fallback value
    (used only when the mesh slice cannot be measured) comes from the calibration's `skeleton_metrics`.
    """
    pts = [(float(v[0]), float(v[1]), float(v[2])) for v in vertices if all(math.isfinite(c) for c in v)]
    if len(pts) < 8:
        raise ValueError(f"need >= 8 vertices to measure body metrics (got {len(pts)})")

    z_min = min(p[2] for p in pts)
    z_max = max(p[2] for p in pts)
    height_m = z_max - z_min
    if height_m < 0.40:
        raise ValueError(f"mesh height {height_m:.3f}m too small (< 0.40m)")

    cal_metrics: Dict[str, Any] = (
        dict(calibration.get("skeleton_metrics") or {}) if calibration is not None else {}
    )

    def _fb(key: str, default: float) -> float:
        """Fallback millimetre value: calibration `skeleton_metrics[key]` when present, else `default`."""
        val = cal_metrics.get(key)
        try:
            return float(val) if val is not None and math.isfinite(float(val)) else default
        except (TypeError, ValueError):
            return default

    if bone_heads is not None:
        bones = bone_heads
    elif calibration is not None:
        bones = {s[0]: s[2] for s in calibrated_tier1_layout(calibration, True)["specs"]}
    else:
        bones = {name: head for name, _p, head, _t, _c in RAGE9_BIPED_V1_SPEC}
    norm_pts = [(p[0], p[1], p[2] - z_min) for p in pts]
    cx, cy = (bones["SKEL_Pelvis"][0], bones["SKEL_Pelvis"][1]) if "SKEL_Pelvis" in bones else (0.0, 0.0)
    centered = [(p[0] - cx, p[1] - cy, p[2]) for p in norm_pts]

    def _bz(bname: str, frac: float) -> float:
        if bname in bones:
            return max(0.05 * height_m, min(0.98 * height_m, bones[bname][2] - z_min))
        return frac * height_m

    pelvis_z = _bz("SKEL_Pelvis", 0.52)
    belly_z = _bz("SKEL_Spine1", 0.64)
    chest_z = _bz("SKEL_Spine3", 0.76)
    shoulder_z = (
        0.5 * ((bones["SKEL_L_UpperArm"][2] - z_min) + (bones["SKEL_R_UpperArm"][2] - z_min))
        if ("SKEL_L_UpperArm" in bones and "SKEL_R_UpperArm" in bones)
        else _bz("SKEL_Spine3", 0.80)
    )
    if shoulder_z <= pelvis_z + 0.15:
        shoulder_z = max(pelvis_z + 0.25, 0.80 * height_m)

    shoulder_width_m = (
        abs(bones["SKEL_L_UpperArm"][0] - bones["SKEL_R_UpperArm"][0])
        if ("SKEL_L_UpperArm" in bones and "SKEL_R_UpperArm" in bones)
        else _fb("shoulder_width_mm", 380.0) / 1000.0
    )
    torso_max_x = max(0.20, min(0.24, 0.5 * shoulder_width_m + 0.025))

    def _slice(
        zc: float,
        half_band: float,
        max_x: float,
        exclude_narrow_probe: bool = False,
    ) -> Tuple[List[float], List[float], List[float]]:
        ant: List[float] = []
        post: List[float] = []
        lat: List[float] = []
        for x, y, z in centered:
            if abs(z - zc) <= half_band and abs(x) <= max_x:
                if exclude_narrow_probe and abs(x) < 0.032 and y < -0.135:
                    continue
                lat.append(abs(x))
                if y <= 0.0:
                    ant.append(-y)
                else:
                    post.append(y)
        return ant, post, lat

    p_ant, p_post, p_lat = _slice(pelvis_z, 0.055 * height_m, torso_max_x, exclude_narrow_probe=True)
    b_ant, b_post, b_lat = _slice(belly_z, 0.055 * height_m, torso_max_x)
    # Use a slightly narrower X window at chest height so outstretched T-pose arms are excluded.
    c_ant, c_post, c_lat = _slice(chest_z, 0.055 * height_m, min(torso_max_x, 0.5 * shoulder_width_m + 0.015))

    chest_width_mm = _clamp_mm(
        2.0 * _percentile(c_lat, 0.95) if c_lat else None, _fb("chest_width_mm", 350.0), 140, 720
    )
    shoulder_width_mm = (
        _clamp_mm(shoulder_width_m, _fb("shoulder_width_mm", 380.0), 220, 760)
        if ("SKEL_L_UpperArm" in bones and "SKEL_R_UpperArm" in bones)
        else max(chest_width_mm, 380)
    )

    arm_r_vals: List[float] = []
    has_l_arm = "SKEL_L_UpperArm" in bones and "SKEL_L_Forearm" in bones
    has_r_arm = "SKEL_R_UpperArm" in bones and "SKEL_R_Forearm" in bones
    if has_l_arm or has_r_arm:
        arm_segs: List[Tuple[Vec3, Vec3]] = []
        if has_l_arm:
            a0 = (bones["SKEL_L_UpperArm"][0] - cx, bones["SKEL_L_UpperArm"][1] - cy, bones["SKEL_L_UpperArm"][2] - z_min)
            a1 = (bones["SKEL_L_Forearm"][0] - cx, bones["SKEL_L_Forearm"][1] - cy, bones["SKEL_L_Forearm"][2] - z_min)
            arm_segs.append((a0, a1))
        if has_r_arm:
            a0 = (bones["SKEL_R_UpperArm"][0] - cx, bones["SKEL_R_UpperArm"][1] - cy, bones["SKEL_R_UpperArm"][2] - z_min)
            a1 = (bones["SKEL_R_Forearm"][0] - cx, bones["SKEL_R_Forearm"][1] - cy, bones["SKEL_R_Forearm"][2] - z_min)
            arm_segs.append((a0, a1))
        for p in centered:
            if abs(p[0]) < (0.5 * shoulder_width_m + 0.03):
                continue
            for seg_a, seg_b in arm_segs:
                d, t = _point_to_segment_dist(p, seg_a, seg_b)
                if 0.15 <= t <= 0.85 and d < 0.14:
                    arm_r_vals.append(d)
    else:
        arm_r_vals = [
            math.hypot(y, z - shoulder_z)
            for x, y, z in centered
            if abs(z - shoulder_z) <= 0.09 * height_m and abs(x) > (shoulder_width_mm / 2000.0) + 0.04
        ]
    thigh_z = (
        0.5 * ((bones["SKEL_L_Thigh"][2] - z_min) + (bones["SKEL_L_Calf"][2] - z_min))
        if ("SKEL_L_Thigh" in bones and "SKEL_L_Calf" in bones)
        else 0.38 * height_m
    )
    thigh_pts = [(x, y) for x, y, z in centered if abs(z - thigh_z) <= 0.045 * height_m and x > 0.015]
    if len(thigh_pts) >= 6:
        tx = sum(p[0] for p in thigh_pts) / len(thigh_pts)
        ty = sum(p[1] for p in thigh_pts) / len(thigh_pts)
        thigh_r_vals = [math.hypot(p[0] - tx, p[1] - ty) for p in thigh_pts]
    else:
        thigh_r_vals = []

    upper_leg_m = (
        _v_len(_v_sub(bones["SKEL_L_Thigh"], bones["SKEL_L_Calf"]))
        if ("SKEL_L_Thigh" in bones and "SKEL_L_Calf" in bones)
        else _fb("upper_leg_mm", 240.0 * height_m) / 1000.0
    )
    lower_leg_m = (
        _v_len(_v_sub(bones["SKEL_L_Calf"], bones["SKEL_L_Foot"]))
        if ("SKEL_L_Calf" in bones and "SKEL_L_Foot" in bones)
        else _fb("lower_leg_mm", 230.0 * height_m) / 1000.0
    )
    heel_m = max(0.0, bones["SKEL_L_Foot"][2] - z_min) if "SKEL_L_Foot" in bones else _fb("heel_offset_mm", 25.0) / 1000.0
    arm_span_m = (
        max(abs(bones["SKEL_L_Hand"][0] - bones["SKEL_R_Hand"][0]), 0.75 * height_m)
        if ("SKEL_L_Hand" in bones and "SKEL_R_Hand" in bones)
        else _fb("arm_span_mm", 960.0 * height_m) / 1000.0
    )

    pelvis_height_mm = _clamp_mm(pelvis_z, _fb("pelvis_height_mm", 950.0), 450, 1350)
    shoulder_height_mm = _clamp_mm(shoulder_z, _fb("shoulder_height_mm", 1460.0), max(pelvis_height_mm + 150, 750), 2050)

    return {
        "pelvis_height_mm": pelvis_height_mm,
        "shoulder_height_mm": shoulder_height_mm,
        "shoulder_width_mm": shoulder_width_mm,
        "arm_span_mm": _clamp_mm(arm_span_m, _fb("arm_span_mm", 1600.0), 800, 2400),
        "upper_leg_mm": _clamp_mm(upper_leg_m, _fb("upper_leg_mm", 430.0), 200, 700),
        "lower_leg_mm": _clamp_mm(lower_leg_m, _fb("lower_leg_mm", 420.0), 200, 700),
        "heel_offset_mm": _clamp_mm(heel_m, _fb("heel_offset_mm", 25.0), 0, 180),
        "chest_anterior_mm": _clamp_mm(_percentile(c_ant, 0.95), _fb("chest_anterior_mm", 140.0), 25, 450),
        "chest_posterior_mm": _clamp_mm(_percentile(c_post, 0.95), _fb("chest_posterior_mm", 105.0), 25, 350),
        "chest_width_mm": chest_width_mm,
        "belly_anterior_mm": _clamp_mm(_percentile(b_ant, 0.95), _fb("belly_anterior_mm", 125.0), 25, 480),
        "belly_posterior_mm": _clamp_mm(_percentile(b_post, 0.95), _fb("belly_posterior_mm", 100.0), 25, 350),
        "waist_width_mm": _clamp_mm(2.0 * _percentile(b_lat, 0.95) if b_lat else None, _fb("waist_width_mm", 310.0), 130, 720),
        "pelvis_anterior_mm": _clamp_mm(_percentile(p_ant, 0.95), _fb("pelvis_anterior_mm", 120.0), 25, 420),
        "pelvis_posterior_mm": _clamp_mm(_percentile(p_post, 0.95), _fb("pelvis_posterior_mm", 145.0), 25, 420),
        "hip_width_mm": _clamp_mm(2.0 * _percentile(p_lat, 0.95) if p_lat else None, _fb("hip_width_mm", 360.0), 140, 720),
        "arm_radius_mm": _clamp_mm(_percentile(arm_r_vals, 0.95), _fb("arm_radius_mm", 45.0), 22, 140),
        "thigh_radius_mm": _clamp_mm(_percentile(thigh_r_vals, 0.95), _fb("thigh_radius_mm", 85.0), 35, 200),
    }


def _toml_str(s: str) -> str:
    escaped = s.replace("\\", "\\\\").replace('"', '\\"')
    return f'"{escaped}"'


def _toml_table_key(k: str) -> str:
    """Format a TOML subtable key, quoting keys that contain dots or non-bare characters."""
    if re.fullmatch(r"[A-Za-z0-9_-]+", k):
        return k
    return _toml_str(k)


def _toml_float_list(vals: Sequence[float]) -> str:
    return "[" + ", ".join(f"{float(v):.4f}" for v in vals) + "]"


VALID_SOFT_TISSUE_PRESETS = frozenset(
    {"oral", "pelvic_vaginal", "pelvic_anal", "glute_cleft", "chest_cleavage", "custom"}
)
_CUSTOM_LANDMARK_RE = re.compile(r"^[A-Za-z0-9_]+(?:\.[A-Za-z0-9_]+)+$")


def validate_custom_landmark_name(name: str) -> str:
    """Validate structural `namespace.identifier` custom landmark id (ASCII alnum/`_`/`.`, max 64 chars)."""
    clean = str(name or "").strip()
    if not clean or len(clean) > 64 or not _CUSTOM_LANDMARK_RE.fullmatch(clean):
        raise ValueError(
            f"Invalid custom landmark name '{name}': expected 'namespace.identifier' "
            f"(ASCII alphanumeric/'_'/'.', max 64 chars)"
        )
    return clean


@dataclass(frozen=True)
class CustomLandmarkSpec:
    """Declarative `[custom_landmarks.<name>]` entry matching Rust `body_profile::CustomLandmarkSpec`."""

    name: str
    parent_bone: str
    offset_local_m: Vec3
    forward_local: Vec3 = (0.0, -1.0, 0.0)
    up_local: Vec3 = (0.0, 0.0, 1.0)
    default_opening_radii_m: Optional[Tuple[float, float]] = None


@dataclass(frozen=True)
class SoftTissueClusterBinding:
    """Declarative `[[soft_tissue_profiles.<name>.clusters]]` entry matching Rust `SoftTissueClusterBinding`."""

    role_token: str
    axis_local: Vec3 = (0.0, 1.0, 0.0)
    max_displacement_m: float = 0.015
    max_rotation_deg: float = 0.0
    rotation_axis_local: Vec3 = (1.0, 0.0, 0.0)
    gain: float = 1.0
    phase_delay_sec: float = 0.0


@dataclass(frozen=True)
class SoftTissueProfileSpec:
    """Declarative `[soft_tissue_profiles.<name>]` entry matching Rust `SoftTissueProfileSpec`."""

    name: str
    preset: str = "custom"
    entry_radii_m: Optional[Tuple[float, float]] = None
    yield_threshold: float = 0.15
    compliance: float = 0.55
    viscoelastic_creep_sec: float = 0.25
    viscoelastic_rebound_sec: float = 0.35
    tier2_bulge_gain: float = 1.0
    clusters: Tuple[SoftTissueClusterBinding, ...] = ()


def build_custom_landmark_spec(
    name: str,
    parent_bone: str = "SKEL_Pelvis",
    offset_local_m: Sequence[float] = (0.0, -0.072, -0.034),
    forward_local: Sequence[float] = (0.0, -1.0, 0.0),
    up_local: Sequence[float] = (0.0, 0.0, 1.0),
    default_opening_radii_m: Optional[Sequence[float]] = None,
) -> CustomLandmarkSpec:
    """Construct and validate a `CustomLandmarkSpec` for `body_profile.toml`."""
    clean_name = validate_custom_landmark_name(name)
    radii: Optional[Tuple[float, float]] = None
    if default_opening_radii_m is not None:
        if len(default_opening_radii_m) != 2:
            raise ValueError("default_opening_radii_m must have exactly 2 floats [rx, rz]")
        rx, rz = float(default_opening_radii_m[0]), float(default_opening_radii_m[1])
        if rx <= 0.0 or rz <= 0.0:
            raise ValueError("default_opening_radii_m values must be positive")
        radii = (rx, rz)
    return CustomLandmarkSpec(
        name=clean_name,
        parent_bone=str(parent_bone).strip() or "SKEL_Pelvis",
        offset_local_m=(float(offset_local_m[0]), float(offset_local_m[1]), float(offset_local_m[2])),
        forward_local=(float(forward_local[0]), float(forward_local[1]), float(forward_local[2])),
        up_local=(float(up_local[0]), float(up_local[1]), float(up_local[2])),
        default_opening_radii_m=radii,
    )


def build_soft_tissue_profile_spec(
    name: str,
    preset: str = "pelvic_vaginal",
    entry_radii_m: Optional[Sequence[float]] = None,
    yield_threshold: float = 0.15,
    compliance: float = 0.55,
    viscoelastic_creep_sec: float = 0.25,
    viscoelastic_rebound_sec: float = 0.35,
    tier2_bulge_gain: float = 1.0,
    clusters: Optional[Sequence[Any]] = None,
) -> SoftTissueProfileSpec:
    """Construct and validate a `SoftTissueProfileSpec` for `body_profile.toml`."""
    clean_name = str(name or "").strip()
    if not clean_name:
        raise ValueError("SoftTissueProfileSpec name must be non-empty")
    clean_preset = str(preset or "custom").strip().lower()
    if clean_preset not in VALID_SOFT_TISSUE_PRESETS:
        raise ValueError(
            f"Unsupported soft_tissue preset '{preset}'; expected one of {sorted(VALID_SOFT_TISSUE_PRESETS)}"
        )
    radii: Optional[Tuple[float, float]] = None
    if entry_radii_m is not None:
        if len(entry_radii_m) != 2:
            raise ValueError("entry_radii_m must have exactly 2 floats [rx, rz]")
        rx, rz = float(entry_radii_m[0]), float(entry_radii_m[1])
        if rx <= 0.0 or rz <= 0.0:
            raise ValueError("entry_radii_m values must be positive")
        radii = (rx, rz)
    parsed_clusters: List[SoftTissueClusterBinding] = []
    for cl in clusters or ():
        if isinstance(cl, SoftTissueClusterBinding):
            parsed_clusters.append(cl)
        elif isinstance(cl, dict):
            ax = cl.get("axis_local", (0.0, 1.0, 0.0))
            rax = cl.get("rotation_axis_local", (1.0, 0.0, 0.0))
            parsed_clusters.append(
                SoftTissueClusterBinding(
                    role_token=str(cl["role_token"]),
                    axis_local=(float(ax[0]), float(ax[1]), float(ax[2])),
                    max_displacement_m=float(cl.get("max_displacement_m", 0.015)),
                    max_rotation_deg=float(cl.get("max_rotation_deg", 0.0)),
                    rotation_axis_local=(float(rax[0]), float(rax[1]), float(rax[2])),
                    gain=float(cl.get("gain", 1.0)),
                    phase_delay_sec=float(cl.get("phase_delay_sec", 0.0)),
                )
            )
    return SoftTissueProfileSpec(
        name=clean_name,
        preset=clean_preset,
        entry_radii_m=radii,
        yield_threshold=float(yield_threshold),
        compliance=float(compliance),
        viscoelastic_creep_sec=float(viscoelastic_creep_sec),
        viscoelastic_rebound_sec=float(viscoelastic_rebound_sec),
        tier2_bulge_gain=float(tier2_bulge_gain),
        clusters=tuple(parsed_clusters),
    )


def default_orifice_soft_tissue_profiles() -> Dict[str, SoftTissueProfileSpec]:
    """Return ready-to-use `pelvic_vaginal` and `pelvic_anal` soft-tissue profiles bound to
    the standardized `@role:aux.pelvis_ring_*`, `@role:aux.labia_*`, `@role:aux.sphincter_ring`,
    and `@role:aux.perineum` tokens."""
    return {
        "pelvic_vaginal": build_soft_tissue_profile_spec(
            name="pelvic_vaginal",
            preset="pelvic_vaginal",
            entry_radii_m=(0.018, 0.028),
            yield_threshold=0.14,
            compliance=0.62,
            viscoelastic_creep_sec=0.28,
            viscoelastic_rebound_sec=0.40,
            tier2_bulge_gain=1.0,
            clusters=(
                SoftTissueClusterBinding("@role:aux.pelvis_ring_top", (0.0, 0.0, 1.0), 0.014, 10.0, (1.0, 0.0, 0.0)),
                SoftTissueClusterBinding("@role:aux.pelvis_ring_bot", (0.0, 0.0, -1.0), 0.014, -10.0, (1.0, 0.0, 0.0)),
                SoftTissueClusterBinding("@role:aux.pelvis_ring_l", (1.0, 0.0, 0.0), 0.016, 12.0, (0.0, 0.0, 1.0)),
                SoftTissueClusterBinding("@role:aux.pelvis_ring_r", (-1.0, 0.0, 0.0), 0.016, -12.0, (0.0, 0.0, 1.0)),
                SoftTissueClusterBinding("@role:aux.labia_l", (1.0, 0.0, 0.0), 0.012, 16.0, (0.0, 1.0, 0.0)),
                SoftTissueClusterBinding("@role:aux.labia_r", (-1.0, 0.0, 0.0), 0.012, -16.0, (0.0, 1.0, 0.0)),
                SoftTissueClusterBinding("@role:aux.perineum", (0.0, 0.0, -1.0), 0.010, -6.0, (1.0, 0.0, 0.0)),
            ),
        ),
        "pelvic_anal": build_soft_tissue_profile_spec(
            name="pelvic_anal",
            preset="pelvic_anal",
            entry_radii_m=(0.016, 0.016),
            yield_threshold=0.20,
            compliance=0.52,
            viscoelastic_creep_sec=0.32,
            viscoelastic_rebound_sec=0.45,
            tier2_bulge_gain=0.95,
            clusters=(
                SoftTissueClusterBinding("@role:aux.sphincter_ring", (0.0, 1.0, 0.0), 0.015, 0.0, (1.0, 0.0, 0.0)),
                SoftTissueClusterBinding("@role:aux.perineum", (0.0, -0.5, -0.866), 0.008, -5.0, (1.0, 0.0, 0.0)),
            ),
        ),
    }


def serialize_custom_landmarks_toml(
    custom_landmarks: Optional[Dict[str, Any]],
) -> List[str]:
    """Serialize `[custom_landmarks.<name>]` TOML lines matching Rust `BodyProfileSpec::custom_landmarks`."""
    if not custom_landmarks:
        return []
    lines: List[str] = []
    for raw_name in sorted(custom_landmarks.keys()):
        item = custom_landmarks[raw_name]
        if isinstance(item, CustomLandmarkSpec):
            spec = item
        elif isinstance(item, dict):
            spec = build_custom_landmark_spec(
                name=str(item.get("name") or raw_name),
                parent_bone=str(item.get("parent_bone", "SKEL_Pelvis")),
                offset_local_m=item.get("offset_local_m", (0.0, 0.0, 0.0)),
                forward_local=item.get("forward_local", (0.0, -1.0, 0.0)),
                up_local=item.get("up_local", (0.0, 0.0, 1.0)),
                default_opening_radii_m=item.get("default_opening_radii_m"),
            )
        else:
            continue
        lines.extend(
            [
                "",
                f"[custom_landmarks.{_toml_table_key(spec.name)}]",
                f"parent_bone = {_toml_str(spec.parent_bone)}",
                f"offset_local_m = {_toml_float_list(spec.offset_local_m)}",
                f"forward_local = {_toml_float_list(spec.forward_local)}",
                f"up_local = {_toml_float_list(spec.up_local)}",
            ]
        )
        if spec.default_opening_radii_m is not None:
            lines.append(f"default_opening_radii_m = {_toml_float_list(spec.default_opening_radii_m)}")
    return lines


def serialize_soft_tissue_profiles_toml(
    soft_tissue_profiles: Optional[Dict[str, Any]],
) -> List[str]:
    """Serialize `[soft_tissue_profiles.<name>]` TOML lines matching Rust `BodyProfileSpec::soft_tissue_profiles`."""
    if not soft_tissue_profiles:
        return []
    lines: List[str] = []
    for raw_name in sorted(soft_tissue_profiles.keys()):
        item = soft_tissue_profiles[raw_name]
        if isinstance(item, SoftTissueProfileSpec):
            spec = item
        elif isinstance(item, dict):
            spec = build_soft_tissue_profile_spec(
                name=str(item.get("name") or raw_name),
                preset=str(item.get("preset", "custom")),
                entry_radii_m=item.get("entry_radii_m"),
                yield_threshold=float(item.get("yield_threshold", 0.15)),
                compliance=float(item.get("compliance", 0.55)),
                viscoelastic_creep_sec=float(item.get("viscoelastic_creep_sec", 0.25)),
                viscoelastic_rebound_sec=float(item.get("viscoelastic_rebound_sec", 0.35)),
                tier2_bulge_gain=float(item.get("tier2_bulge_gain", 1.0)),
                clusters=item.get("clusters", ()),
            )
        else:
            continue
        key = _toml_table_key(spec.name)
        lines.extend(
            [
                "",
                f"[soft_tissue_profiles.{key}]",
                f"preset = {_toml_str(spec.preset)}",
            ]
        )
        if spec.entry_radii_m is not None:
            lines.append(f"entry_radii_m = {_toml_float_list(spec.entry_radii_m)}")
        lines.extend(
            [
                f"yield_threshold = {spec.yield_threshold:.4f}",
                f"compliance = {spec.compliance:.4f}",
                f"viscoelastic_creep_sec = {spec.viscoelastic_creep_sec:.4f}",
                f"viscoelastic_rebound_sec = {spec.viscoelastic_rebound_sec:.4f}",
                f"tier2_bulge_gain = {spec.tier2_bulge_gain:.4f}",
            ]
        )
        for cl in spec.clusters:
            lines.extend(
                [
                    "",
                    f"[[soft_tissue_profiles.{key}.clusters]]",
                    f"role_token = {_toml_str(cl.role_token)}",
                    f"axis_local = {_toml_float_list(cl.axis_local)}",
                    f"max_displacement_m = {cl.max_displacement_m:.4f}",
                    f"max_rotation_deg = {cl.max_rotation_deg:.2f}",
                    f"rotation_axis_local = {_toml_float_list(cl.rotation_axis_local)}",
                    f"gain = {cl.gain:.4f}",
                    f"phase_delay_sec = {cl.phase_delay_sec:.4f}",
                ]
            )
    return lines


def _sanitize_body_id(raw: str) -> str:
    cleaned = re.sub(r"[^a-z0-9._-]+", "-", str(raw or "backlot.tier1-body").strip().lower()).strip(".-")
    if "." not in cleaned:
        cleaned = f"backlot.{cleaned or 'tier1-body'}"
    return cleaned


def serialize_tier1_body_profile_toml(
    body_id: str,
    name: str,
    metrics_mm: Dict[str, int],
    bone_names: Iterable[str],
    version: str = "1.0.0",
    skeleton_sig_hashes: Sequence[int] = (0x5431_0001,),
    base_body_upper_hashes: Sequence[int] = (0x5431_1001,),
    base_body_lower_hashes: Sequence[int] = (0x5431_2001,),
    template_id: Optional[str] = None,
    upper_component_id: int = 3,
    upper_drawable_id: int = 15,
    lower_component_id: int = 4,
    lower_drawable_id: int = 15,
    include_probe_socket: bool = True,
    calibration: Optional[Dict[str, Any]] = None,
    custom_landmarks: Optional[Dict[str, Any]] = None,
    soft_tissue_profiles: Optional[Dict[str, Any]] = None,
) -> str:
    """Serialize a complete, lint-clean Tier 1 `body_profile.toml` matching `BodyProfileSpec`.

    With a live rig `calibration`, the oral / pelvic corridor sockets use the engine-true
    `face.mouth_center` / `pelvis.corridor_entry` landmark frames instead of the template defaults.
    """
    clean_id = _sanitize_body_id(body_id)
    tpl_id = template_id or f"{clean_id}.shared-swap"
    frames = corridor_frames(calibration)
    oral_entry: Vec3 = frames["oral"]["entry"]
    pel_entry: Vec3 = frames["pelvic"]["entry"]
    pel_pitch_deg: float = float(frames["pelvic"]["pitch_deg"])
    vag_entry: Vec3 = frames["vaginal"]["entry"]
    vag_pitch_deg: float = float(frames["vaginal"]["pitch_deg"])
    anal_entry: Vec3 = frames["anal"]["entry"]
    anal_pitch_deg: float = float(frames["anal"]["pitch_deg"])

    def _rel(template_pt: Vec3, template_entry: Vec3, entry: Vec3) -> Vec3:
        """Move a template waypoint rigidly with its corridor entry (identity for the template defaults)."""
        if entry == template_entry:
            return template_pt
        return _v_add(entry, _v_sub(template_pt, template_entry))

    # Classify canonical `@role:aux.*` bones (strictly `@role:aux.*` prefix -> zero linter warnings).
    grouped_aux: Dict[str, List[str]] = {}
    for bname in bone_names:
        role = classify_aux_bone_role(bname)
        if role is not None:
            lst = grouped_aux.setdefault(role, [])
            if bname not in lst:
                lst.append(bname)

    lines: List[str] = [
        "#:schema ../../schemas/body_profile.schema.json",
        "schema_version = 1",
        "",
        "[body]",
        f"id = {_toml_str(clean_id)}",
        f"name = {_toml_str(name)}",
        f"version = {_toml_str(version)}",
        f"description = {_toml_str('Generated by Backlot 1-Click Tier 1 Body Kit (4-bone RAGE skinning + local SDF corridors)')}",
        "",
        "[match]",
        f"skeleton_sig_hashes = [{', '.join(str(int(h)) for h in skeleton_sig_hashes)}]",
        f"base_body_upper_hashes = [{', '.join(str(int(h)) for h in base_body_upper_hashes)}]",
        f"base_body_lower_hashes = [{', '.join(str(int(h)) for h in base_body_lower_hashes)}]",
        "",
        "[metrics_mm]",
    ]

    metric_order = (
        "pelvis_height_mm",
        "shoulder_height_mm",
        "shoulder_width_mm",
        "arm_span_mm",
        "upper_leg_mm",
        "lower_leg_mm",
        "heel_offset_mm",
        "chest_anterior_mm",
        "chest_posterior_mm",
        "chest_width_mm",
        "belly_anterior_mm",
        "belly_posterior_mm",
        "waist_width_mm",
        "pelvis_anterior_mm",
        "pelvis_posterior_mm",
        "hip_width_mm",
        "arm_radius_mm",
        "thigh_radius_mm",
    )
    for key in metric_order:
        if key in metrics_mm:
            lines.append(f"{key} = {int(metrics_mm[key])}")

    # [weight_morph]
    lines.extend(
        [
            "",
            "[weight_morph]",
            "muscular_factor = 0.0",
            "",
            "[weight_morph.skinny]",
            "chest_anterior_mm = -18.0",
            "belly_anterior_mm = -22.0",
            "pelvis_posterior_mm = -18.0",
            "hip_width_mm = -30.0",
            "thigh_radius_mm = -12.0",
            "",
            "[weight_morph.heavy]",
            "chest_anterior_mm = 26.0",
            "belly_anterior_mm = 48.0",
            "pelvis_posterior_mm = 30.0",
            "hip_width_mm = 50.0",
            "thigh_radius_mm = 20.0",
            "",
            "[weight_morph.muscular]",
            "chest_anterior_mm = 12.0",
            "chest_width_mm = 25.0",
            "shoulder_width_mm = 30.0",
            "arm_radius_mm = 10.0",
            "thigh_radius_mm = 12.0",
        ]
    )

    # [aux_bones]
    if grouped_aux:
        lines.extend(["", "[aux_bones]"])
        for role in sorted(grouped_aux.keys()):
            names = sorted(grouped_aux[role])
            if len(names) == 1:
                lines.append(f"{_toml_str(role)} = {_toml_str(names[0])}")
            else:
                rendered = "[" + ", ".join(_toml_str(n) for n in names) + "]"
                lines.append(f"{_toml_str(role)} = {rendered}")

    # [sockets.oral_cavity]
    oral_mid = _rel((0.0, -0.030, 0.042), _TEMPLATE_ORAL_ENTRY_LOCAL, oral_entry)
    oral_deep = _rel((0.0, -0.025, 0.055), _TEMPLATE_ORAL_ENTRY_LOCAL, oral_entry)
    lines.extend(
        [
            "",
            "[sockets.oral_cavity]",
            'parent_bone = "SKEL_Head"',
            f"offset_local = {_toml_float_list(oral_entry)}",
            f"rotation_deg = {_toml_float_list((0.0, 0.0, 0.0))}",
            'proxy_part = "head"',
            'kind = "corridor"',
            "entry_radius_m = 0.025",
            "min_depth_m = 0.015",
            "max_depth_m = 0.120",
            f"curve_bend_deg = {_toml_float_list((12.0, 0.0))}",
            "hold_aim_angle_deg = 32.0",
            "approach_angle_deg = 120.0",
            'sdf_path = "sdfs/head_oral.bsdf"',
            "",
            "[sockets.oral_cavity.biomechanics]",
            "firmness = 0.42",
            "friction = 0.30",
            "responsiveness = 0.65",
            "",
            "[[sockets.oral_cavity.depth_waypoints]]",
            "depth_m = 0.0",
            'bone = "SKEL_Head"',
            f"offset_local = {_toml_float_list(oral_entry)}",
            "radius_m = 0.025",
            "",
            "[[sockets.oral_cavity.depth_waypoints]]",
            "depth_m = 0.065",
            'bone = "SKEL_Head"',
            f"offset_local = {_toml_float_list(oral_mid)}",
            "radius_m = 0.022",
            "",
            "[[sockets.oral_cavity.depth_waypoints]]",
            "depth_m = 0.115",
            'bone = "SKEL_Neck_1"',
            f"offset_local = {_toml_float_list(oral_deep)}",
            "radius_m = 0.019",
        ]
    )

    # [sockets.pelvic_corridor]
    lines.extend(
        [
            "",
            "[sockets.pelvic_corridor]",
            'parent_bone = "SKEL_Pelvis"',
            f"offset_local = {_toml_float_list(pel_entry)}",
            f"rotation_deg = {_toml_float_list((pel_pitch_deg, 0.0, 0.0))}",
            'proxy_part = "pelvis"',
            'kind = "corridor"',
            "entry_radius_m = 0.024",
            "min_depth_m = 0.015",
            "max_depth_m = 0.135",
            f"curve_bend_deg = {_toml_float_list((10.0, 0.0))}",
            "hold_aim_angle_deg = 34.0",
            "approach_angle_deg = 120.0",
            'sdf_path = "sdfs/pelvis_corridor.bsdf"',
            "",
            "[sockets.pelvic_corridor.biomechanics]",
            "firmness = 0.48",
            "friction = 0.35",
            "responsiveness = 0.62",
            "",
            "[[sockets.pelvic_corridor.depth_waypoints]]",
            "depth_m = 0.0",
            'bone = "SKEL_Pelvis"',
            f"offset_local = {_toml_float_list(pel_entry)}",
            "radius_m = 0.024",
            "",
            "[[sockets.pelvic_corridor.depth_waypoints]]",
            "depth_m = 0.060",
            'bone = "AUX_pelvis_canal_01"',
            f"offset_local = {_toml_float_list((0.0, 0.0, 0.0))}",
            "radius_m = 0.022",
            "",
            "[[sockets.pelvic_corridor.depth_waypoints]]",
            "depth_m = 0.120",
            'bone = "AUX_pelvis_canal_02"',
            f"offset_local = {_toml_float_list((0.0, 0.0, 0.0))}",
            "radius_m = 0.020",
        ]
    )

    # [sockets.mouth_entry] (canonical 3-orifice alias mapped to head_oral.bsdf)
    lines.extend(
        [
            "",
            "[sockets.mouth_entry]",
            'parent_bone = "SKEL_Head"',
            f"offset_local = {_toml_float_list(oral_entry)}",
            f"rotation_deg = {_toml_float_list((0.0, 0.0, 0.0))}",
            'proxy_part = "head"',
            'kind = "corridor"',
            "entry_radius_m = 0.025",
            "min_depth_m = 0.015",
            "max_depth_m = 0.120",
            f"curve_bend_deg = {_toml_float_list((12.0, 0.0))}",
            "hold_aim_angle_deg = 32.0",
            "approach_angle_deg = 120.0",
            'sdf_path = "sdfs/head_oral.bsdf"',
            "",
            "[sockets.mouth_entry.biomechanics]",
            "firmness = 0.42",
            "friction = 0.30",
            "responsiveness = 0.65",
            "",
            "[[sockets.mouth_entry.depth_waypoints]]",
            "depth_m = 0.0",
            'bone = "SKEL_Head"',
            f"offset_local = {_toml_float_list(oral_entry)}",
            "radius_m = 0.025",
            "",
            "[[sockets.mouth_entry.depth_waypoints]]",
            "depth_m = 0.065",
            'bone = "SKEL_Head"',
            f"offset_local = {_toml_float_list(oral_mid)}",
            "radius_m = 0.022",
            "",
            "[[sockets.mouth_entry.depth_waypoints]]",
            "depth_m = 0.115",
            'bone = "SKEL_Neck_1"',
            f"offset_local = {_toml_float_list(oral_deep)}",
            "radius_m = 0.019",
        ]
    )

    # [sockets.vaginal_entry]
    lines.extend(
        [
            "",
            "[sockets.vaginal_entry]",
            'parent_bone = "SKEL_Pelvis"',
            f"offset_local = {_toml_float_list(vag_entry)}",
            f"rotation_deg = {_toml_float_list((vag_pitch_deg, 0.0, 0.0))}",
            'proxy_part = "pelvis"',
            'kind = "corridor"',
            "entry_radius_m = 0.024",
            "min_depth_m = 0.015",
            "max_depth_m = 0.125",
            f"curve_bend_deg = {_toml_float_list((10.0, 0.0))}",
            "hold_aim_angle_deg = 34.0",
            "approach_angle_deg = 120.0",
            'sdf_path = "sdfs/vaginal_corridor.bsdf"',
            "",
            "[sockets.vaginal_entry.biomechanics]",
            "firmness = 0.48",
            "friction = 0.35",
            "responsiveness = 0.62",
            "",
            "[[sockets.vaginal_entry.depth_waypoints]]",
            "depth_m = 0.0",
            'bone = "SKEL_Pelvis"',
            f"offset_local = {_toml_float_list(vag_entry)}",
            "radius_m = 0.024",
            "",
            "[[sockets.vaginal_entry.depth_waypoints]]",
            "depth_m = 0.055",
            'bone = "AUX_pelvis_canal_01"',
            f"offset_local = {_toml_float_list((0.0, 0.0, 0.0))}",
            "radius_m = 0.021",
            "",
            "[[sockets.vaginal_entry.depth_waypoints]]",
            "depth_m = 0.115",
            'bone = "AUX_pelvis_canal_02"',
            f"offset_local = {_toml_float_list((0.0, 0.0, 0.0))}",
            "radius_m = 0.019",
        ]
    )

    # [sockets.anal_entry] (posterior corridor: +Y outward, -Y inward)
    anal_mid = _v_add(anal_entry, (0.0, -0.045, 0.002))
    anal_deep = _v_add(anal_entry, (0.0, -0.090, 0.004))
    lines.extend(
        [
            "",
            "[sockets.anal_entry]",
            'parent_bone = "SKEL_Pelvis"',
            f"offset_local = {_toml_float_list(anal_entry)}",
            f"rotation_deg = {_toml_float_list((anal_pitch_deg, 0.0, 180.0))}",
            'proxy_part = "pelvis"',
            'kind = "corridor"',
            "entry_radius_m = 0.017",
            "min_depth_m = 0.012",
            "max_depth_m = 0.105",
            f"curve_bend_deg = {_toml_float_list((8.0, 0.0))}",
            "hold_aim_angle_deg = 30.0",
            "approach_angle_deg = 110.0",
            'sdf_path = "sdfs/anal_corridor.bsdf"',
            "",
            "[sockets.anal_entry.biomechanics]",
            "firmness = 0.62",
            "friction = 0.42",
            "responsiveness = 0.54",
            "",
            "[[sockets.anal_entry.depth_waypoints]]",
            "depth_m = 0.0",
            'bone = "SKEL_Pelvis"',
            f"offset_local = {_toml_float_list(anal_entry)}",
            "radius_m = 0.017",
            "",
            "[[sockets.anal_entry.depth_waypoints]]",
            "depth_m = 0.045",
            'bone = "SKEL_Pelvis"',
            f"offset_local = {_toml_float_list(anal_mid)}",
            "radius_m = 0.017",
            "",
            "[[sockets.anal_entry.depth_waypoints]]",
            "depth_m = 0.090",
            'bone = "SKEL_Pelvis"',
            f"offset_local = {_toml_float_list(anal_deep)}",
            "radius_m = 0.016",
        ]
    )

    # [sockets.pelvic_probe]
    if include_probe_socket:
        lines.extend(
            [
                "",
                "[sockets.pelvic_probe]",
                'parent_bone = "SKEL_Pelvis"',
                f"offset_local = {_toml_float_list((0.0, -0.105, -0.002))}",
                f"rotation_deg = {_toml_float_list((0.0, 0.0, 0.0))}",
                'proxy_part = "pelvis"',
                'kind = "chain"',
                'chain_bones = ["AUX_genital_01", "AUX_genital_02", "AUX_genital_03"]',
                f"segment_radii_m = {_toml_float_list((0.022, 0.020, 0.017))}",
                f"segment_lengths_m = {_toml_float_list((0.048, 0.047, 0.046))}",
                "max_bend_per_joint_deg = 24.0",
                "bend_cone_range_deg = 32.0",
                "compliance = 0.35",
            ]
        )

    # [custom_landmarks.*] and [soft_tissue_profiles.*] (Stage 0 universal custom anatomy)
    lines.extend(serialize_custom_landmarks_toml(custom_landmarks))
    lines.extend(serialize_soft_tissue_profiles_toml(soft_tissue_profiles))

    # [[spring_bones]]
    spring_entries = [
        ("chest_l", "@role:aux.chest_l", 3.8, 0.48, 22.0, 15.0, "chest_r", 0.18, 0.25),
        ("chest_r", "@role:aux.chest_r", 3.8, 0.48, 22.0, 15.0, "chest_l", 0.18, 0.25),
        ("belly", "@role:aux.belly", 3.2, 0.56, 16.0, 10.0, None, 0.0, 0.20),
        ("glute_l", "@role:aux.glute_l", 4.2, 0.52, 18.0, 12.0, "glute_r", 0.20, 0.22),
        ("glute_r", "@role:aux.glute_r", 4.2, 0.52, 18.0, 12.0, "glute_l", 0.20, 0.22),
    ]
    for sid, sbone, freq, damp, max_off, max_rot, coupled, c_str, sq_str in spring_entries:
        lines.extend(
            [
                "",
                "[[spring_bones]]",
                f"id = {_toml_str(sid)}",
                f"bone = {_toml_str(sbone)}",
                f"freq_hz = {freq:.2f}",
                f"damping = {damp:.2f}",
                f"max_offset_mm = {max_off:.1f}",
                f"max_rot_deg = {max_rot:.1f}",
                "soft_clamp = true",
                f"squash_strength = {sq_str:.2f}",
                "adaptive_damping = true",
            ]
        )
        if coupled is not None:
            lines.append(f"coupled_with = {_toml_str(coupled)}")
            lines.append(f"coupling_strength = {c_str:.2f}")

    # [sdf_overrides]
    lines.extend(
        [
            "",
            "[sdf_overrides]",
            'oral_cavity = "sdfs/head_oral.bsdf"',
            'mouth_entry = "sdfs/head_oral.bsdf"',
            'pelvic_corridor = "sdfs/pelvis_corridor.bsdf"',
            'vaginal_entry = "sdfs/vaginal_corridor.bsdf"',
            'vaginal_corridor = "sdfs/vaginal_corridor.bsdf"',
            'anal_entry = "sdfs/anal_corridor.bsdf"',
            'anal_corridor = "sdfs/anal_corridor.bsdf"',
        ]
    )

    # [garment_refit]
    lines.extend(
        [
            "",
            "[garment_refit]",
            'default_mode = "natural"',
            "",
            "[garment_refit.compressed]",
            "radial_scale = 0.88",
            "anterior_scale = 0.84",
            "posterior_scale = 0.94",
            "width_scale = 0.92",
            "spring_amplitude_scale = 0.42",
            "spring_damping_mult = 1.45",
            "",
            "[garment_refit.squished]",
            "radial_scale = 0.93",
            "anterior_scale = 0.90",
            "posterior_scale = 0.96",
            "width_scale = 0.95",
            "spring_amplitude_scale = 0.65",
            "spring_damping_mult = 1.25",
            "",
            "[garment_refit.rigid_armor]",
            "radial_scale = 1.04",
            "anterior_scale = 1.04",
            "posterior_scale = 1.04",
            "width_scale = 1.04",
            "spring_amplitude_scale = 0.05",
            "spring_damping_mult = 2.50",
        ]
    )

    # [body_swap] (Shared-base-body NPC component-swap template)
    lines.extend(
        [
            "",
            "[body_swap]",
            f"template_id = {_toml_str(tpl_id)}",
            'trigger = "on_slot_exposed"',
            "allow_unique_story_peds = false",
            "tier2_fallback_on_unmatched = true",
            "",
            "[body_swap.preservation]",
            "preserve_head = true",
            "preserve_hair = true",
            "preserve_face_features = true",
            "preserve_skin_tone = true",
            "preserve_body_morphs = true",
            "preserve_voice = true",
            "preserve_unexposed_clothing = true",
            "",
            "[body_swap.slots.upper_torso]",
            f"component_id = {int(upper_component_id)}",
            f"drawable_id = {int(upper_drawable_id)}",
            "texture_id = 0",
            "palette_id = 0",
            f"vfs_virtual_path = {_toml_str(f'backlot/bodies/{clean_id}/upper_torso.ydd')}",
            "preserve_skin_tint = true",
            "",
            "[body_swap.slots.lower_body]",
            f"component_id = {int(lower_component_id)}",
            f"drawable_id = {int(lower_drawable_id)}",
            "texture_id = 0",
            "palette_id = 0",
            f"vfs_virtual_path = {_toml_str(f'backlot/bodies/{clean_id}/lower_body.ydd')}",
            "preserve_skin_tint = true",
            "",
        ]
    )

    return "\n".join(lines)


def export_body_pack_pure(
    out_dir: Path,
    body_id: str = "backlot.tier1-shared-base",
    name: str = "Backlot Tier 1 Shared Base Body",
    variant: str = "dual",
    vertices: Optional[Sequence[Vec3]] = None,
    bone_segments: Optional[Dict[str, Tuple[Vec3, Vec3]]] = None,
    bsdf_dims: Tuple[int, int, int] = (16, 16, 16),
    bsdf_voxel_size_mm: float = 8.0,
    calibration: Optional[Dict[str, Any]] = None,
    custom_landmarks: Optional[Dict[str, Any]] = None,
    soft_tissue_profiles: Optional[Dict[str, Any]] = None,
    include_orifice_bones: bool = False,
    bmesh_bytes: Optional[bytes] = None,
    bmesh_meta: Optional[Dict[str, Any]] = None,
) -> Dict[str, Any]:
    """Pure-Python 1-click body pack exporter (metrics + weight audit + `.bmesh` + `.bsdf` grids + `body_profile.toml`)."""
    out_dir = Path(out_dir).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    include_probe = variant in ("initiator", "dual")

    if vertices is None:
        verts, _faces = generate_mannequin_mesh_data(variant=variant, include_probe=include_probe)
        if calibration is not None:
            verts = calibrate_template_mesh(verts, calibration, include_probe_chain=include_probe)
    else:
        verts = list(vertices)

    effective_segments = bone_segments
    if effective_segments is None and calibration is not None:
        effective_segments = calibrated_tier1_layout(calibration, include_probe_chain=include_probe)["segments"]

    capsules = build_default_bone_capsules(
        bone_segments=effective_segments,
        include_probe_chain=include_probe,
        include_orifice_bones=include_orifice_bones,
    )
    weights = compute_vertex_weights(verts, capsules, max_influences=4)
    expected_aux = [hb.name for hb in TIER1_HELPER_BONE_SPEC if (not hb.probe_only or include_probe)]
    if include_orifice_bones:
        expected_aux.extend(hb.name for hb in ORIFICE_HELPER_BONE_SPEC)
    weight_audit = audit_vertex_weights(weights, expected_aux_bones=expected_aux, max_influences=4)

    bone_heads = (
        {k: v[0] for k, v in effective_segments.items()}
        if effective_segments is not None
        else {
            spec[0]: spec[2]
            for spec in get_tier1_bone_specs(
                include_probe_chain=include_probe,
                calibration=calibration,
                include_orifice_bones=include_orifice_bones,
            )
        }
    )
    if include_orifice_bones:
        for spec in get_orifice_helper_bone_specs(calibration=calibration):
            bone_heads.setdefault(spec[0], spec[2])
    metrics_mm = measure_body_metrics_mm(verts, bone_heads=bone_heads, calibration=calibration)
    bsdf_info = bake_standard_corridor_bsdfs(
        out_dir / "sdfs", dims=bsdf_dims, voxel_size_mm=bsdf_voxel_size_mm, calibration=calibration
    )

    if bmesh_bytes is None and vertices is None:
        bmesh_bytes, bmesh_meta = build_pure_bmesh_from_mannequin(
            variant=variant,
            calibration=calibration,
            bone_segments=effective_segments,
            include_orifice_bones=include_orifice_bones,
        )

    bmesh_path: Optional[Path] = None
    if bmesh_bytes is not None:
        bmesh_path = out_dir / "body.bmesh"
        bmesh_path.write_bytes(bmesh_bytes)
        if bmesh_meta is None:
            decoded_bm = decode_bmesh_bytes(bmesh_bytes)
            bmesh_meta = {
                "vertex_count": decoded_bm["vertex_count"],
                "triangle_count": decoded_bm["index_count"] // 3,
                "bone_count": decoded_bm["bone_count"],
                "morph_count": decoded_bm["morph_count"],
                "material_count": decoded_bm["material_count"],
                "checksum_hex": f"0x{decoded_bm['checksum']:016x}",
            }

    toml_text = serialize_tier1_body_profile_toml(
        body_id=body_id,
        name=name,
        metrics_mm=metrics_mm,
        bone_names=bone_heads.keys(),
        include_probe_socket=include_probe,
        calibration=calibration,
        custom_landmarks=custom_landmarks,
        soft_tissue_profiles=soft_tissue_profiles,
    )
    profile_path = out_dir / "body_profile.toml"
    profile_path.write_text(toml_text, encoding="utf-8")

    report: Dict[str, Any] = {
        "body_id": _sanitize_body_id(body_id),
        "variant": variant,
        "profile_path": str(profile_path),
        "metrics_mm": metrics_mm,
        "weight_audit": weight_audit,
        "bsdfs": bsdf_info,
        "bone_count": len(bone_heads),
    }
    if bmesh_path is not None and bmesh_meta is not None:
        report["bmesh_path"] = str(bmesh_path)
        report["bmesh"] = {
            "rel_path": "body.bmesh",
            "abs_path": str(bmesh_path),
            "bytes": len(bmesh_bytes),
            **bmesh_meta,
        }
    if calibration is not None:
        report["calibration_profile"] = str(calibration.get("engine_profile", "unknown"))
    report_path = out_dir / "body_kit_report.json"
    report_path.write_text(json.dumps(report, indent=2), encoding="utf-8")
    return report


# ---------------------------------------------------------------------------
# Blender 4.x / 5.3 Implementation (`bpy` Builders, Binder, Exporter, & Add-on UI)
# ---------------------------------------------------------------------------
def build_tier1_rig(
    name: str = "rage9_biped_tier1",
    include_probe_chain: bool = True,
    clear_scene: bool = False,
    calibration: Optional[Dict[str, Any]] = None,
) -> object:
    """Create the canonical `rage9_biped_v1` + 24 Tier 1 helper-bone armature in Blender.

    When `calibration` (a parsed `rig_calibration.json`) is supplied, core pivots and helper bones are placed
    at the engine's exact calibrated coordinates and `arm_obj["backlot_calibration_profile"]` is recorded.
    """
    if not HAS_BPY:
        raise RuntimeError("build_tier1_rig() requires Blender (bpy unavailable)")

    scene = bpy.context.scene
    scene.unit_settings.system = "METRIC"
    scene.unit_settings.scale_length = 1.0
    scene.render.fps = 30
    scene.render.fps_base = 1.0

    if clear_scene:
        bpy.ops.object.select_all(action="SELECT")
        bpy.ops.object.delete(use_global=False)

    arm_data = bpy.data.armatures.new(name)
    arm_data.display_type = "OCTAHEDRAL"
    arm_obj = bpy.data.objects.new(name, arm_data)
    scene.collection.objects.link(arm_obj)

    bpy.context.view_layer.objects.active = arm_obj
    arm_obj.select_set(True)

    bpy.ops.object.mode_set(mode="EDIT")
    edit_bones = arm_data.edit_bones
    created: Dict[str, object] = {}
    for bname, parent_name, head, tail, use_connect in get_tier1_bone_specs(
        include_probe_chain=include_probe_chain,
        calibration=calibration,
    ):
        eb = edit_bones.new(bname)
        eb.head = head
        eb.tail = tail
        eb.use_deform = bname != "SKEL_ROOT"
        if parent_name is not None and parent_name in created:
            eb.parent = created[parent_name]
            eb.use_connect = use_connect
        created[bname] = eb
    bpy.ops.object.mode_set(mode="OBJECT")

    # Tag custom semantic role properties on helper bones & rig metadata
    arm_obj["backlot_rig_profile"] = "rage9_biped_v1_tier1"
    arm_obj["backlot_tier1_body_kit"] = True
    arm_obj["backlot_role"] = "receiver" if not include_probe_chain else "initiator"
    if calibration is not None:
        arm_obj["backlot_calibration_profile"] = str(calibration.get("engine_profile", "unknown"))
        arm_obj["backlot_calibration_build"] = str(calibration.get("game_build", ""))

    for pbone in arm_obj.pose.bones:
        pbone.rotation_mode = "QUATERNION"
    for bone in arm_data.bones:
        hb = TIER1_HELPER_BONE_MAP.get(bone.name)
        if hb is not None:
            bone["backlot_role"] = hb.role
            bone["backlot_region"] = hb.region

    bpy.context.view_layer.update()
    return arm_obj


def bind_mesh_to_tier1_rig(
    mesh_obj: object,
    arm_obj: object,
    max_influences: int = 4,
) -> Dict[str, Any]:
    """Bind `mesh_obj` to `arm_obj` using smooth C2 Wendland capsule weights (max 4 bones/vert)."""
    if not HAS_BPY:
        raise RuntimeError("bind_mesh_to_tier1_rig() requires Blender (bpy unavailable)")

    bpy.context.view_layer.update()
    mesh_mat = mesh_obj.matrix_world
    arm_mat = arm_obj.matrix_world

    world_verts: List[Vec3] = []
    for v in mesh_obj.data.vertices:
        wp = mesh_mat @ v.co
        world_verts.append((float(wp.x), float(wp.y), float(wp.z)))

    bone_segments: Dict[str, Tuple[Vec3, Vec3]] = {}
    include_probe = False
    for b in arm_obj.data.bones:
        if b.name == "SKEL_ROOT":
            continue
        if b.name.startswith("AUX_genital_"):
            include_probe = True
        h = arm_mat @ b.head_local
        t = arm_mat @ b.tail_local
        bone_segments[b.name] = ((float(h.x), float(h.y), float(h.z)), (float(t.x), float(t.y), float(t.z)))

    include_orifice = any(b.name in ORIFICE_HELPER_BONE_MAP for b in arm_obj.data.bones)
    capsules = build_default_bone_capsules(
        bone_segments=bone_segments,
        include_probe_chain=include_probe,
        include_orifice_bones=include_orifice,
    )
    weights = compute_vertex_weights(world_verts, capsules, max_influences=max_influences)

    # Clear existing vertex groups and rebuild cleanly for all deform bones
    mesh_obj.vertex_groups.clear()
    vgroups: Dict[str, object] = {}
    for cap in capsules:
        vgroups[cap.name] = mesh_obj.vertex_groups.new(name=cap.name)

    for v_idx, infls in enumerate(weights):
        for bname, weight in infls:
            vgroups[bname].add([v_idx], float(weight), "REPLACE")

    # Parent mesh to armature and ensure a single clean Armature modifier
    mesh_obj.parent = arm_obj
    arm_mod = None
    for mod in mesh_obj.modifiers:
        if mod.type == "ARMATURE":
            arm_mod = mod
            break
    if arm_mod is None:
        arm_mod = mesh_obj.modifiers.new(name="BacklotTier1Armature", type="ARMATURE")
    arm_mod.object = arm_obj
    arm_mod.use_vertex_groups = True

    expected_aux = [hb.name for hb in TIER1_HELPER_BONE_SPEC if hb.name in bone_segments]
    return audit_vertex_weights(weights, expected_aux_bones=expected_aux, max_influences=max_influences)


_BLENDER_MATERIAL_SPECS: Tuple[Tuple[str, Tuple[float, float, float, float], float, float], ...] = (
    ("Skin", (0.74, 0.63, 0.56, 1.0), 0.55, 0.35),
    ("OralLip", (0.58, 0.27, 0.26, 1.0), 0.42, 0.30),
    ("OralMucosa", (0.26, 0.09, 0.10, 1.0), 0.78, 0.20),
    ("VaginalRim", (0.56, 0.26, 0.27, 1.0), 0.45, 0.28),
    ("VaginalCanal", (0.24, 0.08, 0.10, 1.0), 0.80, 0.18),
    ("AnalRim", (0.48, 0.25, 0.23, 1.0), 0.50, 0.25),
    ("AnalCanal", (0.20, 0.08, 0.08, 1.0), 0.85, 0.15),
    ("Limbs", (0.70, 0.60, 0.54, 1.0), 0.58, 0.32),
)


def build_tier1_test_mannequin(
    name: str = "Backlot_Tier1_Mannequin",
    variant: str = "dual",
    arm_obj: Optional[object] = None,
    bind_weights: bool = True,
    calibration: Optional[Dict[str, Any]] = None,
) -> Tuple[object, Optional[Dict[str, Any]]]:
    """Build a watertight 3-orifice anatomical Tier 1 mannequin in Blender with 8 materials,
    UVs, 15 semantic Shape Keys (`MORPH_CHANNELS`), and optional rig skinning.
    """
    if not HAS_BPY:
        raise RuntimeError("build_tier1_test_mannequin() requires Blender (bpy unavailable)")

    include_probe = variant in ("initiator", "dual")
    verts, faces, face_mats, morphs = generate_mannequin_with_morphs(
        variant=variant, include_probe=include_probe, calibration=calibration
    )

    mesh_data = bpy.data.meshes.new(f"{name}_Mesh")
    mesh_data.from_pydata(verts, [], faces)
    mesh_data.update()

    n_polys = len(mesh_data.polygons)
    if n_polys == len(face_mats) and n_polys > 0:
        mesh_data.polygons.foreach_set("material_index", face_mats)
        mesh_data.polygons.foreach_set("use_smooth", [True] * n_polys)

    # Recalculate clean outward normals on watertight manifold via bmesh (preserves topology & material_index)
    bm = bmesh.new()
    bm.from_mesh(mesh_data)
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    for f in bm.faces:
        f.smooth = True
    bm.to_mesh(mesh_data)
    bm.free()

    # Deterministic UV map
    uvs = _build_mannequin_uvs(verts)
    uv_layer = mesh_data.uv_layers.new(name="UVMap")
    for poly in mesh_data.polygons:
        for loop_idx in poly.loop_indices:
            vi = mesh_data.loops[loop_idx].vertex_index
            uv_layer.data[loop_idx].uv = uvs[vi]
    mesh_data.update()

    mesh_obj = bpy.data.objects.new(name, mesh_data)
    bpy.context.scene.collection.objects.link(mesh_obj)
    if calibration is not None:
        mesh_obj["backlot_calibration_profile"] = str(calibration.get("engine_profile", "unknown"))

    for suffix, color, rough, spec in _BLENDER_MATERIAL_SPECS:
        mat = bpy.data.materials.new(name=f"{name}_{suffix}")
        if getattr(mat, "node_tree", None) is None:
            mat.use_nodes = True
        bsdf = mat.node_tree.nodes.get("Principled BSDF") if mat.node_tree is not None else None
        if bsdf is not None:
            bsdf.inputs["Base Color"].default_value = color
            bsdf.inputs["Roughness"].default_value = rough
            spec_inp = bsdf.inputs.get("Specular IOR Level") or bsdf.inputs.get("Specular")
            if spec_inp is not None:
                spec_inp.default_value = spec
        mesh_obj.data.materials.append(mat)

    # Add Basis + all 15 semantic corrective Shape Keys (`MORPH_CHANNELS`)
    mesh_obj.shape_key_add(name="Basis", from_mix=False)
    for mname in MORPH_CHANNELS:
        kb = mesh_obj.shape_key_add(name=mname, from_mix=False)
        deformed_flat: List[float] = [c for p in verts for c in p]
        for vi, dpos, _dnorm in morphs.get(mname, ()):
            base = vi * 3
            deformed_flat[base] += dpos[0]
            deformed_flat[base + 1] += dpos[1]
            deformed_flat[base + 2] += dpos[2]
        kb.data.foreach_set("co", deformed_flat)

    audit = None
    if bind_weights and arm_obj is not None:
        audit = bind_mesh_to_tier1_rig(mesh_obj, arm_obj, max_influences=4)

    return (mesh_obj, audit)


def add_orifice_helper_bones(
    arm_obj: object,
    calibration: Optional[Dict[str, Any]] = None,
) -> List[str]:
    """Add standardized `AUX_PELVIS_RING_*`, `AUX_LABIA_*`, `AUX_SPHINCTER_RING`, and `AUX_PERINEUM`
    bones onto an existing Blender Armature with `@role:aux.*` semantic tags and translation-enabled metadata.
    """
    if not HAS_BPY:
        raise RuntimeError("add_orifice_helper_bones() requires Blender (bpy unavailable)")
    if arm_obj is None or getattr(arm_obj, "type", None) != "ARMATURE":
        raise ValueError("add_orifice_helper_bones() requires an ARMATURE object")

    bpy.context.view_layer.objects.active = arm_obj
    arm_obj.select_set(True)  # type: ignore[attr-defined]
    bpy.ops.object.mode_set(mode="EDIT")
    edit_bones = arm_obj.data.edit_bones  # type: ignore[attr-defined]
    added: List[str] = []
    for bname, parent_name, head, tail, use_connect in get_orifice_helper_bone_specs(calibration=calibration):
        if bname in edit_bones:
            continue
        eb = edit_bones.new(bname)
        eb.head = head
        eb.tail = tail
        eb.use_deform = True
        if parent_name and parent_name in edit_bones:
            eb.parent = edit_bones[parent_name]
            eb.use_connect = use_connect
        added.append(bname)
    bpy.ops.object.mode_set(mode="OBJECT")

    for bname in added:
        hb = ORIFICE_HELPER_BONE_MAP[bname]
        db = arm_obj.data.bones.get(bname)  # type: ignore[attr-defined]
        pb = arm_obj.pose.bones.get(bname)  # type: ignore[attr-defined]
        if db is not None:
            db["backlot_aux_role"] = hb.role
            db["backlot_export_translation"] = True
        if pb is not None:
            pb.rotation_mode = "QUATERNION"
            pb["backlot_aux_role"] = hb.role
            pb["backlot_export_translation"] = True
    bpy.context.view_layer.update()
    return added


def collect_scene_custom_landmarks(
    scene: Any,
    arm_obj: Optional[object] = None,
) -> Dict[str, CustomLandmarkSpec]:
    """Collect `[custom_landmarks.<name>]` declarations authored as `LANDMARK_*` empties in Blender."""
    out: Dict[str, CustomLandmarkSpec] = {}
    if not HAS_BPY or scene is None:
        return out
    for obj in scene.objects:
        if obj.type != "EMPTY":
            continue
        lm_id = obj.get("backlot_custom_landmark_id", None)
        if not lm_id:
            continue
        parent_bone = (
            str(obj.parent_bone).strip()
            if getattr(obj, "parent_type", None) == "BONE" and getattr(obj, "parent_bone", "")
            else str(obj.get("backlot_parent_bone", "SKEL_Pelvis")).strip() or "SKEL_Pelvis"
        )
        # Compute offset relative to parent bone rest head in armature space
        ref_arm = obj.parent if (obj.parent is not None and obj.parent.type == "ARMATURE") else arm_obj
        w_pos = obj.matrix_world.to_translation()
        if ref_arm is not None and parent_bone in ref_arm.data.bones:  # type: ignore[attr-defined]
            bone_world = (ref_arm.matrix_world @ ref_arm.data.bones[parent_bone].matrix_local).to_translation()  # type: ignore[attr-defined]
            off = w_pos - bone_world
        else:
            off = w_pos
        rot_m = obj.matrix_world.to_3x3().normalized()
        fwd_v = rot_m @ Vector((0.0, -1.0, 0.0))
        up_v = rot_m @ Vector((0.0, 0.0, 1.0))
        raw_radii = obj.get("backlot_default_opening_radii_m", None)
        radii = (
            (float(raw_radii[0]), float(raw_radii[1]))
            if raw_radii is not None and len(raw_radii) == 2
            else None
        )
        spec = build_custom_landmark_spec(
            name=str(lm_id),
            parent_bone=parent_bone,
            offset_local_m=(float(off.x), float(off.y), float(off.z)),
            forward_local=(float(fwd_v.x), float(fwd_v.y), float(fwd_v.z)),
            up_local=(float(up_v.x), float(up_v.y), float(up_v.z)),
            default_opening_radii_m=radii,
        )
        out[spec.name] = spec
    return out


def collect_scene_soft_tissue_profiles(
    scene: Any,
    arm_obj: Optional[object] = None,
) -> Dict[str, SoftTissueProfileSpec]:
    """Collect `[soft_tissue_profiles.<name>]` entries stored on `arm_obj` or `scene`."""
    out: Dict[str, SoftTissueProfileSpec] = {}
    for src in (arm_obj, scene):
        if src is None or not hasattr(src, "get"):
            continue
        raw = src.get("backlot_soft_tissue_profiles_json", None)
        if not raw:
            continue
        try:
            data = json.loads(str(raw)) if isinstance(raw, str) else raw
        except Exception:
            continue
        if isinstance(data, dict):
            for name, entry in data.items():
                if isinstance(entry, dict):
                    spec = build_soft_tissue_profile_spec(
                        name=str(entry.get("name") or name),
                        preset=str(entry.get("preset", "custom")),
                        entry_radii_m=entry.get("entry_radii_m"),
                        yield_threshold=float(entry.get("yield_threshold", 0.15)),
                        compliance=float(entry.get("compliance", 0.55)),
                        viscoelastic_creep_sec=float(entry.get("viscoelastic_creep_sec", 0.25)),
                        viscoelastic_rebound_sec=float(entry.get("viscoelastic_rebound_sec", 0.35)),
                        tier2_bulge_gain=float(entry.get("tier2_bulge_gain", 1.0)),
                        clusters=entry.get("clusters", ()),
                    )
                    out[spec.name] = spec
    return out


def _mat4_to_col_major(m: Any) -> Tuple[float, ...]:
    """Convert a Blender `mathutils.Matrix` (4x4, row-indexed `m[row][col]`) to 16 column-major floats."""
    return tuple(float(m[r][c]) for c in range(4) for r in range(4))


def export_blender_mesh_to_bmesh_bytes(
    mesh_obj: object,
    arm_obj: object,
    include_non_canonical_morphs: bool = True,
) -> Tuple[bytes, Dict[str, Any]]:
    """Export ANY artist-authored Blender Mesh (`Shape Keys`, `Vertex Groups`, `Materials`, `UVs`) +
    `Armature` into a canonical `.bmesh` v1 binary buffer with exact `body_mesh.rs` ABI parity.
    """
    if not HAS_BPY:
        raise RuntimeError("export_blender_mesh_to_bmesh_bytes() requires Blender (bpy unavailable)")
    if mesh_obj is None or getattr(mesh_obj, "type", None) != "MESH":
        raise ValueError("export_blender_mesh_to_bmesh_bytes() requires a MESH object")
    if arm_obj is None or getattr(arm_obj, "type", None) != "ARMATURE":
        raise ValueError("export_blender_mesh_to_bmesh_bytes() requires an ARMATURE object")

    bpy.context.view_layer.update()
    mesh_data = mesh_obj.data
    mesh_mat = mesh_obj.matrix_world
    arm_mat = arm_obj.matrix_world
    v_count = len(mesh_data.vertices)
    if v_count == 0:
        raise ValueError(f"mesh `{mesh_obj.name}` has 0 vertices")

    shape_keys = getattr(mesh_data, "shape_keys", None)
    key_blocks = list(shape_keys.key_blocks) if (shape_keys is not None and len(shape_keys.key_blocks) > 0) else []
    if key_blocks:
        basis_pts = [mesh_mat @ p.co for p in key_blocks[0].data]
    else:
        basis_pts = [mesh_mat @ v.co for v in mesh_data.vertices]
    basis_verts: List[Vec3] = [(float(p.x), float(p.y), float(p.z)) for p in basis_pts]

    mesh_data.calc_loop_triangles()
    tris: List[Tuple[int, int, int]] = [tuple(int(i) for i in lt.vertices) for lt in mesh_data.loop_triangles]
    basis_normals = _compute_smooth_vertex_normals(basis_verts, tris)

    # Extract per-vertex UV (first encountered loop) or deterministic cylindrical fallback
    uvs: List[Tuple[float, float]] = _build_mannequin_uvs(basis_verts)
    active_uv = mesh_data.uv_layers.active
    if active_uv is not None and len(active_uv.data) == len(mesh_data.loops):
        seen_uv = [False] * v_count
        uv_data = active_uv.data
        for poly in mesh_data.polygons:
            for li in poly.loop_indices:
                vi = mesh_data.loops[li].vertex_index
                if not seen_uv[vi]:
                    uv = uv_data[li].uv
                    u_f = float(uv[0]) if math.isfinite(float(uv[0])) else 0.0
                    v_f = float(uv[1]) if math.isfinite(float(uv[1])) else 0.0
                    uvs[vi] = (u_f, v_f)
                    seen_uv[vi] = True

    # Material IDs per vertex from incident polygons
    poly_verts = [tuple(int(i) for i in p.vertices) for p in mesh_data.polygons]
    poly_mats = [int(p.material_index) for p in mesh_data.polygons]
    mat_count = max(len(mesh_data.materials), max(poly_mats, default=0) + 1, 1)
    v_mats = [min(m, mat_count - 1) for m in _derive_per_vertex_materials(v_count, poly_verts, poly_mats)]

    # Bone palette sorted deterministically by name, using identity-rotation translation
    # inverse bind matrices `(T(head_world))^-1` matching `build_pure_bmesh_from_mannequin()`
    # and runtime canonical world bone deltas (`Quat::IDENTITY` at rest).
    arm_bones = sorted(arm_obj.data.bones, key=lambda b: b.name)
    if not arm_bones:
        raise ValueError(f"armature `{arm_obj.name}` has 0 bones")
    bone_name_to_idx: Dict[str, int] = {}
    bone_heads: List[Vec3] = []
    bone_palette: List[Tuple[int, Tuple[float, ...]]] = []
    used_ids: Set[int] = set()
    for b in arm_bones:
        bid = resolve_bmesh_bone_id(b.name, used_ids=used_ids)
        head_world = arm_mat @ b.head_local
        head_tuple = (float(head_world.x), float(head_world.y), float(head_world.z))
        bone_name_to_idx[b.name] = len(bone_palette)
        bone_heads.append(head_tuple)
        bone_palette.append((bid, _translation_inv_bind_col_major(head_tuple)))

    # Map Vertex Groups -> top 4 normalized `(palette_idx, weight)` per vertex
    vg_names = {vg.index: vg.name for vg in mesh_obj.vertex_groups}
    bmesh_verts: List[Dict[str, Any]] = []
    for vi, v in enumerate(mesh_data.vertices):
        infs: List[Tuple[int, float, str]] = []
        for g in v.groups:
            gname = vg_names.get(g.group)
            if gname is not None and gname in bone_name_to_idx and float(g.weight) > 0.0:
                infs.append((bone_name_to_idx[gname], float(g.weight), gname))
        if not infs:
            px, py, pz = basis_verts[vi]
            best_bi = min(
                range(len(bone_heads)),
                key=lambda bi: (px - bone_heads[bi][0]) ** 2 + (py - bone_heads[bi][1]) ** 2 + (pz - bone_heads[bi][2]) ** 2,
            )
            infs = [(best_bi, 1.0, arm_bones[best_bi].name)]
        infs.sort(key=lambda item: (-item[1], item[0]))
        infs = infs[:4]
        wsum = sum(item[1] for item in infs)
        if wsum <= 1e-8:
            infs = [(0, 1.0, arm_bones[0].name)]
            wsum = 1.0
        bids = [infs[k][0] if k < len(infs) else 0 for k in range(4)]
        bwts = [infs[k][1] / wsum if k < len(infs) else 0.0 for k in range(4)]
        rmask = 0
        for _bi, w, bname in infs:
            if w > 0.05:
                rmask |= deform_region_mask_for_bone(bname)
        if rmask == 0:
            rmask = DEFORM_REGION_PELVIS_LOWER
        mat_id = v_mats[vi]
        if mat_id in (MAT_ORAL_LIP, MAT_ORAL_MUCOSA, 8, 9, 10):
            rmask |= DEFORM_REGION_HEAD_FACE
        elif mat_id in (MAT_VAGINAL_RIM, MAT_VAGINAL_CANAL, MAT_ANAL_RIM, MAT_ANAL_CANAL):
            rmask |= DEFORM_REGION_PELVIS_LOWER
        elif mat_id == MAT_LIMBS:
            rmask |= DEFORM_REGION_LIMB
        bmesh_verts.append(
            {
                "pos": basis_verts[vi],
                "normal": basis_normals[vi],
                "uv": uvs[vi],
                "bone_ids": bids,
                "bone_weights": bwts,
                "region_mask": rmask,
                "material_id": mat_id,
            }
        )

    # Extract all non-Basis Shape Keys cleanly with sparse `(vert_idx, dpos, dnorm)`
    vert_to_tris: List[List[int]] = [[] for _ in range(v_count)]
    for t_idx, (a, b, c) in enumerate(tris):
        vert_to_tris[a].append(t_idx)
        vert_to_tris[b].append(t_idx)
        vert_to_tris[c].append(t_idx)

    morph_targets: List[Tuple[str, List[Tuple[int, Vec3, Vec3]]]] = []
    for kb in key_blocks[1:]:
        mname = str(kb.name).strip()
        if not mname:
            continue
        if (not include_non_canonical_morphs) and (mname not in MORPH_CHANNELS):
            continue
        moved: List[Tuple[int, Vec3]] = []
        affected_tris: Set[int] = set()
        deformed_positions: Dict[int, Vec3] = {}
        for vi in range(v_count):
            wp = mesh_mat @ kb.data[vi].co
            bp = basis_verts[vi]
            dx, dy, dz = float(wp.x) - bp[0], float(wp.y) - bp[1], float(wp.z) - bp[2]
            if (dx * dx + dy * dy + dz * dz) > 1e-12:
                moved.append((vi, (dx, dy, dz)))
                deformed_positions[vi] = (float(wp.x), float(wp.y), float(wp.z))
                affected_tris.update(vert_to_tris[vi])

        if not moved:
            continue

        # Local smooth normal delta over vertices sharing triangles with moved vertices
        dirty_verts: Set[int] = set()
        for t_idx in affected_tris:
            dirty_verts.update(tris[t_idx])
        acc_norm: Dict[int, List[float]] = {vi: [0.0, 0.0, 0.0] for vi in dirty_verts}
        for t_idx in affected_tris:
            ia, ib, ic = tris[t_idx]
            pa = deformed_positions.get(ia, basis_verts[ia])
            pb = deformed_positions.get(ib, basis_verts[ib])
            pc = deformed_positions.get(ic, basis_verts[ic])
            abx, aby, abz = pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]
            acx, acy, acz = pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]
            fnx = aby * acz - abz * acy
            fny = abz * acx - abx * acz
            fnz = abx * acy - aby * acx
            for vi in (ia, ib, ic):
                acc = acc_norm[vi]
                acc[0] += fnx
                acc[1] += fny
                acc[2] += fnz

        deltas: List[Tuple[int, Vec3, Vec3]] = []
        for vi, dpos in moved:
            acc = acc_norm.get(vi)
            if acc is not None:
                ln = math.sqrt(acc[0] * acc[0] + acc[1] * acc[1] + acc[2] * acc[2])
                if ln > 1e-12:
                    bn = basis_normals[vi]
                    dnorm = (acc[0] / ln - bn[0], acc[1] / ln - bn[1], acc[2] / ln - bn[2])
                else:
                    dnorm = (0.0, 0.0, 0.0)
            else:
                dnorm = (0.0, 0.0, 0.0)
            deltas.append((vi, dpos, dnorm))
        morph_targets.append((mname, deltas))

    flat_indices = [idx for tri in tris for idx in tri]
    raw = export_bmesh_bytes(
        bone_palette=bone_palette,
        vertices=bmesh_verts,
        indices=flat_indices,
        morph_targets=morph_targets,
        material_count=mat_count,
    )
    meta = {
        "vertex_count": len(bmesh_verts),
        "triangle_count": len(tris),
        "bone_count": len(bone_palette),
        "morph_count": len(morph_targets),
        "material_count": mat_count,
        "checksum_hex": f"0x{fnv1a_64(raw[:-BMESH_TRAILER_BYTES]):016x}",
    }
    return (raw, meta)


def export_body_pack(
    out_dir: Path,
    mesh_obj: Optional[object] = None,
    arm_obj: Optional[object] = None,
    body_id: str = "backlot.tier1-shared-base",
    name: str = "Backlot Tier 1 Shared Base Body",
    variant: str = "dual",
    bsdf_dims: Tuple[int, int, int] = (16, 16, 16),
    bsdf_voxel_size_mm: float = 8.0,
    calibration: Optional[Dict[str, Any]] = None,
    custom_landmarks: Optional[Dict[str, Any]] = None,
    soft_tissue_profiles: Optional[Dict[str, Any]] = None,
    include_orifice_bones: Optional[bool] = None,
) -> Dict[str, Any]:
    """1-click Body Pack exporter usable both inside Blender (from live objects) and headless."""
    if HAS_BPY and mesh_obj is not None and arm_obj is not None:
        bpy.context.view_layer.update()
        mesh_mat = mesh_obj.matrix_world
        arm_mat = arm_obj.matrix_world
        verts = [
            (float((mesh_mat @ v.co).x), float((mesh_mat @ v.co).y), float((mesh_mat @ v.co).z))
            for v in mesh_obj.data.vertices
        ]
        bone_segments: Dict[str, Tuple[Vec3, Vec3]] = {}
        for b in arm_obj.data.bones:
            h = arm_mat @ b.head_local
            t = arm_mat @ b.tail_local
            bone_segments[b.name] = ((float(h.x), float(h.y), float(h.z)), (float(t.x), float(t.y), float(t.z)))
        has_orifice = (
            any(b.name in ORIFICE_HELPER_BONE_MAP for b in arm_obj.data.bones)
            if include_orifice_bones is None
            else bool(include_orifice_bones)
        )
        bmesh_bytes, bmesh_meta = export_blender_mesh_to_bmesh_bytes(mesh_obj, arm_obj)
        merged_landmarks = dict(collect_scene_custom_landmarks(bpy.context.scene, arm_obj=arm_obj))
        if custom_landmarks:
            merged_landmarks.update(custom_landmarks)
        merged_st = dict(collect_scene_soft_tissue_profiles(bpy.context.scene, arm_obj=arm_obj))
        if soft_tissue_profiles:
            merged_st.update(soft_tissue_profiles)
        return export_body_pack_pure(
            out_dir=out_dir,
            body_id=body_id,
            name=name,
            variant=variant,
            vertices=verts,
            bone_segments=bone_segments,
            bsdf_dims=bsdf_dims,
            bsdf_voxel_size_mm=bsdf_voxel_size_mm,
            calibration=calibration,
            custom_landmarks=merged_landmarks or None,
            soft_tissue_profiles=merged_st or None,
            include_orifice_bones=has_orifice,
            bmesh_bytes=bmesh_bytes,
            bmesh_meta=bmesh_meta,
        )
    return export_body_pack_pure(
        out_dir=out_dir,
        body_id=body_id,
        name=name,
        variant=variant,
        bsdf_dims=bsdf_dims,
        bsdf_voxel_size_mm=bsdf_voxel_size_mm,
        calibration=calibration,
        custom_landmarks=custom_landmarks,
        soft_tissue_profiles=soft_tissue_profiles,
        include_orifice_bones=bool(include_orifice_bones),
    )


# ---------------------------------------------------------------------------
# Blender Add-on Operators & N-Panel UI
# ---------------------------------------------------------------------------
if HAS_BPY:

    class BACKLOT_OT_build_tier1_rig(bpy.types.Operator):
        bl_idname = "backlot.build_tier1_rig"
        bl_label = "Build Tier 1 Rig (46 Bones)"
        bl_description = "Create the canonical rage9_biped_v1 + Tier 1 facial/torso/pelvic-corridor/probe armature"
        bl_options = {"REGISTER", "UNDO"}

        include_probe: bpy.props.BoolProperty(name="Include Probe Chain", default=True)

        def execute(self, context: Any) -> set:
            arm_obj = build_tier1_rig(include_probe_chain=self.include_probe)
            self.report({"INFO"}, f"Built {arm_obj.name} ({len(arm_obj.data.bones)} bones)")
            return {"FINISHED"}

    class BACKLOT_OT_build_tier1_mannequin(bpy.types.Operator):
        bl_idname = "backlot.build_tier1_mannequin"
        bl_label = "Build Tier 1 Test Mannequin"
        bl_description = "Generate a smooth stylized anatomical mannequin with recessed oral & pelvic corridors and auto-bind weights"
        bl_options = {"REGISTER", "UNDO"}

        variant: bpy.props.EnumProperty(
            name="Variant",
            items=[
                ("dual", "Dual (Corridors + Probe)", "Full test mannequin covering all 24 helper bones"),
                ("receiver", "Receiver (Corridors)", "Recessed oral + pelvic corridor mannequin"),
                ("initiator", "Initiator (Probe)", "Oral cavity + 3-segment probe chain mannequin"),
            ],
            default="dual",
        )

        def execute(self, context: Any) -> set:
            arm_obj = context.active_object
            if arm_obj is None or arm_obj.type != "ARMATURE":
                arm_obj = build_tier1_rig(include_probe_chain=(self.variant in ("initiator", "dual")))
            mesh_obj, audit = build_tier1_test_mannequin(
                variant=self.variant, arm_obj=arm_obj, bind_weights=True
            )
            aux_n = audit["populated_aux_count"] if audit else 0
            self.report({"INFO"}, f"Built {mesh_obj.name} ({len(mesh_obj.data.vertices)} verts, {aux_n} aux bones weighted)")
            return {"FINISHED"}

    class BACKLOT_OT_bind_tier1_weights(bpy.types.Operator):
        bl_idname = "backlot.bind_tier1_weights"
        bl_label = "1-Click Bind Tier 1 Weights (Max 4)"
        bl_description = "Transfer smooth C2 Wendland capsule weights from active Armature to selected Mesh normalized to 4 bones/vert"
        bl_options = {"REGISTER", "UNDO"}

        def execute(self, context: Any) -> set:
            arm_obj = next((o for o in context.selected_objects if o.type == "ARMATURE"), None)
            mesh_obj = next((o for o in context.selected_objects if o.type == "MESH"), None)
            if arm_obj is None or mesh_obj is None:
                self.report({"ERROR"}, "Select both a Mesh and a Tier 1 Armature first")
                return {"CANCELLED"}
            audit = bind_mesh_to_tier1_rig(mesh_obj, arm_obj, max_influences=4)
            self.report(
                {"INFO"},
                f"Bound {audit['vertex_count']} verts (max_infl={audit['max_influences_used']}, "
                f"unweighted={audit['unweighted_vertices']}, aux={audit['populated_aux_count']})",
            )
            return {"FINISHED"}

    class BACKLOT_OT_export_tier1_body_pack(bpy.types.Operator):
        bl_idname = "backlot.export_tier1_body_pack"
        bl_label = "1-Click Export Tier 1 Body Pack"
        bl_description = "Measure directional metrics, bake head_oral.bsdf & pelvis_corridor.bsdf, and write body_profile.toml"
        bl_options = {"REGISTER"}

        directory: bpy.props.StringProperty(subtype="DIR_PATH")
        body_id: bpy.props.StringProperty(name="Body ID", default="backlot.tier1-shared-base")

        def invoke(self, context: Any, event: Any) -> set:
            context.window_manager.fileselect_add(self)
            return {"RUNNING_MODAL"}

        def execute(self, context: Any) -> set:
            out_dir = Path(self.directory or ".").resolve()
            arm_obj = next((o for o in context.selected_objects if o.type == "ARMATURE"), None)
            mesh_obj = next((o for o in context.selected_objects if o.type == "MESH"), None)
            report = export_body_pack(out_dir=out_dir, mesh_obj=mesh_obj, arm_obj=arm_obj, body_id=self.body_id)
            self.report({"INFO"}, f"Exported Tier 1 Body Pack to {report['profile_path']}")
            return {"FINISHED"}

    class BACKLOT_OT_add_orifice_bones(bpy.types.Operator):
        bl_idname = "backlot.add_orifice_bones"
        bl_label = "Add Orifice/Spreader Ring Bones"
        bl_description = (
            "Add standardized AUX_PELVIS_RING_*, AUX_LABIA_*, AUX_SPHINCTER_RING, and AUX_PERINEUM "
            "helper bones with @role:aux.* semantic tags to the active Armature"
        )
        bl_options = {"REGISTER", "UNDO"}

        def execute(self, context: Any) -> set:
            arm_obj = context.active_object
            if arm_obj is None or arm_obj.type != "ARMATURE":
                arm_obj = next((o for o in context.selected_objects if o.type == "ARMATURE"), None)
            if arm_obj is None:
                self.report({"ERROR"}, "Select a Backlot Armature first")
                return {"CANCELLED"}
            calib = None
            if arm_obj.get("backlot_calibration_json"):
                try:
                    calib = json.loads(str(arm_obj["backlot_calibration_json"]))
                except Exception:
                    calib = None
            added = add_orifice_helper_bones(arm_obj, calibration=calib)
            self.report({"INFO"}, f"Added {len(added)} orifice/spreader bone(s) to '{arm_obj.name}'")
            return {"FINISHED"}

    class BACKLOT_OT_add_custom_landmark(bpy.types.Operator):
        bl_idname = "backlot.add_custom_landmark"
        bl_label = "Add Custom Landmark Empty"
        bl_description = (
            "Create a LANDMARK_* Empty anchored to a skeleton bone for [custom_landmarks.<name>] export into body_profile.toml"
        )
        bl_options = {"REGISTER", "UNDO"}

        landmark_name: bpy.props.StringProperty(
            name="Landmark ID",
            description="Namespaced custom landmark ID (e.g. pelvis.custom_entry)",
            default="pelvis.custom_entry",
        )
        parent_bone: bpy.props.StringProperty(
            name="Parent Bone",
            default="SKEL_Pelvis",
        )
        opening_rx_m: bpy.props.FloatProperty(
            name="Opening Radius X (m)", default=0.020, min=0.002, max=0.25
        )
        opening_rz_m: bpy.props.FloatProperty(
            name="Opening Radius Z (m)", default=0.028, min=0.002, max=0.25
        )

        def invoke(self, context: Any, _event: Any) -> set:
            return context.window_manager.invoke_props_dialog(self, width=340)

        def execute(self, context: Any) -> set:
            try:
                clean_id = validate_custom_landmark_name(self.landmark_name)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}
            arm_obj = context.active_object if (context.active_object and context.active_object.type == "ARMATURE") else next(
                (o for o in context.scene.objects if o.type == "ARMATURE"), None
            )
            empty_name = "LANDMARK_" + re.sub(r"[^A-Za-z0-9]+", "_", clean_id).strip("_")
            empty = bpy.data.objects.new(empty_name, None)
            empty.empty_display_type = "SPHERE"
            empty.empty_display_size = 0.015
            context.scene.collection.objects.link(empty)
            if arm_obj is not None and self.parent_bone in arm_obj.data.bones:
                empty.parent = arm_obj
                empty.parent_type = "BONE"
                empty.parent_bone = self.parent_bone
                empty.matrix_parent_inverse = Matrix.Identity(4)
                bpy.context.view_layer.update()
                bone_pos = (arm_obj.matrix_world @ arm_obj.data.bones[self.parent_bone].matrix_local).to_translation()
                empty.matrix_world = Matrix.Translation(bone_pos + Vector((0.0, -0.072, -0.034)))
            empty["backlot_custom_landmark_id"] = clean_id
            empty["backlot_landmark_id"] = clean_id
            empty["backlot_parent_bone"] = self.parent_bone
            empty["backlot_default_opening_radii_m"] = [float(self.opening_rx_m), float(self.opening_rz_m)]
            self.report({"INFO"}, f"Created custom landmark '{clean_id}' ({empty.name}) on {self.parent_bone}")
            return {"FINISHED"}

    class BACKLOT_OT_add_soft_tissue_profile(bpy.types.Operator):
        bl_idname = "backlot.add_soft_tissue_profile"
        bl_label = "Add Soft-Tissue Profile"
        bl_description = (
            "Attach a declarative [soft_tissue_profiles.<name>] preset (pelvic_vaginal/pelvic_anal/oral/custom) "
            "onto the active Armature for body_profile.toml export"
        )
        bl_options = {"REGISTER", "UNDO"}

        profile_name: bpy.props.StringProperty(name="Profile Name", default="pelvic_vaginal")
        preset: bpy.props.EnumProperty(
            name="Preset",
            items=[
                ("pelvic_vaginal", "Pelvic Vaginal", "Elliptical pelvic spreader ring + labia + perineum"),
                ("pelvic_anal", "Pelvic Anal", "Sphincter ring + perineum compliance profile"),
                ("oral", "Oral", "Oral cavity lip/cheek/jaw compliance profile"),
                ("glute_cleft", "Glute Cleft", "Glute lateral spread profile"),
                ("chest_cleavage", "Chest Cleavage", "Chest cleavage compression profile"),
                ("custom", "Custom", "Custom soft-tissue cluster profile"),
            ],
            default="pelvic_vaginal",
        )
        compliance: bpy.props.FloatProperty(name="Compliance", default=0.60, min=0.05, max=2.0)
        yield_threshold: bpy.props.FloatProperty(name="Yield Threshold", default=0.15, min=0.0, max=1.0)

        def invoke(self, context: Any, _event: Any) -> set:
            return context.window_manager.invoke_props_dialog(self, width=340)

        def execute(self, context: Any) -> set:
            target = context.active_object if (context.active_object and context.active_object.type == "ARMATURE") else context.scene
            defaults = default_orifice_soft_tissue_profiles()
            if self.preset in defaults:
                base = defaults[self.preset]
                spec = dataclasses.replace(
                    base,
                    name=self.profile_name.strip() or self.preset,
                    compliance=float(self.compliance),
                    yield_threshold=float(self.yield_threshold),
                )
            else:
                spec = build_soft_tissue_profile_spec(
                    name=self.profile_name.strip() or self.preset,
                    preset=self.preset,
                    compliance=float(self.compliance),
                    yield_threshold=float(self.yield_threshold),
                )
            existing_raw = target.get("backlot_soft_tissue_profiles_json", "{}")
            try:
                existing = json.loads(str(existing_raw)) if existing_raw else {}
            except Exception:
                existing = {}
            existing[spec.name] = {
                "name": spec.name,
                "preset": spec.preset,
                "entry_radii_m": list(spec.entry_radii_m) if spec.entry_radii_m else None,
                "yield_threshold": spec.yield_threshold,
                "compliance": spec.compliance,
                "viscoelastic_creep_sec": spec.viscoelastic_creep_sec,
                "viscoelastic_rebound_sec": spec.viscoelastic_rebound_sec,
                "tier2_bulge_gain": spec.tier2_bulge_gain,
                "clusters": [
                    {
                        "role_token": c.role_token,
                        "axis_local": list(c.axis_local),
                        "max_displacement_m": c.max_displacement_m,
                        "max_rotation_deg": c.max_rotation_deg,
                        "rotation_axis_local": list(c.rotation_axis_local),
                        "gain": c.gain,
                        "phase_delay_sec": c.phase_delay_sec,
                    }
                    for c in spec.clusters
                ],
            }
            target["backlot_soft_tissue_profiles_json"] = json.dumps(existing)
            self.report({"INFO"}, f"Attached soft_tissue_profile '{spec.name}' (preset={spec.preset}) to {target.name}")
            return {"FINISHED"}

    class BACKLOT_PT_body_kit(bpy.types.Panel):
        bl_label = "Backlot Tier 1 Body Kit"
        bl_idname = "BACKLOT_PT_body_kit"
        bl_space_type = "VIEW_3D"
        bl_region_type = "UI"
        bl_category = "Backlot Body Kit"

        def draw(self, context: Any) -> None:
            layout = self.layout
            col = layout.column(align=True)
            col.operator("backlot.build_tier1_rig", icon="ARMATURE_DATA")
            col.operator("backlot.add_orifice_bones", icon="BONE_DATA")
            col.operator("backlot.build_tier1_mannequin", icon="OUTLINER_OB_MESH")
            col.operator("backlot.bind_tier1_weights", icon="MOD_VERTEX_WEIGHT")
            col.separator()
            col.operator("backlot.add_custom_landmark", icon="EMPTY_AXIS")
            col.operator("backlot.add_soft_tissue_profile", icon="MOD_SOFT")
            col.separator()
            col.operator("backlot.export_tier1_body_pack", icon="EXPORT")

    _BLENDER_CLASSES = (
        BACKLOT_OT_build_tier1_rig,
        BACKLOT_OT_add_orifice_bones,
        BACKLOT_OT_build_tier1_mannequin,
        BACKLOT_OT_bind_tier1_weights,
        BACKLOT_OT_add_custom_landmark,
        BACKLOT_OT_add_soft_tissue_profile,
        BACKLOT_OT_export_tier1_body_pack,
        BACKLOT_PT_body_kit,
    )

    def register() -> None:
        for cls in _BLENDER_CLASSES:
            bpy.utils.register_class(cls)

    def unregister() -> None:
        for cls in reversed(_BLENDER_CLASSES):
            bpy.utils.unregister_class(cls)


# ---------------------------------------------------------------------------
# CLI Entrypoint (Pure-Python AND `blender --background --python ... -- ...`)
# ---------------------------------------------------------------------------
def _parse_cli_args(argv: List[str]) -> argparse.Namespace:
    if "--" in argv:
        script_args = argv[argv.index("--") + 1 :]
    else:
        script_args = argv[1:]
    parser = argparse.ArgumentParser(description="Backlot 1-Click Tier 1 Body Kit CLI")
    parser.add_argument(
        "--build-test-pack",
        type=Path,
        required=True,
        help="Output directory for generated body_profile.toml, sdfs/*.bsdf, and body_kit_report.json",
    )
    parser.add_argument(
        "--variant",
        choices=("receiver", "initiator", "dual"),
        default="dual",
        help="Mannequin anatomy variant (default: dual)",
    )
    parser.add_argument(
        "--body-id",
        default="backlot.tier1-shared-base",
        help="Dot-namespaced body profile ID (default: backlot.tier1-shared-base)",
    )
    parser.add_argument(
        "--name",
        default="Backlot Tier 1 Shared Base Body",
        help="Human-readable body profile name",
    )
    parser.add_argument(
        "--save-blend",
        type=Path,
        default=None,
        help="Optional .blend output path (only used when running inside Blender)",
    )
    parser.add_argument(
        "--calibration",
        type=Path,
        default=None,
        help="Optional path to a live rig_calibration.json to align the Tier 1 rig, mannequin, and .bsdf corridors",
    )
    parser.add_argument(
        "--skip-blend",
        action="store_true",
        help="Run pure-Python export path even when invoked inside Blender",
    )
    parser.add_argument(
        "--include-orifice-bones",
        action="store_true",
        help="Include AUX_PELVIS_RING_*, AUX_LABIA_*, AUX_SPHINCTER_RING, and AUX_PERINEUM helper bones",
    )
    return parser.parse_args(script_args)


def main(argv: Optional[List[str]] = None) -> int:
    args = _parse_cli_args(sys.argv if argv is None else argv)
    out_dir = args.build_test_pack.resolve()
    calibration: Optional[Dict[str, Any]] = (
        _load_starter_rig_module().load_calibration_json(args.calibration)
        if args.calibration is not None
        else None
    )

    if HAS_BPY and not args.skip_blend:
        include_probe = args.variant in ("initiator", "dual")
        arm_obj = build_tier1_rig(
            include_probe_chain=include_probe,
            clear_scene=True,
            calibration=calibration,
        )
        if args.include_orifice_bones:
            add_orifice_helper_bones(arm_obj, calibration=calibration)
        mesh_obj, audit = build_tier1_test_mannequin(
            variant=args.variant,
            arm_obj=arm_obj,
            bind_weights=True,
            calibration=calibration,
        )
        report = export_body_pack(
            out_dir=out_dir,
            mesh_obj=mesh_obj,
            arm_obj=arm_obj,
            body_id=args.body_id,
            name=args.name,
            variant=args.variant,
            calibration=calibration,
            include_orifice_bones=bool(args.include_orifice_bones),
        )
        report["blender_version"] = list(bpy.app.version)
        report["blender_live_weight_audit"] = audit
        (out_dir / "body_kit_report.json").write_text(json.dumps(report, indent=2), encoding="utf-8")

        if args.save_blend is not None:
            blend_path = args.save_blend.resolve()
            blend_path.parent.mkdir(parents=True, exist_ok=True)
            bpy.ops.wm.save_as_mainfile(filepath=str(blend_path))
            print(f"[backlot_body_kit] saved {blend_path}")
    else:
        report = export_body_pack_pure(
            out_dir=out_dir,
            body_id=args.body_id,
            name=args.name,
            variant=args.variant,
            calibration=calibration,
            include_orifice_bones=bool(args.include_orifice_bones),
        )

    wa = report["weight_audit"]
    print(
        f"[backlot_body_kit] exported {report['profile_path']} "
        f"(bones={report['bone_count']}, verts={wa['vertex_count']}, "
        f"max_infl={wa['max_influences_used']}, unweighted={wa['unweighted_vertices']}, "
        f"max_norm_err={wa['max_norm_error']:.2e}, aux_populated={wa['populated_aux_count']})"
    )
    return 0 if wa["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
