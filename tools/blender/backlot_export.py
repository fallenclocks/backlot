#!/usr/bin/env python3
"""
Backlot Scene Pack Exporter (Blender 4.x / 5.x Add-on + Standalone CLI).

Runs in two modes:
  1. Inside Blender 4.x / 5.x: registers an N-Panel ("Backlot"), Add-on Preferences,
     and File -> Export -> Backlot Scene Pack (manifest.toml) operator that extracts
     armatures, timeline markers (nodes/postures/windows/keyframes), animated IKPIN_*
     weight curves, and SKEL_ROOT root-motion velocity into a schema-compliant
     `manifest.toml` + `rig_export_report.json`, with one-click Backlot Live Studio preview.
  2. Standalone CLI (macOS / Windows / Linux, zero external pip deps):
       python3 tools/blender/backlot_export.py --demo-export /tmp/backlot-demo
       python3 tools/blender/backlot_export.py --demo-export /tmp/backlot-demo --lint
"""

from __future__ import annotations

import argparse
import json
import math
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
import webbrowser
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Dict, Iterable, List, Optional, Set, Tuple

bl_info = {
    "name": "Backlot Scene Pack Exporter",
    "author": "Backlot Framework",
    "version": (0, 4, 0),
    "blender": (4, 0, 0),
    "location": "View3D > Sidebar > Backlot & File > Export",
    "description": "1-click Backlot authoring tools, IK weight curve export, Studio nudge import, and manifest.toml pack exporter",
    "category": "Import-Export",
}

VALID_POSTURES = {"standing", "kneeling", "seated", "prone", "wall", "elevated"}
VALID_LIMBS = {"left_hand", "right_hand", "left_foot", "right_foot"}
VALID_WINDOWS = {"hit", "parry", "branch_input"}
VALID_KEYFRAMES = {"audio_cue", "prop_attach", "variation_swap", "euphoria_pulse", "garment_state"}
VALID_GARMENT_SLOTS = {
    "hat",
    "eyewear",
    "mask",
    "outerwear",
    "top",
    "under_top",
    "bottom",
    "under_bottom",
    "footwear",
    "gloves",
    "accessory",
}
VALID_GARMENT_STATES = {"worn", "open", "displaced", "removed"}
VALID_MOVE_SPEEDS = {"walk", "jog", "sprint"}
VALID_CONTACT_ANCHORS = {
    "chest_to_chest",
    "pelvis_to_pelvis",
    "pelvis_to_thigh",
    "bone_to_bone",
    "corridor_align",
}
VALID_SOCKET_KINDS = {"point", "corridor", "chain", "surface_patch"}
VALID_PROXY_PARTS = {
    "pelvis",
    "belly",
    "chest",
    "head",
    "l_upper_arm",
    "l_forearm",
    "l_hand",
    "r_upper_arm",
    "r_forearm",
    "r_hand",
    "l_thigh",
    "l_calf",
    "l_foot",
    "r_thigh",
    "r_calf",
    "r_foot",
}
CONTACT_ANCHOR_CANDIDATE_BONES = ("SKEL_Head", "SKEL_Spine3", "SKEL_Spine1", "SKEL_Pelvis")
STUDIO_NUDGE_FILENAME = ".backlot_studio_nudges.json"
MAX_NUDGE_BYTES = 4 * 1024 * 1024
_IK_PIN_NAME_RE = re.compile(
    r"^IKPIN_([a-z0-9_]+)_(left_hand|right_hand|left_foot|right_foot)_to_([a-z0-9_]+)_(.+)$"
)
POLE_HINT_FOR_LIMB = {
    "left_hand": "SKEL_L_Forearm",
    "right_hand": "SKEL_R_Forearm",
    "left_foot": "SKEL_L_Calf",
    "right_foot": "SKEL_R_Calf",
}
REQUIRED_BIPED_BONES = (
    "SKEL_ROOT",
    "SKEL_Pelvis",
    "SKEL_Spine3",
    "SKEL_Head",
    "SKEL_L_UpperArm",
    "SKEL_L_Forearm",
    "SKEL_L_Hand",
    "SKEL_R_UpperArm",
    "SKEL_R_Forearm",
    "SKEL_R_Hand",
    "SKEL_L_Thigh",
    "SKEL_L_Calf",
    "SKEL_L_Foot",
    "SKEL_R_Thigh",
    "SKEL_R_Calf",
    "SKEL_R_Foot",
)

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

MIXAMO_TO_RAGE9_BONE_MAP: Dict[str, str] = {
    "mixamorig:Root": "SKEL_ROOT",
    "mixamorig:Hips": "SKEL_Pelvis",
    "mixamorig:Spine": "SKEL_Spine0",
    "mixamorig:Spine1": "SKEL_Spine1",
    "mixamorig:Spine2": "SKEL_Spine2",
    "mixamorig:Spine3": "SKEL_Spine3",
    "mixamorig:Neck": "SKEL_Neck_1",
    "mixamorig:Head": "SKEL_Head",
    "mixamorig:LeftShoulder": "SKEL_L_Clavicle",
    "mixamorig:LeftArm": "SKEL_L_UpperArm",
    "mixamorig:LeftForeArm": "SKEL_L_Forearm",
    "mixamorig:LeftHand": "SKEL_L_Hand",
    "mixamorig:RightShoulder": "SKEL_R_Clavicle",
    "mixamorig:RightArm": "SKEL_R_UpperArm",
    "mixamorig:RightForeArm": "SKEL_R_Forearm",
    "mixamorig:RightHand": "SKEL_R_Hand",
    "mixamorig:LeftUpLeg": "SKEL_L_Thigh",
    "mixamorig:LeftLeg": "SKEL_L_Calf",
    "mixamorig:LeftFoot": "SKEL_L_Foot",
    "mixamorig:RightUpLeg": "SKEL_R_Thigh",
    "mixamorig:RightLeg": "SKEL_R_Calf",
    "mixamorig:RightFoot": "SKEL_R_Foot",
}

BVH_STANDARD_TO_RAGE9_BONE_MAP: Dict[str, str] = {
    "Root": "SKEL_ROOT",
    "root": "SKEL_ROOT",
    "Reference": "SKEL_ROOT",
    "Hips": "SKEL_Pelvis",
    "hips": "SKEL_Pelvis",
    "Pelvis": "SKEL_Pelvis",
    "pelvis": "SKEL_Pelvis",
    "Spine": "SKEL_Spine0",
    "spine": "SKEL_Spine0",
    "LowerBack": "SKEL_Spine0",
    "Waist": "SKEL_Spine0",
    "Spine1": "SKEL_Spine1",
    "spine1": "SKEL_Spine1",
    "Spine_01": "SKEL_Spine1",
    "Spine2": "SKEL_Spine2",
    "spine2": "SKEL_Spine2",
    "Chest": "SKEL_Spine2",
    "chest": "SKEL_Spine2",
    "Spine3": "SKEL_Spine3",
    "spine3": "SKEL_Spine3",
    "UpperChest": "SKEL_Spine3",
    "upper_chest": "SKEL_Spine3",
    "Neck": "SKEL_Neck_1",
    "neck": "SKEL_Neck_1",
    "Neck1": "SKEL_Neck_1",
    "Head": "SKEL_Head",
    "head": "SKEL_Head",
    "LeftShoulder": "SKEL_L_Clavicle",
    "LeftCollar": "SKEL_L_Clavicle",
    "L_Clavicle": "SKEL_L_Clavicle",
    "clavicle_l": "SKEL_L_Clavicle",
    "shoulder.L": "SKEL_L_Clavicle",
    "LeftArm": "SKEL_L_UpperArm",
    "LeftUpperArm": "SKEL_L_UpperArm",
    "L_UpperArm": "SKEL_L_UpperArm",
    "upperarm_l": "SKEL_L_UpperArm",
    "upper_arm.L": "SKEL_L_UpperArm",
    "LeftForeArm": "SKEL_L_Forearm",
    "LeftLowerArm": "SKEL_L_Forearm",
    "L_Forearm": "SKEL_L_Forearm",
    "lowerarm_l": "SKEL_L_Forearm",
    "forearm.L": "SKEL_L_Forearm",
    "LeftHand": "SKEL_L_Hand",
    "L_Hand": "SKEL_L_Hand",
    "hand_l": "SKEL_L_Hand",
    "hand.L": "SKEL_L_Hand",
    "RightShoulder": "SKEL_R_Clavicle",
    "RightCollar": "SKEL_R_Clavicle",
    "R_Clavicle": "SKEL_R_Clavicle",
    "clavicle_r": "SKEL_R_Clavicle",
    "shoulder.R": "SKEL_R_Clavicle",
    "RightArm": "SKEL_R_UpperArm",
    "RightUpperArm": "SKEL_R_UpperArm",
    "R_UpperArm": "SKEL_R_UpperArm",
    "upperarm_r": "SKEL_R_UpperArm",
    "upper_arm.R": "SKEL_R_UpperArm",
    "RightForeArm": "SKEL_R_Forearm",
    "RightLowerArm": "SKEL_R_Forearm",
    "R_Forearm": "SKEL_R_Forearm",
    "lowerarm_r": "SKEL_R_Forearm",
    "forearm.R": "SKEL_R_Forearm",
    "RightHand": "SKEL_R_Hand",
    "R_Hand": "SKEL_R_Hand",
    "hand_r": "SKEL_R_Hand",
    "hand.R": "SKEL_R_Hand",
    "LeftUpLeg": "SKEL_L_Thigh",
    "LeftThigh": "SKEL_L_Thigh",
    "L_Thigh": "SKEL_L_Thigh",
    "thigh_l": "SKEL_L_Thigh",
    "thigh.L": "SKEL_L_Thigh",
    "LeftLeg": "SKEL_L_Calf",
    "LeftShin": "SKEL_L_Calf",
    "LeftLowerLeg": "SKEL_L_Calf",
    "L_Calf": "SKEL_L_Calf",
    "calf_l": "SKEL_L_Calf",
    "shin.L": "SKEL_L_Calf",
    "LeftFoot": "SKEL_L_Foot",
    "L_Foot": "SKEL_L_Foot",
    "foot_l": "SKEL_L_Foot",
    "foot.L": "SKEL_L_Foot",
    "RightUpLeg": "SKEL_R_Thigh",
    "RightThigh": "SKEL_R_Thigh",
    "R_Thigh": "SKEL_R_Thigh",
    "thigh_r": "SKEL_R_Thigh",
    "thigh.R": "SKEL_R_Thigh",
    "RightLeg": "SKEL_R_Calf",
    "RightShin": "SKEL_R_Calf",
    "RightLowerLeg": "SKEL_R_Calf",
    "R_Calf": "SKEL_R_Calf",
    "calf_r": "SKEL_R_Calf",
    "shin.R": "SKEL_R_Calf",
    "RightFoot": "SKEL_R_Foot",
    "R_Foot": "SKEL_R_Foot",
    "foot_r": "SKEL_R_Foot",
    "foot.R": "SKEL_R_Foot",
}


def _remap_bone_name(raw_name: str) -> str:
    """Map Mixamo, standard BVH, or prefixed bone names to canonical `rage9_biped_v1` names."""
    if raw_name in RAGE9_BIPED_V1_BONE_IDS:
        return raw_name
    if raw_name in MIXAMO_TO_RAGE9_BONE_MAP:
        return MIXAMO_TO_RAGE9_BONE_MAP[raw_name]
    if raw_name in BVH_STANDARD_TO_RAGE9_BONE_MAP:
        return BVH_STANDARD_TO_RAGE9_BONE_MAP[raw_name]

    # Strip common namespace prefixes like `mixamorig1:`, `mixamorig_`, `Armature|`
    stripped = re.sub(r"^(?:mixamorig\d*[:_]|Armature\|)", "", raw_name)
    if stripped in RAGE9_BIPED_V1_BONE_IDS:
        return stripped
    mixamo_key = f"mixamorig:{stripped}"
    if mixamo_key in MIXAMO_TO_RAGE9_BONE_MAP:
        return MIXAMO_TO_RAGE9_BONE_MAP[mixamo_key]
    if stripped in BVH_STANDARD_TO_RAGE9_BONE_MAP:
        return BVH_STANDARD_TO_RAGE9_BONE_MAP[stripped]
    return raw_name

MAX_BCLIP_BONES = 256
TRANSLATION_ENABLED_BONES = frozenset({"SKEL_ROOT", "SKEL_Pelvis"})
SECONDARY_PHYSICS_BONE_PREFIXES = ("PH_", "MH_", "CLOTH_", "HAIR_")
_CANONICAL_BONE_IDS = frozenset(RAGE9_BIPED_V1_BONE_IDS.values()) | {0}
_POSE_BONE_FPATH_RE = re.compile(
    r'^pose\.bones\[(?:"((?:[^"\\]|\\.)*)"|\'((?:[^\'\\]|\\.)*)\')\]\.'
    r"(location|rotation_quaternion|rotation_euler|rotation_axis_angle|scale)\b"
)

_STUDIO_PROC: Optional[subprocess.Popen[Any]] = None
_STUDIO_PORT: int = 7878
_LAST_EXPORT_DIR: Optional[str] = None


@dataclass
class RoleData:
    slot: str
    anim_dict: str
    bone_mask: str = "full_body_locomotion"
    allow_pelvis_compensation: bool = True
    max_knee_flex_deg: float = 48.0
    bones: List[str] = field(default_factory=list)
    bclip_path: Optional[str] = None


@dataclass
class BclipBoneTrack:
    bone_id: int
    translations: Optional[List[Tuple[float, float, float]]] = None
    rotations: Optional[List[Tuple[float, float, float, float]]] = None


@dataclass
class BclipMarker:
    time_ms: int
    kind: int
    name: str


@dataclass
class BclipData:
    clip_name: str
    fps: int
    frame_count: int
    duration_ms: int
    looping: bool = False
    additive: bool = False
    tracks: List[BclipBoneTrack] = field(default_factory=list)
    root_motion: Optional[List[Tuple[float, float, float, float]]] = None
    markers: List[BclipMarker] = field(default_factory=list)


@dataclass
class IkPinData:
    source_role: str
    limb: str
    target_role: str
    target_bone: str
    offset_local: List[float] = field(default_factory=lambda: [0.0, 0.0, 0.0])
    weight_curve: List[List[float]] = field(default_factory=lambda: [[0.0, 1.0]])


@dataclass
class WindowData:
    kind: str
    role: str
    start_sec: float
    end_sec: float
    input_action: Optional[str] = None


@dataclass
class KeyframeData:
    time_sec: float
    kind: str
    role: str
    params: Dict[str, Any] = field(default_factory=dict)
    garment_slot: Optional[str] = None
    garment_state: Optional[str] = None


@dataclass
class RootMotionMetrics:
    bone: str = "SKEL_ROOT"
    displacement_m: List[float] = field(default_factory=lambda: [0.0, 0.0, 0.0])
    horizontal_distance_m: float = 0.0
    avg_speed_mps: float = 0.0
    peak_speed_mps: float = 0.0
    yaw_delta_deg: float = 0.0


@dataclass
class SocketData:
    name: str
    parent_bone: str
    offset_local: Tuple[float, float, float] = (0.0, 0.0, 0.0)
    rotation_deg: Tuple[float, float, float] = (0.0, 0.0, 0.0)
    proxy_part: Optional[str] = None
    kind: str = "point"
    entry_radius_m: Optional[float] = None
    min_depth_m: Optional[float] = None
    max_depth_m: Optional[float] = None
    curve_bend_deg: Optional[Tuple[float, float]] = None
    chain_bones: Optional[List[str]] = None
    segment_radii_m: Optional[List[float]] = None
    max_bend_per_joint_deg: Optional[float] = None
    patch_radii_m: Optional[Tuple[float, float, float]] = None
    compliance: Optional[float] = None
    max_squish_mm: Optional[float] = None
    sdf_path: Optional[str] = None


@dataclass
class ContactAnchorData:
    source_role: str
    target_role: str
    kind: str
    offset_local: List[float] = field(default_factory=lambda: [0.0, 0.0, 0.0])
    source_bone: Optional[str] = None
    target_bone: Optional[str] = None


@dataclass
class NodeData:
    id: str
    start_frame: int
    end_frame: int
    duration_sec: float
    looping: bool = False
    posture_in: str = "standing"
    posture_out: str = "standing"
    contact_anchor: Optional[ContactAnchorData] = None
    ik_pins: List[IkPinData] = field(default_factory=list)
    windows: List[WindowData] = field(default_factory=list)
    keyframes: List[KeyframeData] = field(default_factory=list)
    root_motion: Dict[str, RootMotionMetrics] = field(default_factory=dict)
    bclips: Dict[str, BclipData] = field(default_factory=dict)


@dataclass
class SceneExportData:
    pack_id: str
    pack_name: str
    pack_version: str
    scene_id: str
    display_name: str
    fps: int
    unit_scale: float
    roles: List[RoleData]
    nodes: List[NodeData]
    sockets: List[SocketData] = field(default_factory=list)
    capture_radius_m: Optional[float] = None
    move_speed: str = "walk"
    max_slope_deg: float = 15.0
    visibility_tags: List[str] = field(default_factory=list)
    allowed_anchors: List[str] = field(default_factory=lambda: ["open_ground"])


def _toml_str(val: str) -> str:
    escaped = val.replace("\\", "\\\\").replace('"', '\\"')
    return f'"{escaped}"'


def _toml_val(val: Any) -> str:
    if isinstance(val, bool):
        return "true" if val else "false"
    if isinstance(val, int):
        return str(val)
    if isinstance(val, float):
        return f"{val:.4f}".rstrip("0").rstrip(".") if "." in f"{val:.4f}" else f"{val:.1f}"
    if isinstance(val, str):
        return _toml_str(val)
    if isinstance(val, list):
        return "[" + ", ".join(_toml_val(x) for x in val) + "]"
    return _toml_str(str(val))


def _clamp(value: float, lo: float, hi: float) -> float:
    return max(lo, min(hi, value))


_BCLIP_MAGIC = b"BCLP"
_BCLIP_VERSION = 1
_BCLIP_HEADER_STRUCT = struct.Struct("<4sHHHHIHHIQ")
_BCLIP_TRACK_DESC_STRUCT = struct.Struct("<HH")
_BCLIP_VEC3_I16_STRUCT = struct.Struct("<hhh")
_BCLIP_VEC4_I16_STRUCT = struct.Struct("<hhhh")
_BCLIP_MARKER_STRUCT = struct.Struct("<IHH")
_BCLIP_TRAILER_STRUCT = struct.Struct("<Q")


def _fnv1a_64(data: bytes) -> int:
    """Compute 64-bit FNV-1a hash (offset 0xcbf29ce484222325, prime 0x00000100000001b3)."""
    h = 0xCBF29CE484222325
    for b in data:
        h ^= b
        h = (h * 0x00000100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def resolve_bclip_bone_id(bone_name: str, used_ids: Optional[Set[int]] = None) -> int:
    """Return canonical u16 ID for rage9_biped_v1 bones, or a deterministic non-colliding u16 ID."""
    canonical = RAGE9_BIPED_V1_BONE_IDS.get(bone_name)
    if canonical is not None:
        if used_ids is not None:
            used_ids.add(canonical)
        return canonical

    h = _fnv1a_64(bone_name.encode("utf-8"))
    cand = ((h >> 48) ^ (h >> 32) ^ (h >> 16) ^ h) & 0xFFFF
    blocked = _CANONICAL_BONE_IDS | (used_ids if used_ids is not None else set())
    for _ in range(0x10000):
        if cand != 0 and cand not in blocked:
            if used_ids is not None:
                used_ids.add(cand)
            return cand
        cand = (cand + 1) & 0xFFFF
    raise ValueError(f"Exhausted u16 bone_id space while resolving '{bone_name}'")


def _is_secondary_physics_bone(bone_name: str) -> bool:
    return bone_name.upper().startswith(SECONDARY_PHYSICS_BONE_PREFIXES)


def _clamp_i16(val: int) -> int:
    return max(-32767, min(32767, val))


def _quantize_half_mm(meters: float) -> int:
    return _clamp_i16(int(round(meters * 2000.0)))


def _quantize_quat_i16(qx: float, qy: float, qz: float, qw: float) -> Tuple[int, int, int, int]:
    norm = math.sqrt(qx * qx + qy * qy + qz * qz + qw * qw)
    if norm < 1e-12:
        qx, qy, qz, qw = 0.0, 0.0, 0.0, 1.0
    else:
        inv = 1.0 / norm
        qx, qy, qz, qw = qx * inv, qy * inv, qz * inv, qw * inv
    return (
        _clamp_i16(int(round(qx * 32767.0))),
        _clamp_i16(int(round(qy * 32767.0))),
        _clamp_i16(int(round(qz * 32767.0))),
        _clamp_i16(int(round(qw * 32767.0))),
    )


def _quantize_centideg(deg: float) -> int:
    return _clamp_i16(int(round(deg * 100.0)))


def serialize_bclip(clip: BclipData) -> bytes:
    """Serialize a BclipData into canonical BCLP v1 binary bytes."""
    if not (1 <= clip.fps <= 240):
        raise ValueError(f"bclip fps out of range [1, 240]: {clip.fps}")
    if not (0 <= len(clip.tracks) <= MAX_BCLIP_BONES):
        raise ValueError(f"bclip bone_count out of range [0, {MAX_BCLIP_BONES}]: {len(clip.tracks)}")
    if not (1 <= clip.frame_count <= 18000):
        raise ValueError(f"bclip frame_count out of range [1, 18000]: {clip.frame_count}")
    if not (0 <= len(clip.markers) <= 512):
        raise ValueError(f"bclip marker_count out of range [0, 512]: {len(clip.markers)}")

    has_root_motion = clip.root_motion is not None
    flags = (
        (1 if clip.looping else 0)
        | (2 if has_root_motion else 0)
        | (4 if clip.additive else 0)
    )
    clip_id_hash = _fnv1a_64(clip.clip_name.encode("utf-8"))

    buf = bytearray()
    buf.extend(
        _BCLIP_HEADER_STRUCT.pack(
            _BCLIP_MAGIC,
            _BCLIP_VERSION,
            flags,
            clip.fps,
            len(clip.tracks),
            clip.frame_count,
            len(clip.markers),
            0,
            clip.duration_ms,
            clip_id_hash,
        )
    )

    for track in clip.tracks:
        track_flags = (
            (1 if track.translations is not None else 0)
            | (2 if track.rotations is not None else 0)
        )
        buf.extend(_BCLIP_TRACK_DESC_STRUCT.pack(track.bone_id, track_flags))

    for track in clip.tracks:
        if track.translations is not None:
            if len(track.translations) != clip.frame_count:
                raise ValueError(
                    f"Track {track.bone_id} translation count {len(track.translations)} != {clip.frame_count}"
                )
            for tx, ty, tz in track.translations:
                buf.extend(
                    _BCLIP_VEC3_I16_STRUCT.pack(
                        _quantize_half_mm(tx),
                        _quantize_half_mm(ty),
                        _quantize_half_mm(tz),
                    )
                )
        if track.rotations is not None:
            if len(track.rotations) != clip.frame_count:
                raise ValueError(
                    f"Track {track.bone_id} rotation count {len(track.rotations)} != {clip.frame_count}"
                )
            for qx, qy, qz, qw in track.rotations:
                buf.extend(_BCLIP_VEC4_I16_STRUCT.pack(*_quantize_quat_i16(qx, qy, qz, qw)))

    if clip.root_motion is not None:
        if len(clip.root_motion) != clip.frame_count:
            raise ValueError(
                f"Root motion count {len(clip.root_motion)} != {clip.frame_count}"
            )
        for dx, dy, dz, dyaw in clip.root_motion:
            buf.extend(
                _BCLIP_VEC4_I16_STRUCT.pack(
                    _quantize_half_mm(dx),
                    _quantize_half_mm(dy),
                    _quantize_half_mm(dz),
                    _quantize_centideg(dyaw),
                )
            )

    for marker in clip.markers:
        name_bytes = marker.name.encode("utf-8")
        if len(name_bytes) > 128:
            raise ValueError(f"Marker name exceeds 128 UTF-8 bytes: {marker.name}")
        buf.extend(_BCLIP_MARKER_STRUCT.pack(marker.time_ms, marker.kind, len(name_bytes)))
        buf.extend(name_bytes)

    checksum = _fnv1a_64(bytes(buf))
    buf.extend(_BCLIP_TRAILER_STRUCT.pack(checksum))
    return bytes(buf)


def write_bclip(clip: BclipData, path: Path) -> Path:
    """Serialize and write a BclipData file to `path`."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(serialize_bclip(clip))
    return path


def verify_bclip_bytes(raw: bytes) -> Dict[str, Any]:
    """Verify magic, version, structural offsets, and FNV-1a trailer checksum of a `.bclip` buffer."""
    min_len = _BCLIP_HEADER_STRUCT.size + _BCLIP_TRAILER_STRUCT.size
    if len(raw) < min_len:
        raise ValueError(f"bclip buffer too short: {len(raw)} < {min_len}")

    magic, version, flags, fps, bone_count, frame_count, marker_count, reserved, duration_ms, clip_id_hash = (
        _BCLIP_HEADER_STRUCT.unpack_from(raw, 0)
    )
    if magic != _BCLIP_MAGIC:
        raise ValueError(f"Invalid bclip magic: {magic!r}")
    if version != _BCLIP_VERSION:
        raise ValueError(f"Unsupported bclip version: {version}")

    payload_end = len(raw) - _BCLIP_TRAILER_STRUCT.size
    (stored_checksum,) = _BCLIP_TRAILER_STRUCT.unpack_from(raw, payload_end)
    computed_checksum = _fnv1a_64(raw[:payload_end])
    if stored_checksum != computed_checksum:
        raise ValueError(
            f"bclip checksum mismatch: stored=0x{stored_checksum:016x}, computed=0x{computed_checksum:016x}"
        )

    offset = _BCLIP_HEADER_STRUCT.size
    tracks: List[Dict[str, int]] = []
    for _ in range(bone_count):
        if offset + _BCLIP_TRACK_DESC_STRUCT.size > payload_end:
            raise ValueError("Truncated bclip track descriptors")
        bone_id, track_flags = _BCLIP_TRACK_DESC_STRUCT.unpack_from(raw, offset)
        offset += _BCLIP_TRACK_DESC_STRUCT.size
        tracks.append({"bone_id": bone_id, "track_flags": track_flags})

    for t in tracks:
        tflags = t["track_flags"]
        if tflags & 1:
            offset += frame_count * _BCLIP_VEC3_I16_STRUCT.size
        if tflags & 2:
            offset += frame_count * _BCLIP_VEC4_I16_STRUCT.size
        if offset > payload_end:
            raise ValueError("Truncated bclip track sample data")

    if flags & 2:
        offset += frame_count * _BCLIP_VEC4_I16_STRUCT.size
        if offset > payload_end:
            raise ValueError("Truncated bclip root motion table")

    markers: List[Dict[str, Any]] = []
    for _ in range(marker_count):
        if offset + _BCLIP_MARKER_STRUCT.size > payload_end:
            raise ValueError("Truncated bclip marker header")
        time_ms, kind, name_len = _BCLIP_MARKER_STRUCT.unpack_from(raw, offset)
        offset += _BCLIP_MARKER_STRUCT.size
        if name_len > 128 or offset + name_len > payload_end:
            raise ValueError("Invalid or truncated bclip marker name")
        name = raw[offset : offset + name_len].decode("utf-8")
        offset += name_len
        markers.append({"time_ms": time_ms, "kind": kind, "name": name})

    if offset != payload_end:
        raise ValueError(f"bclip payload size mismatch: parsed {offset} != {payload_end}")

    return {
        "magic": magic.decode("ascii"),
        "version": version,
        "flags": flags,
        "looping": bool(flags & 1),
        "has_root_motion": bool(flags & 2),
        "additive": bool(flags & 4),
        "fps": fps,
        "bone_count": bone_count,
        "frame_count": frame_count,
        "marker_count": marker_count,
        "reserved": reserved,
        "duration_ms": duration_ms,
        "clip_id_hash": clip_id_hash,
        "tracks": tracks,
        "markers": markers,
        "checksum_fnv1a64": stored_checksum,
        "byte_length": len(raw),
    }


def _quat_mul(
    a: Tuple[float, float, float, float], b: Tuple[float, float, float, float]
) -> Tuple[float, float, float, float]:
    ax, ay, az, aw = a
    bx, by, bz, bw = b
    return (
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    )


def _axis_angle_quat(axis: str, deg: float) -> Tuple[float, float, float, float]:
    half = math.radians(deg) * 0.5
    s = math.sin(half)
    c = math.cos(half)
    if axis == "X":
        return (s, 0.0, 0.0, c)
    if axis == "Y":
        return (0.0, s, 0.0, c)
    return (0.0, 0.0, s, c)


def _bvh_channels_to_transform(
    channels: List[str], values: List[float]
) -> Tuple[Tuple[float, float, float], Tuple[float, float, float, float]]:
    """Extract (tx, ty, tz) and composed intrinsic Euler quaternion (qx, qy, qz, qw)."""
    tx = ty = tz = 0.0
    quat = (0.0, 0.0, 0.0, 1.0)
    for ch, val in zip(channels, values):
        if ch == "Xposition":
            tx = val
        elif ch == "Yposition":
            ty = val
        elif ch == "Zposition":
            tz = val
        elif ch == "Xrotation":
            quat = _quat_mul(quat, _axis_angle_quat("X", val))
        elif ch == "Yrotation":
            quat = _quat_mul(quat, _axis_angle_quat("Y", val))
        elif ch == "Zrotation":
            quat = _quat_mul(quat, _axis_angle_quat("Z", val))
    norm = math.sqrt(sum(c * c for c in quat))
    if norm > 1e-8:
        quat = (quat[0] / norm, quat[1] / norm, quat[2] / norm, quat[3] / norm)
    else:
        quat = (0.0, 0.0, 0.0, 1.0)
    return (tx, ty, tz), quat


def _parse_bvh(bvh_text: str) -> Tuple[List[Tuple[str, List[str]]], float, List[List[float]]]:
    """Parse BVH HIERARCHY and MOTION sections into (joints, frame_time, frames)."""
    lines = [ln.strip() for ln in bvh_text.splitlines() if ln.strip()]
    if not lines or lines[0] != "HIERARCHY":
        raise ValueError("Invalid BVH: missing HIERARCHY header")

    joints: List[Tuple[str, List[str]]] = []
    joint_stack: List[Optional[str]] = []
    current_joint: Optional[str] = None
    motion_idx: Optional[int] = None

    for idx, line in enumerate(lines):
        if line == "MOTION":
            motion_idx = idx
            break
        tokens = line.split()
        kw = tokens[0]
        if kw in ("ROOT", "JOINT") and len(tokens) >= 2:
            current_joint = " ".join(tokens[1:])
        elif kw == "End" and len(tokens) >= 2 and tokens[1] == "Site":
            current_joint = None
        elif kw == "{":
            joint_stack.append(current_joint)
        elif kw == "}":
            if joint_stack:
                joint_stack.pop()
            current_joint = joint_stack[-1] if joint_stack else None
        elif kw == "CHANNELS" and len(tokens) >= 3:
            count = int(tokens[1])
            ch_names = tokens[2 : 2 + count]
            if len(ch_names) != count:
                raise ValueError(f"BVH CHANNELS count mismatch on line: {line}")
            if current_joint is not None:
                joints.append((current_joint, ch_names))

    if motion_idx is None:
        raise ValueError("Invalid BVH: missing MOTION section")

    expected_channels = sum(len(chs) for _, chs in joints)
    if expected_channels == 0:
        raise ValueError("Invalid BVH: no animated channels found in HIERARCHY")

    declared_frames: Optional[int] = None
    frame_time: float = 1.0 / 30.0
    frames: List[List[float]] = []

    for line in lines[motion_idx + 1 :]:
        if line.startswith("Frames:"):
            declared_frames = int(line.split(":", 1)[1].strip())
        elif line.startswith("Frame Time:"):
            frame_time = float(line.split(":", 1)[1].strip())
        else:
            vals = [float(x) for x in line.split()]
            if len(vals) < expected_channels:
                raise ValueError(
                    f"BVH frame has {len(vals)} values, expected {expected_channels}"
                )
            frames.append(vals[:expected_channels])

    if declared_frames is not None and len(frames) > declared_frames:
        frames = frames[:declared_frames]
    if not frames:
        raise ValueError("Invalid BVH: MOTION section contains 0 frames")

    return joints, frame_time, frames


def _bvh_to_bclip_data(bvh_text: str, clip_id: str) -> BclipData:
    """Convert BVH text into a `BclipData` structure mapped to `rage9_biped_v1`."""
    joints, frame_time, frames = _parse_bvh(bvh_text)
    fps = max(1, min(240, int(round(1.0 / frame_time)))) if frame_time > 1e-6 else 30
    frame_count = len(frames)
    duration_ms = max(1, int(round(frame_count * (1.0 / fps) * 1000.0)))

    used_ids: Set[int] = set()
    tracks: List[BclipBoneTrack] = []
    channel_offset = 0

    for raw_name, ch_names in joints:
        ch_count = len(ch_names)
        mapped_name = _remap_bone_name(raw_name)
        if _is_secondary_physics_bone(mapped_name):
            channel_offset += ch_count
            continue

        canonical_id = RAGE9_BIPED_V1_BONE_IDS.get(mapped_name)
        if canonical_id is not None and canonical_id in used_ids:
            channel_offset += ch_count
            continue
        if len(tracks) >= MAX_BCLIP_BONES:
            break
        bone_id = resolve_bclip_bone_id(mapped_name, used_ids)

        emit_translation = mapped_name in TRANSLATION_ENABLED_BONES and any(
            c in ch_names for c in ("Xposition", "Yposition", "Zposition")
        )
        translations: Optional[List[Tuple[float, float, float]]] = [] if emit_translation else None
        rotations: List[Tuple[float, float, float, float]] = []

        for frame_vals in frames:
            slice_vals = frame_vals[channel_offset : channel_offset + ch_count]
            pos, quat = _bvh_channels_to_transform(ch_names, slice_vals)
            if translations is not None:
                translations.append(pos)
            rotations.append(quat)

        tracks.append(
            BclipBoneTrack(
                bone_id=bone_id,
                translations=translations,
                rotations=rotations,
            )
        )
        channel_offset += ch_count

    return BclipData(
        clip_name=clip_id,
        fps=fps,
        frame_count=frame_count,
        duration_ms=duration_ms,
        tracks=tracks,
    )


def convert_bvh_to_bclip(bvh_text: str, clip_id: str) -> bytes:
    """Parse a BVH clip and serialize it into verified `.bclip` v1 binary bytes."""
    clip = _bvh_to_bclip_data(bvh_text, clip_id)
    return serialize_bclip(clip)


def convert_bvh_file_to_pack(
    bvh_path: Path, out_dir: Path, clip_id: Optional[str] = None
) -> Tuple[Path, Path, Dict[str, Any]]:
    """Convert a `.bvh` file into a verified `.bclip` v1 and starter `manifest.toml` pack."""
    bvh_text = bvh_path.read_text(encoding="utf-8")
    resolved_id = clip_id or re.sub(r"[^a-zA-Z0-9_]+", "_", bvh_path.stem).strip("_") or "bvh_clip"
    clip = _bvh_to_bclip_data(bvh_text, resolved_id)
    raw_bytes = serialize_bclip(clip)
    info = verify_bclip_bytes(raw_bytes)

    out_dir.mkdir(parents=True, exist_ok=True)
    bclip_rel = f"clips/{resolved_id}_initiator.bclip"
    bclip_path = out_dir / bclip_rel
    bclip_path.parent.mkdir(parents=True, exist_ok=True)
    bclip_path.write_bytes(raw_bytes)

    duration_sec = max(1e-3, clip.duration_ms / 1000.0)
    pack_slug = re.sub(r"[^a-z0-9-]+", "-", resolved_id.lower()).strip("-") or "clip"
    scene_data = SceneExportData(
        pack_id=f"bvh.{pack_slug}",
        pack_name=f"BVH Import ({resolved_id})",
        pack_version="0.1.0",
        scene_id=f"bvh_{resolved_id}".lower(),
        display_name=f"BVH Import: {resolved_id}",
        fps=clip.fps,
        unit_scale=1.0,
        roles=[
            RoleData(
                slot="initiator",
                anim_dict=f"backlot@bvh@{resolved_id}",
                bones=list(RAGE9_BIPED_V1_BONE_IDS.keys()),
                bclip_path=bclip_rel,
            )
        ],
        nodes=[
            NodeData(
                id=resolved_id,
                start_frame=1,
                end_frame=clip.frame_count,
                duration_sec=duration_sec,
                bclips={"initiator": clip},
            )
        ],
    )
    manifest_path, _report_path = write_export_bundle(scene_data, out_dir)
    return bclip_path, manifest_path, info


_BSDF_MAGIC = b"BSDF"
_BSDF_VERSION = 1
_BSDF_HEADER_STRUCT = struct.Struct("<4sHHBBBBHHf3f")
_BSDF_TRAILER_STRUCT = struct.Struct("<Q")


def serialize_bsdf(
    dims: Tuple[int, int, int],
    voxel_size_mm: float,
    origin_local: Tuple[float, float, float],
    parent_bone_id: int,
    voxels_i8: Iterable[int],
) -> bytes:
    """Serialize a local signed-distance field into `.bsdf` v1 binary format."""
    if len(dims) != 3:
        raise ValueError(f"BSDF dims must have 3 elements, got {len(dims)}")
    dim_x, dim_y, dim_z = (int(d) for d in dims)
    if not (1 <= dim_x <= 255 and 1 <= dim_y <= 255 and 1 <= dim_z <= 255):
        raise ValueError(f"BSDF dims must be in [1, 255], got {(dim_x, dim_y, dim_z)}")
    v_mm = float(voxel_size_mm)
    if not math.isfinite(v_mm) or v_mm <= 0.0:
        raise ValueError(f"BSDF voxel_size_mm must be finite and > 0, got {voxel_size_mm}")
    if len(origin_local) != 3 or not all(math.isfinite(float(v)) for v in origin_local):
        raise ValueError(f"BSDF origin_local must have 3 finite floats, got {origin_local}")
    ox, oy, oz = (float(v) for v in origin_local)
    bone_id = int(parent_bone_id)
    if not (0 <= bone_id <= 0xFFFF):
        raise ValueError(f"BSDF parent_bone_id must fit in u16, got {parent_bone_id}")

    clamped = [max(-127, min(127, int(v))) for v in voxels_i8]
    expected_count = dim_x * dim_y * dim_z
    if len(clamped) != expected_count:
        raise ValueError(f"BSDF voxel count mismatch: expected {expected_count}, got {len(clamped)}")

    header = _BSDF_HEADER_STRUCT.pack(
        _BSDF_MAGIC,
        _BSDF_VERSION,
        0,
        dim_x,
        dim_y,
        dim_z,
        0,
        bone_id,
        0,
        v_mm,
        ox,
        oy,
        oz,
    )
    payload = struct.pack(f"<{expected_count}b", *clamped)
    body = header + payload
    checksum = _fnv1a_64(body)
    return body + _BSDF_TRAILER_STRUCT.pack(checksum)


def verify_bsdf_bytes(data: bytes) -> Dict[str, Any]:
    """Verify magic, version, byte length, and FNV-1a-64 trailer of a `.bsdf` v1 buffer."""
    min_len = _BSDF_HEADER_STRUCT.size + _BSDF_TRAILER_STRUCT.size
    if len(data) < min_len:
        raise ValueError(f"bsdf buffer too short: {len(data)} < {min_len}")

    (
        magic,
        version,
        flags,
        dim_x,
        dim_y,
        dim_z,
        reserved_dim,
        parent_bone_id,
        reserved_u16,
        voxel_size_mm,
        ox,
        oy,
        oz,
    ) = _BSDF_HEADER_STRUCT.unpack_from(data, 0)
    if magic != _BSDF_MAGIC:
        raise ValueError(f"Invalid bsdf magic: {magic!r}")
    if version != _BSDF_VERSION:
        raise ValueError(f"Unsupported bsdf version: {version}")
    if dim_x < 1 or dim_y < 1 or dim_z < 1:
        raise ValueError(f"Invalid bsdf dims: {(dim_x, dim_y, dim_z)}")

    voxel_count = dim_x * dim_y * dim_z
    expected_len = _BSDF_HEADER_STRUCT.size + voxel_count + _BSDF_TRAILER_STRUCT.size
    if len(data) != expected_len:
        raise ValueError(f"bsdf byte length mismatch: expected {expected_len}, got {len(data)}")

    payload_end = len(data) - _BSDF_TRAILER_STRUCT.size
    (stored_checksum,) = _BSDF_TRAILER_STRUCT.unpack_from(data, payload_end)
    computed_checksum = _fnv1a_64(data[:payload_end])
    if stored_checksum != computed_checksum:
        raise ValueError(
            f"bsdf FNV-1a-64 checksum mismatch: stored={stored_checksum:#018x}, computed={computed_checksum:#018x}"
        )

    return {
        "magic": "BSDF",
        "version": version,
        "flags": flags,
        "reserved_dim": reserved_dim,
        "reserved_u16": reserved_u16,
        "dims": (dim_x, dim_y, dim_z),
        "parent_bone_id": parent_bone_id,
        "voxel_size_mm": voxel_size_mm,
        "origin_local": (ox, oy, oz),
        "voxel_count": voxel_count,
        "byte_size": len(data),
        "checksum_fnv1a64": stored_checksum,
    }


def bake_sdf_from_sampler(
    dims: Tuple[int, int, int],
    voxel_size_mm: float,
    origin_local: Tuple[float, float, float],
    parent_bone_id: int,
    sampler_fn: Any,
) -> bytes:
    """Sample `sampler_fn((x, y, z))` in meters at X-fastest voxel centers and serialize `.bsdf` v1."""
    dim_x, dim_y, dim_z = (int(d) for d in dims)
    voxel_size_m = float(voxel_size_mm) * 0.001
    ox, oy, oz = (float(origin_local[0]), float(origin_local[1]), float(origin_local[2]))
    voxels_i8: List[int] = []
    for z in range(dim_z):
        pz = oz + (z + 0.5) * voxel_size_m
        for y in range(dim_y):
            py = oy + (y + 0.5) * voxel_size_m
            for x in range(dim_x):
                px = ox + (x + 0.5) * voxel_size_m
                dist_m = float(sampler_fn((px, py, pz)))
                quant_mm = max(-127, min(127, int(round(dist_m * 1000.0))))
                voxels_i8.append(quant_mm)
    return serialize_bsdf((dim_x, dim_y, dim_z), voxel_size_mm, (ox, oy, oz), parent_bone_id, voxels_i8)


def _parse_kv_params(raw: str) -> Dict[str, Any]:
    out: Dict[str, Any] = {}
    for pair in raw.split(","):
        pair = pair.strip()
        if "=" not in pair:
            continue
        k, v = pair.split("=", 1)
        k, v = k.strip(), v.strip()
        if v.lower() in ("true", "false"):
            out[k] = v.lower() == "true"
        elif re.fullmatch(r"-?\d+", v):
            out[k] = int(v)
        elif re.fullmatch(r"-?\d+\.\d+", v):
            out[k] = float(v)
        else:
            out[k] = v
    return out


def _parse_csv_list(raw: Any, default: List[str]) -> List[str]:
    if raw is None:
        return list(default)
    if isinstance(raw, str):
        items = [part.strip() for part in raw.split(",") if part.strip()]
        return items if items else list(default)
    if isinstance(raw, (list, tuple)):
        items = [str(part).strip() for part in raw if str(part).strip()]
        return items if items else list(default)
    return list(default)


def _sanitize_role_slot(role: str) -> str:
    cleaned = re.sub(r"[^a-z0-9_]+", "_", str(role).strip().lower()).strip("_")
    if not cleaned:
        raise ValueError("Role slot must not be empty")
    return cleaned


def build_node_marker_name(node_id: str, posture_in: str, posture_out: str, looping: bool) -> str:
    """Build a canonical Backlot node timeline marker name (`node:<id>:<in>-><out>[:loop]`)."""
    clean_id = re.sub(r"[^a-zA-Z0-9_-]+", "_", str(node_id).strip()).strip("_")
    if not clean_id:
        raise ValueError("node_id must not be empty")
    p_in = str(posture_in).strip().lower()
    p_out = str(posture_out).strip().lower()
    if p_in not in VALID_POSTURES:
        raise ValueError(f"Invalid posture_in '{posture_in}'; expected one of {sorted(VALID_POSTURES)}")
    if p_out not in VALID_POSTURES:
        raise ValueError(f"Invalid posture_out '{posture_out}'; expected one of {sorted(VALID_POSTURES)}")
    suffix = ":loop" if looping else ""
    return f"node:{clean_id}:{p_in}->{p_out}{suffix}"


def build_window_marker_names(kind: str, role: str, input_action: str = "") -> Tuple[str, str]:
    """Build matching `(start, end)` Backlot action window marker names."""
    clean_kind = str(kind).strip().lower()
    if clean_kind not in VALID_WINDOWS:
        raise ValueError(f"Invalid window kind '{kind}'; expected one of {sorted(VALID_WINDOWS)}")
    clean_role = _sanitize_role_slot(role)
    clean_action = re.sub(r"[:\s]+", "_", str(input_action).strip()).strip("_")
    start_name = (
        f"win:{clean_kind}:{clean_role}:start:{clean_action}"
        if clean_action
        else f"win:{clean_kind}:{clean_role}:start"
    )
    end_name = f"win:{clean_kind}:{clean_role}:end"
    return start_name, end_name


def build_keyframe_marker_name(
    kind: str,
    role: str,
    params_csv: str = "",
    garment_slot: Optional[str] = None,
    garment_state: Optional[str] = None,
) -> str:
    """Build a canonical Backlot event keyframe marker name (`kf:<kind>:<role>:<...>`)."""
    clean_kind = str(kind).strip().lower()
    if clean_kind not in VALID_KEYFRAMES:
        raise ValueError(f"Invalid keyframe kind '{kind}'; expected one of {sorted(VALID_KEYFRAMES)}")
    clean_role = _sanitize_role_slot(role)
    if clean_kind == "garment_state":
        clean_slot = str(garment_slot or "").strip().lower()
        clean_state = str(garment_state or "").strip().lower()
        if clean_slot not in VALID_GARMENT_SLOTS:
            raise ValueError(
                f"Invalid garment_slot '{garment_slot}'; expected one of {sorted(VALID_GARMENT_SLOTS)}"
            )
        if clean_state not in VALID_GARMENT_STATES:
            raise ValueError(
                f"Invalid garment_state '{garment_state}'; expected one of {sorted(VALID_GARMENT_STATES)}"
            )
        return f"kf:garment_state:{clean_role}:{clean_slot}:{clean_state}"
    clean_params = str(params_csv).strip()
    return f"kf:{clean_kind}:{clean_role}:{clean_params}"


def parse_keyframe_marker(raw: str, time_sec: float = 0.0) -> Optional[KeyframeData]:
    """Parse `kf:<kind>:<role>:<k=v,...>` or `kf:garment_state:<role>:<slot>:<state>`."""
    text = str(raw).strip()
    if not text.startswith("kf:"):
        return None
    parts = text.split(":", 3)
    if len(parts) != 4:
        return None
    _, kind_raw, role_raw, tail = parts
    kind = kind_raw.strip().lower()
    role = role_raw.strip()
    if kind not in VALID_KEYFRAMES or not role:
        return None
    if kind == "garment_state":
        tail_parts = tail.split(":")
        if len(tail_parts) != 2:
            return None
        slot = tail_parts[0].strip().lower()
        state = tail_parts[1].strip().lower()
        if slot not in VALID_GARMENT_SLOTS or state not in VALID_GARMENT_STATES:
            return None
        return KeyframeData(
            time_sec=time_sec,
            kind=kind,
            role=role,
            garment_slot=slot,
            garment_state=state,
        )
    return KeyframeData(
        time_sec=time_sec,
        kind=kind,
        role=role,
        params=_parse_kv_params(tail),
    )


def build_ik_pin_name(source_role: str, limb: str, target_role: str, target_bone: str) -> str:
    """Build a canonical `IKPIN_<src>_<limb>_to_<dst>_<bone>` Empty object name."""
    src = _sanitize_role_slot(source_role)
    clean_limb = str(limb).strip().lower()
    if clean_limb not in VALID_LIMBS:
        raise ValueError(f"Invalid limb '{limb}'; expected one of {sorted(VALID_LIMBS)}")
    dst = _sanitize_role_slot(target_role)
    bone = str(target_bone).strip()
    if not bone or any(ch.isspace() for ch in bone):
        raise ValueError(f"Invalid target_bone '{target_bone}'")
    return f"IKPIN_{src}_{clean_limb}_to_{dst}_{bone}"


def _sanitize_socket_name(socket_name: str) -> str:
    raw = str(socket_name).strip()
    if raw.startswith("SOCKET_"):
        raw = raw[len("SOCKET_") :]
    cleaned = re.sub(r"[^a-z0-9_]+", "_", raw.lower()).strip("_")
    if not cleaned:
        raise ValueError("Socket name must not be empty")
    return cleaned


def build_socket_empty_name(socket_name: str) -> str:
    """Build a canonical `SOCKET_<socket_name>` Empty object name."""
    return f"SOCKET_{_sanitize_socket_name(socket_name)}"


def parse_socket_empty_name(obj_name: str) -> Optional[str]:
    """Parse a `SOCKET_<socket_name>` Empty object name into its canonical socket name."""
    text = str(obj_name).strip()
    if not text.startswith("SOCKET_"):
        return None
    suffix = text[len("SOCKET_") :]
    if not suffix or not re.fullmatch(r"[A-Za-z0-9_]+", suffix):
        return None
    return suffix.lower()


def _validate_anchor_bone_or_socket(raw: str, label: str = "bone/socket") -> str:
    text = str(raw).strip()
    if not text or any(ch.isspace() for ch in text) or "," in text or "->" in text:
        raise ValueError(f"Invalid {label} '{raw}'")
    colon_count = text.count(":")
    if colon_count > 1:
        raise ValueError(f"Invalid {label} '{raw}'; at most one ':' namespace separator is allowed")
    if colon_count == 1:
        ns, sock = text.split(":", 1)
        if not ns or not sock:
            raise ValueError(f"Invalid namespaced socket '{raw}'")
    return text


def _parse_offset_csv(raw: str) -> Optional[List[float]]:
    coords = [c.strip() for c in raw.split(",")]
    if len(coords) != 3:
        return None
    try:
        parsed = [float(c) for c in coords]
    except ValueError:
        return None
    if not all(math.isfinite(v) for v in parsed):
        return None
    return parsed


def build_contact_anchor_marker_name(
    kind: str,
    source_role: str,
    target_role: str,
    offset_local: Optional[Tuple[float, float, float]] = None,
    source_bone: Optional[str] = None,
    target_bone: Optional[str] = None,
) -> str:
    """Build a canonical contact-anchor marker name.

    Supports preset anchors (`anchor:<kind>:<src>-><dst>[:ox,oy,oz]`) and generic
    `bone_to_bone` anchors (`anchor:bone_to_bone:<src>:<src_bone>-><dst>:<dst_bone>[:ox,oy,oz]`),
    where `<src_bone>` / `<dst_bone>` may be any bone name or local/namespaced socket name.
    """
    clean_kind = str(kind).strip().lower()
    if clean_kind not in VALID_CONTACT_ANCHORS:
        raise ValueError(
            f"Invalid contact_anchor kind '{kind}'; expected one of {sorted(VALID_CONTACT_ANCHORS)}"
        )
    src = _sanitize_role_slot(source_role)
    dst = _sanitize_role_slot(target_role)
    if clean_kind in ("bone_to_bone", "corridor_align"):
        if source_bone is None or target_bone is None:
            raise ValueError(f"{clean_kind} contact anchor requires both source_bone and target_bone")
        clean_src_bone = _validate_anchor_bone_or_socket(source_bone, "source_bone")
        clean_dst_bone = _validate_anchor_bone_or_socket(target_bone, "target_bone")
        base = f"anchor:{clean_kind}:{src}:{clean_src_bone}->{dst}:{clean_dst_bone}"
    else:
        base = f"anchor:{clean_kind}:{src}->{dst}"
    if offset_local is not None:
        if len(offset_local) != 3 or not all(math.isfinite(float(v)) for v in offset_local):
            raise ValueError("offset_local must be 3 finite floats")
        ox, oy, oz = (float(v) for v in offset_local)
        return f"{base}:{ox:.4f},{oy:.4f},{oz:.4f}"
    return base


def parse_contact_anchor_marker(raw: str, default_source_role: Optional[str] = None) -> Optional[ContactAnchorData]:
    """Parse preset (`anchor:<kind>:<src>-><dst>[:ox,oy,oz]`) or generic
    `bone_to_bone` (`anchor:bone_to_bone:<src>:<src_bone>-><dst>:<dst_bone>[:ox,oy,oz]`)
    markers (including namespaced sockets such as `my_framework:mouth_center`) into ContactAnchorData.
    """
    text = str(raw).strip()
    if not text:
        return None
    if text.startswith("anchor:"):
        text = text[len("anchor:") :]
    kind_raw, sep, rest = text.partition(":")
    if not sep:
        return None
    kind = kind_raw.strip().lower()
    if kind not in VALID_CONTACT_ANCHORS:
        return None

    if kind in ("bone_to_bone", "corridor_align"):
        if "->" not in rest:
            return None
        lhs, rhs = rest.split("->", 1)
        lhs = lhs.strip()
        rhs = rhs.strip()
        if ":" in lhs:
            src_raw, src_bone_raw = lhs.split(":", 1)
        elif default_source_role is not None:
            src_raw, src_bone_raw = default_source_role, lhs
        else:
            return None

        if ":" not in rhs:
            return None
        dst_raw, dst_tail = rhs.split(":", 1)

        offset = [0.0, 0.0, 0.0]
        dst_bone_raw = dst_tail
        if ":" in dst_tail:
            maybe_bone, maybe_offset = dst_tail.rsplit(":", 1)
            if "," in maybe_offset:
                parsed_offset = _parse_offset_csv(maybe_offset)
                if parsed_offset is None:
                    return None
                offset = parsed_offset
                dst_bone_raw = maybe_bone

        try:
            src = _sanitize_role_slot(src_raw)
            dst = _sanitize_role_slot(dst_raw)
            src_bone = _validate_anchor_bone_or_socket(src_bone_raw, "source_bone")
            dst_bone = _validate_anchor_bone_or_socket(dst_bone_raw, "target_bone")
        except ValueError:
            return None

        return ContactAnchorData(
            source_role=src,
            target_role=dst,
            kind=kind,
            offset_local=offset,
            source_bone=src_bone,
            target_bone=dst_bone,
        )

    parts = rest.split(":")
    if not parts:
        return None
    roles_part = parts[0].strip()
    if "->" in roles_part:
        src_raw, dst_raw = roles_part.split("->", 1)
    elif default_source_role is not None:
        src_raw, dst_raw = default_source_role, roles_part
    else:
        return None

    try:
        src = _sanitize_role_slot(src_raw)
        dst = _sanitize_role_slot(dst_raw)
    except ValueError:
        return None

    offset = [0.0, 0.0, 0.0]
    if len(parts) >= 2 and parts[1].strip():
        parsed_offset = _parse_offset_csv(parts[1])
        if parsed_offset is None:
            return None
        offset = parsed_offset

    return ContactAnchorData(source_role=src, target_role=dst, kind=kind, offset_local=offset)


def _normalize_role_bone_positions(
    role_bone_positions_by_frame: Any,
) -> Dict[str, Dict[str, List[Tuple[float, float, float]]]]:
    """Normalize per-frame role/bone position samples into `{role: {bone: [(x,y,z), ...]}}`."""
    normalized: Dict[str, Dict[str, List[Tuple[float, float, float]]]] = {}
    if isinstance(role_bone_positions_by_frame, (list, tuple)):
        for frame_entry in role_bone_positions_by_frame:
            if not isinstance(frame_entry, dict):
                continue
            for role, bones in frame_entry.items():
                if not isinstance(bones, dict):
                    continue
                role_map = normalized.setdefault(str(role), {})
                for bone, pos in bones.items():
                    if isinstance(pos, (list, tuple)) and len(pos) == 3:
                        role_map.setdefault(str(bone), []).append((float(pos[0]), float(pos[1]), float(pos[2])))
        return normalized

    if isinstance(role_bone_positions_by_frame, dict):
        for role, val in role_bone_positions_by_frame.items():
            role_key = str(role)
            if isinstance(val, dict):
                role_map: Dict[str, List[Tuple[float, float, float]]] = {}
                for bone, samples in val.items():
                    if isinstance(samples, (list, tuple)):
                        if len(samples) == 3 and all(isinstance(c, (int, float)) for c in samples):
                            role_map[str(bone)] = [(float(samples[0]), float(samples[1]), float(samples[2]))]
                        else:
                            pts = [
                                (float(p[0]), float(p[1]), float(p[2]))
                                for p in samples
                                if isinstance(p, (list, tuple)) and len(p) == 3
                            ]
                            if pts:
                                role_map[str(bone)] = pts
                normalized[role_key] = role_map
            elif isinstance(val, (list, tuple)):
                role_map = {}
                for frame_bones in val:
                    if not isinstance(frame_bones, dict):
                        continue
                    for bone, pos in frame_bones.items():
                        if isinstance(pos, (list, tuple)) and len(pos) == 3:
                            role_map.setdefault(str(bone), []).append((float(pos[0]), float(pos[1]), float(pos[2])))
                normalized[role_key] = role_map
    return normalized


def detect_closest_contact_anchor_bones(
    role_bone_positions_by_frame: Any,
    threshold_m: float = 0.22,
) -> Optional[ContactAnchorData]:
    """Scan non-limb anchor bones (`SKEL_Head`, `SKEL_Spine3`, `SKEL_Spine1`, `SKEL_Pelvis`)
    between two roles and suggest a `bone_to_bone` ContactAnchorData when a pair stays within
    `threshold_m` across all sampled frames of a node.
    """
    if not math.isfinite(float(threshold_m)) or float(threshold_m) <= 0.0:
        return None
    by_role = _normalize_role_bone_positions(role_bone_positions_by_frame)
    role_names = list(by_role.keys())
    if len(role_names) < 2:
        return None

    best_score: Optional[Tuple[float, float]] = None
    best_match: Optional[Tuple[str, str, str, str]] = None

    for i in range(len(role_names)):
        for j in range(i + 1, len(role_names)):
            src_role = role_names[i]
            dst_role = role_names[j]
            src_bones = by_role[src_role]
            dst_bones = by_role[dst_role]
            for src_bone in CONTACT_ANCHOR_CANDIDATE_BONES:
                pts_a = src_bones.get(src_bone)
                if not pts_a:
                    continue
                for dst_bone in CONTACT_ANCHOR_CANDIDATE_BONES:
                    pts_b = dst_bones.get(dst_bone)
                    if not pts_b:
                        continue
                    n = min(len(pts_a), len(pts_b))
                    if n == 0:
                        continue
                    max_dist = 0.0
                    total_dist = 0.0
                    valid = True
                    for k in range(n):
                        ax, ay, az = pts_a[k]
                        bx, by, bz = pts_b[k]
                        d = math.sqrt((ax - bx) ** 2 + (ay - by) ** 2 + (az - bz) ** 2)
                        if not math.isfinite(d) or d > threshold_m:
                            valid = False
                            break
                        if d > max_dist:
                            max_dist = d
                        total_dist += d
                    if not valid:
                        continue
                    mean_dist = total_dist / float(n)
                    score = (mean_dist, max_dist)
                    if best_score is None or score < best_score:
                        best_score = score
                        best_match = (src_role, src_bone, dst_role, dst_bone)

    if best_match is None:
        return None
    src_role, src_bone, dst_role, dst_bone = best_match
    return ContactAnchorData(
        source_role=src_role,
        target_role=dst_role,
        kind="bone_to_bone",
        offset_local=[0.0, 0.0, 0.0],
        source_bone=src_bone,
        target_bone=dst_bone,
    )


def load_studio_nudges_json(path: Path) -> List[Dict[str, Any]]:
    """Read & validate `.backlot_studio_nudges.json` written by `AlignmentNudgeStore::save_atomic`."""
    nudge_path = Path(path)
    if not nudge_path.exists():
        return []
    if not nudge_path.is_file():
        raise ValueError(f"Nudge store path is not a file: {nudge_path}")
    size = nudge_path.stat().st_size
    if size > MAX_NUDGE_BYTES:
        raise ValueError(f"Nudge store exceeds maximum size of {MAX_NUDGE_BYTES} bytes ({size})")

    try:
        raw_obj = json.loads(nudge_path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        raise ValueError(f"Invalid JSON in {nudge_path}: {exc}") from exc

    if not isinstance(raw_obj, dict):
        raise ValueError("Nudge store root must be a JSON object")

    version = raw_obj.get("version")
    if isinstance(version, bool) or version != 1:
        raise ValueError(f"Unsupported nudge store version: {version!r} (expected 1)")

    entries = raw_obj.get("entries")
    if not isinstance(entries, list):
        raise ValueError("Nudge store 'entries' must be a JSON list")

    def _require_u64(container: Dict[str, Any], key: str, idx: int) -> int:
        val = container.get(key)
        if isinstance(val, bool) or not isinstance(val, int) or val < 0:
            raise ValueError(f"Nudge entry {idx} key '{key}' must be a non-negative integer")
        return int(val)

    def _read_finite_float(container: Dict[str, Any], key: str, lo: float, hi: float, idx: int) -> float:
        val = container.get(key, 0.0)
        if isinstance(val, bool) or not isinstance(val, (int, float)):
            raise ValueError(f"Nudge entry {idx} value '{key}' must be numeric")
        fval = float(val)
        if not math.isfinite(fval):
            return 0.0
        return _clamp(fval, lo, hi)

    parsed: List[Dict[str, Any]] = []
    for idx, item in enumerate(entries):
        if not isinstance(item, (list, tuple)) or len(item) != 2:
            raise ValueError(f"Nudge entry {idx} must be a [key, nudge] pair")
        key_obj, nudge_obj = item
        if not isinstance(key_obj, dict) or not isinstance(nudge_obj, dict):
            raise ValueError(f"Nudge entry {idx} key and nudge must be JSON objects")

        scene_hash = _require_u64(key_obj, "scene_hash", idx)
        skel_a = _require_u64(key_obj, "skel_a", idx)
        skel_b = _require_u64(key_obj, "skel_b", idx)

        dx_m = _read_finite_float(nudge_obj, "dx_m", -0.35, 0.35, idx)
        dy_m = _read_finite_float(nudge_obj, "dy_m", -0.35, 0.35, idx)
        dz_m = _read_finite_float(nudge_obj, "dz_m", -0.35, 0.35, idx)
        yaw_rad = _read_finite_float(nudge_obj, "yaw_rad", -math.pi, math.pi, idx)

        parsed.append(
            {
                "scene_hash": scene_hash,
                "skel_a": skel_a,
                "skel_b": skel_b,
                "dx_m": dx_m,
                "dy_m": dy_m,
                "dz_m": dz_m,
                "yaw_rad": yaw_rad,
                "yaw_deg": round(math.degrees(yaw_rad), 2),
            }
        )
    return parsed


def discover_backlot_cli(explicit: Optional[str] = None) -> Optional[str]:
    """Locate `backlot-cli` via explicit path, env var, PATH, or repo-relative target dirs."""
    candidates: List[Path] = []
    if explicit:
        candidates.append(Path(explicit).expanduser())
    env_cli = os.environ.get("BACKLOT_CLI")
    if env_cli:
        candidates.append(Path(env_cli).expanduser())

    exe_name = "backlot-cli.exe" if sys.platform.startswith("win") else "backlot-cli"
    which_hit = shutil.which(exe_name) or shutil.which("backlot-cli")
    if which_hit:
        candidates.append(Path(which_hit))

    repo_root = Path(__file__).resolve().parents[2]
    candidates.extend([
        repo_root / "target" / "release" / exe_name,
        repo_root / "target" / "debug" / exe_name,
    ])

    for cand in candidates:
        if cand.is_file() and os.access(cand, os.X_OK):
            return str(cand)
    return None


def validate_scene_export(data: SceneExportData) -> List[str]:
    """Validate Blender rig & timing invariants before emitting manifest.toml."""
    errors: List[str] = []
    if abs(data.unit_scale - 1.0) > 1e-4:
        errors.append(f"Blender unit_scale must be 1.0 (meters), found {data.unit_scale}")
    if data.fps not in (24, 30, 60):
        errors.append(f"Unsupported FPS {data.fps}; expected 24, 30, or 60")
    if data.move_speed not in VALID_MOVE_SPEEDS:
        errors.append(f"Unsupported move_speed '{data.move_speed}'; expected one of {sorted(VALID_MOVE_SPEEDS)}")
    if not data.roles:
        errors.append("No armatures tagged with custom property `backlot_role`")
    if not data.nodes:
        errors.append("No timeline nodes defined (add `node:<id>:standing->standing` markers)")

    role_slots = {r.slot for r in data.roles}
    for role in data.roles:
        if role.bones:
            missing = [b for b in REQUIRED_BIPED_BONES if b not in role.bones]
            if missing:
                errors.append(
                    f"Role '{role.slot}' missing canonical rage9_biped_v1 bones: {', '.join(missing[:5])}"
                )
    seen_sockets: Set[str] = set()
    for sock in data.sockets:
        if not sock.name or not re.fullmatch(r"[a-z0-9_]+", sock.name):
            errors.append(f"Socket '{sock.name}' has invalid name (expected [a-z0-9_]+)")
        elif sock.name in seen_sockets:
            errors.append(f"Duplicate socket name '{sock.name}'")
        else:
            seen_sockets.add(sock.name)
        if not sock.parent_bone or any(ch.isspace() for ch in sock.parent_bone):
            errors.append(f"Socket '{sock.name}' has invalid parent_bone '{sock.parent_bone}'")
        if len(sock.offset_local) != 3 or not all(math.isfinite(float(v)) for v in sock.offset_local):
            errors.append(f"Socket '{sock.name}' offset_local must contain 3 finite floats")
        if len(sock.rotation_deg) != 3 or not all(math.isfinite(float(v)) for v in sock.rotation_deg):
            errors.append(f"Socket '{sock.name}' rotation_deg must contain 3 finite floats")
        if sock.proxy_part is not None and sock.proxy_part not in VALID_PROXY_PARTS:
            errors.append(
                f"Socket '{sock.name}' has invalid proxy_part '{sock.proxy_part}'; expected one of {sorted(VALID_PROXY_PARTS)}"
            )
        if sock.kind not in VALID_SOCKET_KINDS:
            errors.append(
                f"Socket '{sock.name}' has invalid kind '{sock.kind}'; expected one of {sorted(VALID_SOCKET_KINDS)}"
            )
        for fname in (
            "entry_radius_m",
            "min_depth_m",
            "max_depth_m",
            "max_bend_per_joint_deg",
            "compliance",
            "max_squish_mm",
        ):
            fval = getattr(sock, fname)
            if fval is not None and not math.isfinite(float(fval)):
                errors.append(f"Socket '{sock.name}' {fname} must be a finite float")
        if sock.curve_bend_deg is not None:
            if len(sock.curve_bend_deg) != 2 or not all(
                math.isfinite(float(v)) for v in sock.curve_bend_deg
            ):
                errors.append(f"Socket '{sock.name}' curve_bend_deg must contain 2 finite floats")
        if sock.entry_radius_m is not None and float(sock.entry_radius_m) <= 0.0:
            errors.append(f"Socket '{sock.name}' entry_radius_m must be > 0")
        if (
            sock.min_depth_m is not None
            and sock.max_depth_m is not None
            and float(sock.min_depth_m) > float(sock.max_depth_m)
        ):
            errors.append(f"Socket '{sock.name}' min_depth_m cannot exceed max_depth_m")
        if sock.chain_bones is not None:
            for b in sock.chain_bones:
                if not b or any(ch.isspace() for ch in b):
                    errors.append(f"Socket '{sock.name}' chain_bones contains invalid bone '{b}'")
        if sock.segment_radii_m is not None:
            if not all(math.isfinite(float(v)) and float(v) > 0.0 for v in sock.segment_radii_m):
                errors.append(f"Socket '{sock.name}' segment_radii_m values must be finite floats > 0")
        if sock.patch_radii_m is not None:
            if len(sock.patch_radii_m) != 3 or not all(
                math.isfinite(float(v)) and float(v) > 0.0 for v in sock.patch_radii_m
            ):
                errors.append(f"Socket '{sock.name}' patch_radii_m must contain 3 finite floats > 0")
        if sock.sdf_path is not None and not str(sock.sdf_path).strip():
            errors.append(f"Socket '{sock.name}' sdf_path cannot be empty")

    for node in data.nodes:
        if node.duration_sec <= 0.0:
            errors.append(f"Node '{node.id}' has non-positive duration {node.duration_sec}")
        if node.posture_in not in VALID_POSTURES or node.posture_out not in VALID_POSTURES:
            errors.append(
                f"Node '{node.id}' has invalid posture ({node.posture_in} -> {node.posture_out})"
            )
        if node.contact_anchor is not None:
            ca = node.contact_anchor
            if ca.kind not in VALID_CONTACT_ANCHORS:
                errors.append(
                    f"Node '{node.id}' has invalid contact_anchor kind '{ca.kind}'; expected one of {sorted(VALID_CONTACT_ANCHORS)}"
                )
            if ca.source_role not in role_slots:
                errors.append(
                    f"Node '{node.id}' contact_anchor references unknown source_role '{ca.source_role}'"
                )
            if ca.target_role not in role_slots:
                errors.append(
                    f"Node '{node.id}' contact_anchor references unknown target_role '{ca.target_role}'"
                )
            if ca.kind in ("bone_to_bone", "corridor_align"):
                if not ca.source_bone or not ca.target_bone:
                    errors.append(
                        f"Node '{node.id}' {ca.kind} contact_anchor requires source_bone and target_bone"
                    )
                else:
                    for lbl, bval in (("source_bone", ca.source_bone), ("target_bone", ca.target_bone)):
                        try:
                            _validate_anchor_bone_or_socket(bval, lbl)
                        except ValueError as exc:
                            errors.append(f"Node '{node.id}' contact_anchor: {exc}")
            if len(ca.offset_local) != 3 or not all(math.isfinite(float(v)) for v in ca.offset_local):
                errors.append(
                    f"Node '{node.id}' contact_anchor offset_local must contain 3 finite floats"
                )
        for win in node.windows:
            if win.kind not in VALID_WINDOWS:
                errors.append(f"Node '{node.id}' has invalid window kind '{win.kind}'")
            if win.role not in role_slots:
                errors.append(f"Node '{node.id}' window references unknown role '{win.role}'")
            if win.start_sec < 0.0 or win.start_sec >= win.end_sec or win.end_sec > node.duration_sec + 1e-4:
                errors.append(
                    f"Node '{node.id}' window [{win.start_sec:.3f}, {win.end_sec:.3f}] invalid for duration {node.duration_sec:.3f}"
                )
        for pin in node.ik_pins:
            prev_t = -1.0
            for t, w in pin.weight_curve:
                if t < prev_t - 1e-5 or t < -1e-5 or t > node.duration_sec + 1e-4 or not (0.0 <= w <= 1.0):
                    errors.append(
                        f"Node '{node.id}' IK pin '{pin.source_role}.{pin.limb}' has invalid weight_curve point [{t:.3f}, {w:.3f}]"
                    )
                    break
                prev_t = t
        for kf in node.keyframes:
            if kf.kind not in VALID_KEYFRAMES:
                errors.append(f"Node '{node.id}' has invalid keyframe kind '{kf.kind}'")
            if kf.role not in role_slots:
                errors.append(f"Node '{node.id}' keyframe references unknown role '{kf.role}'")
            if kf.time_sec < -1e-5 or kf.time_sec > node.duration_sec + 1e-4:
                errors.append(
                    f"Node '{node.id}' keyframe time_sec {kf.time_sec:.3f} invalid for duration {node.duration_sec:.3f}"
                )
            if kf.kind == "garment_state":
                if kf.garment_slot not in VALID_GARMENT_SLOTS:
                    errors.append(
                        f"Node '{node.id}' garment_state keyframe has invalid garment_slot '{kf.garment_slot}'; "
                        f"expected one of {sorted(VALID_GARMENT_SLOTS)}"
                    )
                if kf.garment_state not in VALID_GARMENT_STATES:
                    errors.append(
                        f"Node '{node.id}' garment_state keyframe has invalid garment_state '{kf.garment_state}'; "
                        f"expected one of {sorted(VALID_GARMENT_STATES)}"
                    )
    return errors


def render_manifest_toml(data: SceneExportData) -> str:
    """Serialize a validated SceneExportData into a schema-v1 Backlot manifest.toml."""
    lines: List[str] = [
        "schema_version = 1",
        "",
        "[pack]",
        f"id = {_toml_str(data.pack_id)}",
        f"name = {_toml_str(data.pack_name)}",
        f"version = {_toml_str(data.pack_version)}",
        'authors = ["Blender Export"]',
        'min_framework_version = "0.1.0"',
        'tags = ["blender_export"]',
        "",
        "[blender]",
        'coordinate_space = "z_up_rh"',
        'forward_axis = "-Y"',
        f"unit_scale = {data.unit_scale:.1f}",
        f"fps = {data.fps}",
        'rig_profile = "rage9_biped_v1"',
        'root_motion_bone = "SKEL_ROOT"',
        "",
        "[assets]",
        'clips_dir = "clips"',
        "",
        "[bone_masks.full_body_locomotion]",
        'mode = "override"',
        'bones = ["SKEL_ROOT"]',
        "include_children = true",
        "preserve_cloth_hair = true",
        "",
        "[bone_masks.upper_body_additive]",
        'mode = "additive"',
        'bones = ["SKEL_Spine1", "SKEL_Spine2", "SKEL_Spine3", "SKEL_L_UpperArm", "SKEL_R_UpperArm"]',
        "preserve_cloth_hair = true",
        "",
    ]

    for sock in data.sockets:
        off = ", ".join(f"{float(v):.4f}" for v in sock.offset_local)
        lines.extend([
            f"[sockets.{sock.name}]",
            f"parent_bone = {_toml_str(sock.parent_bone)}",
            f"offset_local = [{off}]",
        ])
        if any(abs(float(v)) > 1e-4 for v in sock.rotation_deg):
            rot = ", ".join(f"{float(v):.2f}" for v in sock.rotation_deg)
            lines.append(f"rotation_deg = [{rot}]")
        if sock.proxy_part:
            lines.append(f"proxy_part = {_toml_str(sock.proxy_part)}")
        if sock.kind != "point":
            lines.append(f"kind = {_toml_str(sock.kind)}")
        if sock.entry_radius_m is not None:
            lines.append(f"entry_radius_m = {float(sock.entry_radius_m):.4f}")
        if sock.min_depth_m is not None:
            lines.append(f"min_depth_m = {float(sock.min_depth_m):.4f}")
        if sock.max_depth_m is not None:
            lines.append(f"max_depth_m = {float(sock.max_depth_m):.4f}")
        if sock.curve_bend_deg is not None:
            bend_str = ", ".join(f"{float(v):.2f}" for v in sock.curve_bend_deg)
            lines.append(f"curve_bend_deg = [{bend_str}]")
        if sock.chain_bones is not None:
            lines.append(f"chain_bones = {_toml_val(list(sock.chain_bones))}")
        if sock.segment_radii_m is not None:
            radii_str = ", ".join(f"{float(v):.4f}" for v in sock.segment_radii_m)
            lines.append(f"segment_radii_m = [{radii_str}]")
        if sock.max_bend_per_joint_deg is not None:
            lines.append(f"max_bend_per_joint_deg = {float(sock.max_bend_per_joint_deg):.2f}")
        if sock.patch_radii_m is not None:
            pr_str = ", ".join(f"{float(v):.4f}" for v in sock.patch_radii_m)
            lines.append(f"patch_radii_m = [{pr_str}]")
        if sock.compliance is not None:
            lines.append(f"compliance = {float(sock.compliance):.4f}")
        if sock.max_squish_mm is not None:
            lines.append(f"max_squish_mm = {float(sock.max_squish_mm):.2f}")
        if sock.sdf_path:
            lines.append(f"sdf_path = {_toml_str(sock.sdf_path)}")
        lines.append("")

    lines.extend([
        "[[scenes]]",
        f"id = {_toml_str(data.scene_id)}",
        f"display_name = {_toml_str(data.display_name)}",
        f"entry_node = {_toml_str(data.nodes[0].id)}",
        "priority = 55",
        f"visibility_tags = {_toml_val(data.visibility_tags)}",
        'wanted_escalation = "none"',
        f"allowed_anchors = {_toml_val(data.allowed_anchors)}",
        "",
        "[scenes.approach]",
    ])
    if data.capture_radius_m is not None:
        lines.append(f"capture_radius_m = {data.capture_radius_m:.3f}")
    lines.extend([
        f"move_speed = {_toml_str(data.move_speed)}",
        f"max_slope_deg = {data.max_slope_deg:.1f}",
        "",
    ])

    for role in data.roles:
        lines.extend([
            "[[scenes.roles]]",
            f"slot = {_toml_str(role.slot)}",
            "required = true",
            'skeleton_tags = ["humanoid_biped"]',
            'archetype_tags = ["any"]',
            f"allow_pelvis_compensation = {'true' if role.allow_pelvis_compensation else 'false'}",
            f"max_knee_flex_deg = {role.max_knee_flex_deg:.1f}",
            "",
        ])

    for node in data.nodes:
        lines.extend([
            "[[scenes.nodes]]",
            f"id = {_toml_str(node.id)}",
            f"duration_sec = {node.duration_sec:.3f}",
            f"looping = {'true' if node.looping else 'false'}",
            f"posture_in = {_toml_str(node.posture_in)}",
            f"posture_out = {_toml_str(node.posture_out)}",
            "",
        ])
        if node.contact_anchor is not None:
            ca = node.contact_anchor
            ca_off = ", ".join(f"{float(v):.4f}" for v in ca.offset_local)
            lines.extend([
                "  [scenes.nodes.contact_anchor]",
                f"  source_role = {_toml_str(ca.source_role)}",
                f"  target_role = {_toml_str(ca.target_role)}",
                f"  kind = {_toml_str(ca.kind)}",
            ])
            if ca.source_bone:
                lines.append(f"  source_bone = {_toml_str(ca.source_bone)}")
            if ca.target_bone:
                lines.append(f"  target_bone = {_toml_str(ca.target_bone)}")
            lines.extend([
                f"  offset_local = [{ca_off}]",
                "",
            ])
        for role in data.roles:
            clip_name = f"{node.id}_{role.slot}"
            bclip_rel = role.bclip_path or f"clips/{clip_name}.bclip"
            lines.extend([
                "  [[scenes.nodes.clips]]",
                f"  role = {_toml_str(role.slot)}",
                f"  anim_dict = {_toml_str(role.anim_dict)}",
                f"  anim_clip = {_toml_str(clip_name)}",
                f"  bclip_path = {_toml_str(bclip_rel)}",
                f"  bone_mask = {_toml_str(role.bone_mask)}",
                "  blend_in_sec = 0.20",
                "  blend_out_sec = 0.20",
                "  rate = 1.0",
                "",
            ])
        for pin in node.ik_pins:
            pole = POLE_HINT_FOR_LIMB.get(pin.limb, "SKEL_R_Forearm")
            curve = ", ".join(f"[{t:.3f}, {w:.3f}]" for t, w in pin.weight_curve)
            off = ", ".join(f"{v:.4f}" for v in pin.offset_local)
            lines.extend([
                "  [[scenes.nodes.ik_pins]]",
                f"  source_role = {_toml_str(pin.source_role)}",
                f"  limb = {_toml_str(pin.limb)}",
                '  target_kind = "role_bone"',
                f"  target_role = {_toml_str(pin.target_role)}",
                f"  target_bone = {_toml_str(pin.target_bone)}",
                f"  offset_local = [{off}]",
                f"  pole_hint_bone = {_toml_str(pole)}",
                f"  weight_curve = [{curve}]",
                "",
            ])
        for win in node.windows:
            lines.extend([
                "  [[scenes.nodes.windows]]",
                f"  kind = {_toml_str(win.kind)}",
                f"  role = {_toml_str(win.role)}",
                f"  start_sec = {win.start_sec:.3f}",
                f"  end_sec = {win.end_sec:.3f}",
            ])
            if win.input_action:
                lines.append(f"  input_action = {_toml_str(win.input_action)}")
            lines.append("")
        for kf in node.keyframes:
            lines.extend([
                "  [[scenes.nodes.keyframes]]",
                f"  time_sec = {kf.time_sec:.3f}",
                f"  kind = {_toml_str(kf.kind)}",
                f"  role = {_toml_str(kf.role)}",
            ])
            if kf.kind == "garment_state":
                if kf.garment_slot:
                    lines.append(f"  garment_slot = {_toml_str(kf.garment_slot)}")
                if kf.garment_state:
                    lines.append(f"  garment_state = {_toml_str(kf.garment_state)}")
                if kf.params:
                    param_str = ", ".join(f"{k} = {_toml_val(v)}" for k, v in kf.params.items())
                    lines.append(f"  params = {{ {param_str} }}")
            else:
                param_str = ", ".join(f"{k} = {_toml_val(v)}" for k, v in kf.params.items())
                lines.append(f"  params = {{ {param_str} }}")
            lines.append("")

    # Auto-connect sequential nodes with `on_complete` transitions.
    for i in range(len(data.nodes) - 1):
        lines.extend([
            "[[scenes.edges]]",
            f"from = {_toml_str(data.nodes[i].id)}",
            f"to = {_toml_str(data.nodes[i + 1].id)}",
            'trigger = "on_complete"',
            "crossfade_sec = 0.20",
            "",
        ])

    return "\n".join(lines).rstrip() + "\n"


def write_export_bundle(data: SceneExportData, out_dir: Path) -> Tuple[Path, Path]:
    errors = validate_scene_export(data)
    if errors:
        raise ValueError("Blender export validation failed:\n  - " + "\n  - ".join(errors))
    out_dir.mkdir(parents=True, exist_ok=True)
    written_bclips: List[str] = []
    for node in data.nodes:
        for role_slot, bclip in node.bclips.items():
            bclip_rel = f"clips/{node.id}_{role_slot}.bclip"
            write_bclip(bclip, out_dir / bclip_rel)
            written_bclips.append(bclip_rel)
    manifest_path = out_dir / "manifest.toml"
    report_path = out_dir / "rig_export_report.json"
    manifest_path.write_text(render_manifest_toml(data), encoding="utf-8")
    report = {
        "pack_id": data.pack_id,
        "scene_id": data.scene_id,
        "fps": data.fps,
        "unit_scale": data.unit_scale,
        "roles": [r.slot for r in data.roles],
        "sockets": [s.name for s in data.sockets],
        "bclips": written_bclips,
        "nodes": [
            {
                "id": n.id,
                "start_frame": n.start_frame,
                "end_frame": n.end_frame,
                "duration_sec": round(n.duration_sec, 4),
                "posture": f"{n.posture_in} -> {n.posture_out}",
                "contact_anchor": n.contact_anchor.kind if n.contact_anchor is not None else None,
                "ik_pin_count": len(n.ik_pins),
                "window_count": len(n.windows),
                "keyframe_count": len(n.keyframes),
                "root_motion": {
                    role_slot: {
                        "bone": rm.bone,
                        "displacement_m": [round(v, 4) for v in rm.displacement_m],
                        "horizontal_distance_m": round(rm.horizontal_distance_m, 4),
                        "avg_speed_mps": round(rm.avg_speed_mps, 4),
                        "peak_speed_mps": round(rm.peak_speed_mps, 4),
                        "yaw_delta_deg": round(rm.yaw_delta_deg, 2),
                    }
                    for role_slot, rm in n.root_motion.items()
                },
            }
            for n in data.nodes
        ],
    }
    report_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return manifest_path, report_path


def _truncate_utf8(text: str, max_bytes: int = 128) -> str:
    raw = text.encode("utf-8")
    if len(raw) <= max_bytes:
        return text
    return raw[:max_bytes].decode("utf-8", errors="ignore")


def _collect_bclip_markers(node: NodeData, role_slot: str) -> List[BclipMarker]:
    markers: List[BclipMarker] = []
    for win in node.windows:
        if win.role != role_slot:
            continue
        kind = 2 if win.kind == "hit" else (3 if win.kind == "parry" else 0)
        label = f"{win.kind}:{win.input_action}" if win.input_action else win.kind
        markers.append(
            BclipMarker(
                time_ms=max(0, int(round(win.start_sec * 1000.0))),
                kind=kind,
                name=_truncate_utf8(label),
            )
        )
    for kf in node.keyframes:
        if kf.role != role_slot:
            continue
        kind = 1 if kf.kind == "audio_cue" else (4 if kf.kind == "prop_attach" else 0)
        label = str(kf.params.get("cue") or kf.params.get("prop") or kf.kind)
        markers.append(
            BclipMarker(
                time_ms=max(0, int(round(kf.time_sec * 1000.0))),
                kind=kind,
                name=_truncate_utf8(label),
            )
        )
    markers.sort(key=lambda m: m.time_ms)
    return markers


def _euler_xyz_to_quat(rx: float, ry: float, rz: float) -> Tuple[float, float, float, float]:
    cx, sx = math.cos(rx * 0.5), math.sin(rx * 0.5)
    cy, sy = math.cos(ry * 0.5), math.sin(ry * 0.5)
    cz, sz = math.cos(rz * 0.5), math.sin(rz * 0.5)
    qx = sx * cy * cz - cx * sy * sz
    qy = cx * sy * cz + sx * cy * sz
    qz = cx * cy * sz - sx * sy * cz
    qw = cx * cy * cz + sx * sy * sz
    return (qx, qy, qz, qw)


def _build_demo_bclip(node: NodeData, role_slot: str, fps: int) -> BclipData:
    """Build a deterministic demo clip in `z_up_rh` (`-Y` forward, `+Z` up, `Left = +X`, `Right = -X`).

    Only root/pelvis tracks carry local translations; all rotational chain bones
    (spine, head, arms, hands) export clean rotations only so height-delta retargeting
    never bakes fixed rig bone lengths into target skeletons.
    """
    frame_count = max(1, node.end_frame - node.start_frame + 1)
    duration_ms = max(1, int(round(node.duration_sec * 1000.0)))
    is_initiator = role_slot == "initiator"
    sign = 1.0 if is_initiator else -1.0

    pelvis_t: List[Tuple[float, float, float]] = []
    pelvis_r: List[Tuple[float, float, float, float]] = []
    spine3_r: List[Tuple[float, float, float, float]] = []
    head_r: List[Tuple[float, float, float, float]] = []
    l_upper_arm_r: List[Tuple[float, float, float, float]] = []
    l_forearm_r: List[Tuple[float, float, float, float]] = []
    lhand_r: List[Tuple[float, float, float, float]] = []
    r_upper_arm_r: List[Tuple[float, float, float, float]] = []
    r_forearm_r: List[Tuple[float, float, float, float]] = []
    rhand_r: List[Tuple[float, float, float, float]] = []

    rm_metrics = node.root_motion.get(role_slot, RootMotionMetrics())
    root_motion_frames: List[Tuple[float, float, float, float]] = []
    prev_disp = (0.0, 0.0, 0.0, 0.0)

    denom = float(max(1, frame_count - 1))
    for i in range(frame_count):
        u = i / denom
        # Looping hold nodes stay at steady hold (`ease = 1.0`) with periodic `wave` so frame[0] == frame[N-1].
        ease = 1.0 if node.looping else (0.5 - 0.5 * math.cos(math.pi * u))
        wave = math.sin(2.0 * math.pi * u)

        # z_up_rh with -Y forward, +Z up, Left = +X, Right = -X:
        # SKEL_Pelvis translation is exported as a rest-relative delta (`0.0` = standing pelvis height)
        # so 5'0"/6'5" peds preserve their own rest height instead of baking 5'10".
        pelvis_t.append((0.0, -0.02 * sign * ease, 0.015 * wave))
        pelvis_r.append(_euler_xyz_to_quat(0.06 * sign * ease, 0.02 * wave, 0.04 * sign * ease))
        spine3_r.append(_euler_xyz_to_quat(0.14 * sign * ease, 0.0, -0.08 * sign * ease))
        head_r.append(_euler_xyz_to_quat(-0.08 * sign * ease, 0.03 * wave, 0.05 * sign * ease))

        # Arms/hands are rotation-only with mirrored Y/Z signs for Left (+X) vs Right (-X).
        # Negative rx raises a hanging (-Z) arm forward toward -Y.
        l_upper_arm_r.append(
            _euler_xyz_to_quat((-0.45 if is_initiator else -0.20) * ease, -0.12 * ease, -0.10 * ease)
        )
        l_forearm_r.append(
            _euler_xyz_to_quat((-0.35 if is_initiator else -0.25) * ease, 0.0, -0.05 * wave)
        )
        lhand_r.append(_euler_xyz_to_quat(-0.20 * ease, 0.15 * sign, -0.10 * wave))

        r_upper_arm_r.append(
            _euler_xyz_to_quat((-0.65 if is_initiator else -0.18) * ease, 0.12 * ease, 0.12 * ease)
        )
        r_forearm_r.append(
            _euler_xyz_to_quat((-0.40 if is_initiator else -0.22) * ease, 0.0, 0.05 * wave)
        )
        rhand_r.append(_euler_xyz_to_quat(-0.25 * ease, -0.20 * sign, 0.10 * wave))

        cur_x = rm_metrics.displacement_m[0] * ease
        cur_y = rm_metrics.displacement_m[1] * ease
        cur_z = rm_metrics.displacement_m[2] * ease
        cur_yaw = rm_metrics.yaw_delta_deg * ease
        if i == 0:
            root_motion_frames.append((0.0, 0.0, 0.0, 0.0))
        else:
            root_motion_frames.append((
                cur_x - prev_disp[0],
                cur_y - prev_disp[1],
                cur_z - prev_disp[2],
                cur_yaw - prev_disp[3],
            ))
        prev_disp = (cur_x, cur_y, cur_z, cur_yaw)

    tracks = [
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_Pelvis"], translations=pelvis_t, rotations=pelvis_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_Spine3"], rotations=spine3_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_Head"], rotations=head_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_L_UpperArm"], rotations=l_upper_arm_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_L_Forearm"], rotations=l_forearm_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_L_Hand"], rotations=lhand_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_R_UpperArm"], rotations=r_upper_arm_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_R_Forearm"], rotations=r_forearm_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_R_Hand"], rotations=rhand_r),
    ]

    return BclipData(
        clip_name=f"{node.id}_{role_slot}",
        fps=fps,
        frame_count=frame_count,
        duration_ms=duration_ms,
        looping=node.looping,
        additive=False,
        tracks=tracks,
        root_motion=root_motion_frames,
        markers=_collect_bclip_markers(node, role_slot),
    )


def build_demo_scene() -> SceneExportData:
    """Deterministic sample scene mirroring a multi-node Blender timeline export."""
    scene_data = SceneExportData(
        pack_id="studio.blender-demo",
        pack_name="Blender Exported Demo Pack",
        pack_version="0.1.0",
        scene_id="blender_wall_pin_demo",
        display_name="Blender Wall Pin Takedown (Exported)",
        fps=30,
        unit_scale=1.0,
        roles=[
            RoleData(
                slot="initiator",
                anim_dict="studio@blender@demo",
                allow_pelvis_compensation=True,
                max_knee_flex_deg=48.0,
                bones=list(REQUIRED_BIPED_BONES),
            ),
            RoleData(
                slot="target",
                anim_dict="studio@blender@demo",
                allow_pelvis_compensation=True,
                max_knee_flex_deg=35.0,
                bones=list(REQUIRED_BIPED_BONES),
            ),
        ],
        nodes=[
            NodeData(
                id="pin_enter",
                start_frame=1,
                end_frame=31,
                duration_sec=1.0,
                looping=False,
                posture_in="standing",
                posture_out="wall",
                ik_pins=[
                    IkPinData(
                        source_role="initiator",
                        limb="right_hand",
                        target_role="target",
                        target_bone="SKEL_Spine3",
                        offset_local=[0.02, 0.12, 0.05],
                        weight_curve=[[0.0, 0.0], [0.45, 1.0], [1.0, 1.0]],
                    )
                ],
                windows=[
                    WindowData(
                        kind="parry",
                        role="target",
                        start_sec=0.3,
                        end_sec=0.8,
                        input_action="melee_counter",
                    )
                ],
                keyframes=[
                    KeyframeData(
                        time_sec=0.25,
                        kind="audio_cue",
                        role="target",
                        params={"cue": "impact_wall_heavy", "volume": 0.9},
                    )
                ],
                root_motion={
                    "initiator": RootMotionMetrics(
                        displacement_m=[0.0, -0.35, 0.0],
                        horizontal_distance_m=0.35,
                        avg_speed_mps=0.35,
                        peak_speed_mps=0.55,
                        yaw_delta_deg=0.0,
                    ),
                    "target": RootMotionMetrics(),
                },
            ),
            NodeData(
                id="pin_hold",
                start_frame=31,
                end_frame=91,
                duration_sec=2.0,
                looping=True,
                posture_in="wall",
                posture_out="wall",
                ik_pins=[
                    IkPinData(
                        source_role="initiator",
                        limb="right_hand",
                        target_role="target",
                        target_bone="SKEL_Spine3",
                        offset_local=[0.02, 0.12, 0.05],
                        weight_curve=[[0.0, 1.0], [2.0, 1.0]],
                    )
                ],
                root_motion={
                    "initiator": RootMotionMetrics(),
                    "target": RootMotionMetrics(),
                },
            ),
        ],
        capture_radius_m=None,  # Auto-derived dynamically from SkeletonMetrics
        move_speed="walk",
        max_slope_deg=15.0,
        visibility_tags=["public_disturbance"],
        allowed_anchors=["wall", "open_ground"],
    )
    for node in scene_data.nodes:
        for role in scene_data.roles:
            node.bclips[role.slot] = _build_demo_bclip(node, role.slot, scene_data.fps)
    return scene_data


def run_backlot_lint(manifest_path: Path, backlot_cli: Optional[str] = None) -> Tuple[bool, str]:
    """Run `backlot-cli lint <manifest> --format json` if available via config, PATH, or target/."""
    cli_bin = discover_backlot_cli(backlot_cli)
    if not cli_bin:
        return True, "backlot-cli not found (set path in Add-on Preferences or build target/debug/backlot-cli)"
    cmd = [cli_bin, "lint", str(manifest_path), "--format", "json"]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
        return proc.returncode == 0, (proc.stdout or proc.stderr).strip()
    except OSError as exc:
        return False, f"failed to execute {cli_bin}: {exc}"


# ---------------------------------------------------------------------------
# Blender 4.x / 5.x Integration (loaded only when running inside Blender's `bpy`)
# ---------------------------------------------------------------------------
try:
    import bpy  # type: ignore
except ImportError:
    bpy = None

HAS_BPY = bpy is not None


def _iter_action_fcurves(obj: Any) -> Iterable[Any]:
    """Yield F-Curves for an object across both Blender 4.x legacy and 5.x layered Actions."""
    anim = getattr(obj, "animation_data", None)
    action = getattr(anim, "action", None) if anim is not None else None
    if action is None:
        return

    # Blender 5.x / 4.4+ slotted & layered Action API
    layers = getattr(action, "layers", None)
    if layers is not None and len(layers) > 0:
        slot = getattr(anim, "action_slot", None)
        yielded = False
        for layer in layers:
            for strip in getattr(layer, "strips", []):
                cbag = None
                if slot is not None and hasattr(strip, "channelbag"):
                    try:
                        cbag = strip.channelbag(slot)
                    except Exception:
                        cbag = None
                if cbag is not None:
                    for fc in getattr(cbag, "fcurves", []):
                        yielded = True
                        yield fc
                else:
                    for bag in getattr(strip, "channelbags", []):
                        for fc in getattr(bag, "fcurves", []):
                            yielded = True
                            yield fc
        if yielded:
            return

    # Legacy Blender 4.x Action.fcurves API
    for fc in getattr(action, "fcurves", []):
        yield fc


def _find_weight_fcurve(obj: Any) -> Optional[Any]:
    for fc in _iter_action_fcurves(obj):
        dp = getattr(fc, "data_path", "")
        if dp in ('["backlot_weight"]', "['backlot_weight']", "backlot_weight"):
            return fc
    return None


def _simplify_weight_curve(points: List[List[float]], eps: float = 1e-3) -> List[List[float]]:
    """Remove redundant interior points that lie linearly between neighbors."""
    if len(points) <= 2:
        return points
    out: List[List[float]] = [points[0]]
    for i in range(1, len(points) - 1):
        t0, w0 = out[-1]
        t1, w1 = points[i]
        t2, w2 = points[i + 1]
        if abs(t1 - t0) < 1e-5:
            out[-1] = [t1, w1]
            continue
        if abs(t2 - t0) > 1e-5:
            interp = w0 + (w2 - w0) * ((t1 - t0) / (t2 - t0))
            if abs(w1 - interp) <= eps:
                continue
        out.append([t1, w1])
    out.append(points[-1])
    return out


def _sample_ik_weight_curve(obj: Any, start_frame: int, end_frame: int, fps: int, duration_sec: float) -> List[List[float]]:
    """Sample an IKPIN_* object's `backlot_weight` F-Curve over [start_frame, end_frame]."""
    fc = _find_weight_fcurve(obj)
    if fc is None:
        w_const = _clamp(float(obj.get("backlot_weight", 1.0)), 0.0, 1.0)
        return [[0.0, w_const], [duration_sec, w_const]]

    sample_frames = {float(start_frame), float(end_frame)}
    key_frames: List[float] = []
    for kp in getattr(fc, "keyframe_points", []):
        fx = float(kp.co[0])
        if start_frame <= fx <= end_frame:
            sample_frames.add(fx)
            key_frames.append(fx)

    # Also evaluate intermediate frames when curve segments are non-linear (e.g. Bezier ease).
    ordered_keys = sorted(sample_frames)
    for a, b in zip(ordered_keys, ordered_keys[1:]):
        if b - a >= 4.0:
            mid = 0.5 * (a + b)
            wa = float(fc.evaluate(a))
            wb = float(fc.evaluate(b))
            wm = float(fc.evaluate(mid))
            if abs(wm - 0.5 * (wa + wb)) > 0.02:
                step = max(1.0, (b - a) / 6.0)
                cur = a + step
                while cur < b - 0.25:
                    sample_frames.add(cur)
                    cur += step

    raw_points: List[List[float]] = []
    for f in sorted(sample_frames):
        t_sec = _clamp((f - start_frame) / float(fps), 0.0, duration_sec)
        w = _clamp(float(fc.evaluate(f)), 0.0, 1.0)
        raw_points.append([round(t_sec, 4), round(w, 4)])

    # Ensure strictly non-decreasing timestamps and compact output
    cleaned = _simplify_weight_curve(raw_points)
    if len(cleaned) == 1:
        cleaned.append([round(duration_sec, 4), cleaned[0][1]])
    return cleaned


def _extract_root_motion_for_node(
    scene: Any,
    armatures_by_role: Dict[str, Any],
    node: NodeData,
    fps: int,
    root_bone_name: str = "SKEL_ROOT",
) -> Dict[str, RootMotionMetrics]:
    """Sample SKEL_ROOT world-space translation & yaw across [start_frame, end_frame]."""
    if not armatures_by_role or node.end_frame <= node.start_frame:
        return {}

    dt = 1.0 / float(fps)
    samples: Dict[str, List[Tuple[Tuple[float, float, float], float]]] = {
        slot: [] for slot in armatures_by_role
    }

    orig_frame = scene.frame_current
    try:
        for frame in range(node.start_frame, node.end_frame + 1):
            scene.frame_set(frame)
            depsgraph = bpy.context.evaluated_depsgraph_get() if bpy is not None and getattr(bpy, "context", None) else None
            if depsgraph is not None:
                depsgraph.update()
            for slot, arm_obj in armatures_by_role.items():
                arm_eval = arm_obj.evaluated_get(depsgraph) if depsgraph is not None else arm_obj
                pose_bones = getattr(arm_eval, "pose", None)
                pbone = pose_bones.bones.get(root_bone_name) if pose_bones is not None else None
                if pbone is not None:
                    mat = arm_eval.matrix_world @ pbone.matrix
                else:
                    mat = arm_eval.matrix_world
                pos = mat.to_translation()
                euler = mat.to_euler("XYZ")
                samples[slot].append(((float(pos.x), float(pos.y), float(pos.z)), float(euler.z)))
    finally:
        scene.frame_set(orig_frame)

    results: Dict[str, RootMotionMetrics] = {}
    for slot, pts in samples.items():
        if len(pts) < 2:
            results[slot] = RootMotionMetrics(bone=root_bone_name)
            continue
        p0, yaw0 = pts[0]
        p1, yaw1 = pts[-1]
        disp = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]]
        total_horiz = 0.0
        peak_speed = 0.0
        for (a, _), (b, _) in zip(pts, pts[1:]):
            step_horiz = math.hypot(b[0] - a[0], b[1] - a[1])
            total_horiz += step_horiz
            peak_speed = max(peak_speed, step_horiz / dt)
        avg_speed = total_horiz / max(node.duration_sec, 1e-6)
        yaw_delta = math.degrees(math.atan2(math.sin(yaw1 - yaw0), math.cos(yaw1 - yaw0)))
        results[slot] = RootMotionMetrics(
            bone=root_bone_name,
            displacement_m=disp,
            horizontal_distance_m=total_horiz,
            avg_speed_mps=avg_speed,
            peak_speed_mps=peak_speed,
            yaw_delta_deg=yaw_delta,
        )
    return results


def _collect_keyed_pose_bones(arm_obj: Any) -> Set[str]:
    """Return pose bone names that have at least one keyed transform F-Curve on `arm_obj`."""
    keyed: Set[str] = set()
    for fc in _iter_action_fcurves(arm_obj):
        kps = getattr(fc, "keyframe_points", None)
        if not kps or len(kps) == 0:
            continue
        dp = getattr(fc, "data_path", "")
        m = _POSE_BONE_FPATH_RE.match(dp)
        if not m:
            continue
        raw_name = m.group(1) if m.group(1) is not None else m.group(2)
        if raw_name is None:
            continue
        bone_name = raw_name.replace('\\"', '"').replace("\\'", "'").replace("\\\\", "\\")
        keyed.add(bone_name)
    return keyed


def _select_bclip_bones_for_armature(arm_obj: Any) -> List[Tuple[str, int]]:
    """Select canonical rage9_biped_v1 bones plus explicitly keyed non-canonical bones (capped at MAX_BCLIP_BONES)."""
    data_bones = arm_obj.data.bones
    pose_bones = getattr(getattr(arm_obj, "pose", None), "bones", None)
    include_physics = bool(arm_obj.get("backlot_export_physics_bones", False))
    keyed_bones = _collect_keyed_pose_bones(arm_obj)

    selected: List[Tuple[str, int]] = []
    used_ids: Set[int] = set()
    seen_names: Set[str] = set()

    # 1. Keep all present canonical rage9_biped_v1 bones with their exact u16 IDs.
    for bone_name in RAGE9_BIPED_V1_BONE_IDS:
        if bone_name in data_bones:
            bone_id = resolve_bclip_bone_id(bone_name, used_ids)
            selected.append((bone_name, bone_id))
            seen_names.add(bone_name)

    # 2. Include additional explicitly keyed pose bones (fingers, toes, face, props, etc.),
    #    skipping unkeyed bones and PH_/MH_/CLOTH_/HAIR_ physics bones unless explicitly opted in.
    extra_candidates: List[str] = []
    for dbone in data_bones:
        bname = dbone.name
        if bname in seen_names:
            continue
        pbone = pose_bones.get(bname) if pose_bones is not None else None
        explicit_opt_in = bool(
            (hasattr(dbone, "get") and dbone.get("backlot_export", False))
            or (pbone is not None and hasattr(pbone, "get") and pbone.get("backlot_export", False))
        )
        if _is_secondary_physics_bone(bname) and not (include_physics or explicit_opt_in):
            continue
        if bname in keyed_bones or explicit_opt_in:
            extra_candidates.append(bname)

    for bname in sorted(extra_candidates):
        if len(selected) >= MAX_BCLIP_BONES:
            break
        bone_id = resolve_bclip_bone_id(bname, used_ids)
        selected.append((bname, bone_id))
        seen_names.add(bname)

    return selected


def _extract_bclips_for_node(
    scene: Any,
    armatures_by_role: Dict[str, Any],
    node: NodeData,
    fps: int,
    root_bone_name: str = "SKEL_ROOT",
) -> Dict[str, BclipData]:
    """Sample local canonical + keyed extra bone transforms, SKEL_ROOT deltas, and markers into BclipData.

    Only root/pelvis bones (`SKEL_ROOT`, `SKEL_Pelvis`) emit local translation tracks; all rotational
    chain bones emit rotations only so height-delta retargeting preserves each RAGE ped's native
    rest bone lengths.
    """
    if not armatures_by_role:
        return {}

    frames = list(range(node.start_frame, max(node.start_frame, node.end_frame) + 1))
    frame_count = len(frames)
    duration_ms = max(1, int(round(node.duration_sec * 1000.0)))
    translation_bones = set(TRANSLATION_ENABLED_BONES)
    translation_bones.add(root_bone_name)

    selected_bones: Dict[str, List[Tuple[str, int]]] = {}
    trans_samples: Dict[str, Dict[str, List[Tuple[float, float, float]]]] = {}
    rot_samples: Dict[str, Dict[str, List[Tuple[float, float, float, float]]]] = {}
    root_world: Dict[str, List[Tuple[Tuple[float, float, float], float]]] = {}

    for slot, arm_obj in armatures_by_role.items():
        bones_with_ids = _select_bclip_bones_for_armature(arm_obj)
        selected_bones[slot] = bones_with_ids
        trans_samples[slot] = {b: [] for b, _ in bones_with_ids if b in translation_bones}
        rot_samples[slot] = {b: [] for b, _ in bones_with_ids}
        root_world[slot] = []

    orig_frame = scene.frame_current
    try:
        for frame in frames:
            scene.frame_set(frame)
            depsgraph = (
                bpy.context.evaluated_depsgraph_get()
                if bpy is not None and getattr(bpy, "context", None)
                else None
            )
            if depsgraph is not None:
                depsgraph.update()
            for slot, arm_obj in armatures_by_role.items():
                arm_eval = arm_obj.evaluated_get(depsgraph) if depsgraph is not None else arm_obj
                pose_bones = getattr(arm_eval, "pose", None)

                root_pbone = pose_bones.bones.get(root_bone_name) if pose_bones is not None else None
                root_mat = (arm_eval.matrix_world @ root_pbone.matrix) if root_pbone is not None else arm_eval.matrix_world
                rpos = root_mat.to_translation()
                reuler = root_mat.to_euler("XYZ")
                root_world[slot].append(((float(rpos.x), float(rpos.y), float(rpos.z)), float(reuler.z)))

                for bone_name, _bone_id in selected_bones[slot]:
                    pbone = pose_bones.bones.get(bone_name) if pose_bones is not None else None
                    wants_trans = bone_name in translation_bones
                    if pbone is not None:
                        local_mat = (
                            pbone.parent.matrix.inverted() @ pbone.matrix
                            if pbone.parent is not None
                            else pbone.matrix
                        )
                        rest_bone = getattr(pbone, "bone", None)
                        rest_mat = getattr(rest_bone, "matrix_local", None) if rest_bone is not None else None
                        parent_rest = (
                            getattr(getattr(pbone.parent, "bone", None), "matrix_local", None)
                            if pbone.parent is not None
                            else None
                        )
                        if rest_mat is not None:
                            rest_local_mat = (
                                parent_rest.inverted() @ rest_mat
                                if parent_rest is not None
                                else rest_mat
                            )
                            p_rest_q = (
                                parent_rest.to_quaternion().normalized()
                                if parent_rest is not None
                                else local_mat.to_quaternion().identity()
                            )
                            if wants_trans:
                                loc_delta_local = local_mat.to_translation() - rest_local_mat.to_translation()
                                loc_obj = p_rest_q @ loc_delta_local
                                trans_samples[slot][bone_name].append(
                                    (float(loc_obj.x), float(loc_obj.y), float(loc_obj.z))
                                )
                            # Export canonical armature-space rest-pose delta quaternion (`IDENTITY` at rest),
                            # matching `retarget_local_rotation`'s `CanonicalDelta` contract across RAGE 8 & 9.
                            delta_local_q = (
                                local_mat.to_quaternion().normalized()
                                @ rest_local_mat.to_quaternion().normalized().inverted()
                            ).normalized()
                            quat = (p_rest_q @ delta_local_q @ p_rest_q.inverted()).normalized()
                        else:
                            if wants_trans:
                                loc = local_mat.to_translation()
                                trans_samples[slot][bone_name].append((float(loc.x), float(loc.y), float(loc.z)))
                            quat = local_mat.to_quaternion().normalized()
                        rot_samples[slot][bone_name].append((float(quat.x), float(quat.y), float(quat.z), float(quat.w)))
                    else:
                        if wants_trans:
                            trans_samples[slot][bone_name].append((0.0, 0.0, 0.0))
                        rot_samples[slot][bone_name].append((0.0, 0.0, 0.0, 1.0))
    finally:
        scene.frame_set(orig_frame)

    clips: Dict[str, BclipData] = {}
    for slot in armatures_by_role:
        tracks = [
            BclipBoneTrack(
                bone_id=bone_id,
                translations=trans_samples[slot].get(bone_name),
                rotations=rot_samples[slot][bone_name],
            )
            for bone_name, bone_id in selected_bones[slot]
        ]

        pts = root_world[slot]
        root_deltas: List[Tuple[float, float, float, float]] = [(0.0, 0.0, 0.0, 0.0)]
        for (p0, y0), (p1, y1) in zip(pts, pts[1:]):
            dyaw = math.degrees(math.atan2(math.sin(y1 - y0), math.cos(y1 - y0)))
            root_deltas.append((p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2], dyaw))

        clips[slot] = BclipData(
            clip_name=f"{node.id}_{slot}",
            fps=fps,
            frame_count=frame_count,
            duration_ms=duration_ms,
            looping=node.looping,
            additive=False,
            tracks=tracks,
            root_motion=root_deltas,
            markers=_collect_bclip_markers(node, slot),
        )
    return clips


def _extract_windows_from_markers(markers: List[Any], nodes: List[NodeData], fps: int) -> None:
    """Pair `win:<kind>:<role>:start[:input_action]` and `win:<kind>:<role>:end` markers into nodes."""
    # Map (kind, role) -> (start_frame, input_action)
    open_windows: Dict[Tuple[str, str], Tuple[int, Optional[str]]] = {}

    for m in markers:
        if not m.name.startswith("win:"):
            continue
        parts = m.name.split(":")
        if len(parts) < 4:
            continue
        kind, role, phase = parts[1].strip(), parts[2].strip(), parts[3].strip().lower()
        if kind not in VALID_WINDOWS:
            continue
        input_action = parts[4].strip() if len(parts) >= 5 and parts[4].strip() else None

        key = (kind, role)
        if phase == "start":
            open_windows[key] = (m.frame, input_action)
        elif phase == "end" and key in open_windows:
            start_frame, start_action = open_windows.pop(key)
            end_frame = m.frame
            if end_frame <= start_frame:
                continue
            for node in nodes:
                if node.start_frame <= start_frame < node.end_frame:
                    clamped_end = min(end_frame, node.end_frame)
                    start_sec = _clamp((start_frame - node.start_frame) / float(fps), 0.0, node.duration_sec)
                    end_sec = _clamp((clamped_end - node.start_frame) / float(fps), 0.0, node.duration_sec)
                    if end_sec > start_sec:
                        node.windows.append(
                            WindowData(
                                kind=kind,
                                role=role,
                                start_sec=round(start_sec, 4),
                                end_sec=round(end_sec, 4),
                                input_action=start_action or input_action,
                            )
                        )
                    break


def _canonical_root_rotation(arm_eval: Any, root_bone_name: str = "SKEL_ROOT") -> Any:
    """Return the target armature's canonical (z_up_rh, -Y forward) root-aligned rotation quaternion."""
    pose_bones = getattr(arm_eval, "pose", None)
    root_pbone = pose_bones.bones.get(root_bone_name) if pose_bones is not None else None
    root_rest_mat = (
        getattr(getattr(root_pbone, "bone", None), "matrix_local", None)
        if root_pbone is not None
        else None
    )
    if root_pbone is not None and root_rest_mat is not None:
        canonical_world_mat = arm_eval.matrix_world @ (root_pbone.matrix @ root_rest_mat.inverted())
    else:
        canonical_world_mat = arm_eval.matrix_world
    return canonical_world_mat.to_quaternion().normalized()


def _compute_ik_pin_offset_local(
    scene: Any,
    pin_obj: Any,
    dst_arm: Optional[Any],
    dst_bone: str,
    sample_frame: int,
    root_bone_name: str = "SKEL_ROOT",
) -> List[float]:
    """Compute IK pin offset in target armature's canonical character-root-aligned frame relative to `dst_bone`."""
    if dst_arm is None:
        return [float(pin_obj.location.x), float(pin_obj.location.y), float(pin_obj.location.z)]

    orig_frame = scene.frame_current
    try:
        scene.frame_set(sample_frame)
        depsgraph = (
            bpy.context.evaluated_depsgraph_get()
            if bpy is not None and getattr(bpy, "context", None)
            else None
        )
        if depsgraph is not None:
            depsgraph.update()

        pin_eval = pin_obj.evaluated_get(depsgraph) if depsgraph is not None else pin_obj
        arm_eval = dst_arm.evaluated_get(depsgraph) if depsgraph is not None else dst_arm

        pin_world_pos = pin_eval.matrix_world.to_translation()
        pose_bones = getattr(arm_eval, "pose", None)
        dst_pbone = pose_bones.bones.get(dst_bone) if pose_bones is not None else None
        if dst_pbone is not None:
            bone_world_pos = (arm_eval.matrix_world @ dst_pbone.matrix).to_translation()
        else:
            bone_world_pos = arm_eval.matrix_world.to_translation()

        canonical_rot = _canonical_root_rotation(arm_eval, root_bone_name=root_bone_name)
        delta_world = pin_world_pos - bone_world_pos
        offset_local = canonical_rot.inverted() @ delta_world
        return [float(offset_local.x), float(offset_local.y), float(offset_local.z)]
    finally:
        scene.frame_set(orig_frame)


def _compute_socket_transform_local(
    scene: Any,
    sock_obj: Any,
    parent_arm: Optional[Any],
    parent_bone: str,
    sample_frame: int,
    root_bone_name: str = "SKEL_ROOT",
) -> Tuple[Tuple[float, float, float], Tuple[float, float, float]]:
    """Compute a `SOCKET_*` Empty's `(offset_local, rotation_deg)` in the armature's canonical
    character-root-aligned frame relative to `parent_bone`.
    """
    if parent_arm is None:
        loc = sock_obj.location
        rot_e = getattr(sock_obj, "rotation_euler", None)
        rot_deg = (
            (math.degrees(float(rot_e.x)), math.degrees(float(rot_e.y)), math.degrees(float(rot_e.z)))
            if rot_e is not None
            else (0.0, 0.0, 0.0)
        )
        return ((float(loc.x), float(loc.y), float(loc.z)), rot_deg)

    orig_frame = scene.frame_current
    try:
        scene.frame_set(sample_frame)
        depsgraph = (
            bpy.context.evaluated_depsgraph_get()
            if bpy is not None and getattr(bpy, "context", None)
            else None
        )
        if depsgraph is not None:
            depsgraph.update()

        sock_eval = sock_obj.evaluated_get(depsgraph) if depsgraph is not None else sock_obj
        arm_eval = parent_arm.evaluated_get(depsgraph) if depsgraph is not None else parent_arm

        sock_world_pos = sock_eval.matrix_world.to_translation()
        pose_bones = getattr(arm_eval, "pose", None)
        parent_pbone = pose_bones.bones.get(parent_bone) if pose_bones is not None else None
        if parent_pbone is not None:
            bone_world_pos = (arm_eval.matrix_world @ parent_pbone.matrix).to_translation()
        else:
            bone_world_pos = arm_eval.matrix_world.to_translation()

        canonical_rot = _canonical_root_rotation(arm_eval, root_bone_name=root_bone_name)
        delta_world = sock_world_pos - bone_world_pos
        offset_local = canonical_rot.inverted() @ delta_world

        sock_world_rot = sock_eval.matrix_world.to_quaternion().normalized()
        local_rot = canonical_rot.inverted() @ sock_world_rot
        euler = local_rot.to_euler("XYZ")
        rot_deg = (
            math.degrees(float(euler.x)),
            math.degrees(float(euler.y)),
            math.degrees(float(euler.z)),
        )
        return (
            (float(offset_local.x), float(offset_local.y), float(offset_local.z)),
            rot_deg,
        )
    finally:
        scene.frame_set(orig_frame)


def _sample_contact_anchor_bones_for_node(
    scene: Any,
    armatures_by_role: Dict[str, Any],
    node: NodeData,
) -> Dict[str, Dict[str, List[Tuple[float, float, float]]]]:
    """Sample world-space positions of non-limb contact-anchor candidate bones across a node."""
    samples: Dict[str, Dict[str, List[Tuple[float, float, float]]]] = {
        slot: {} for slot in armatures_by_role
    }
    if len(armatures_by_role) < 2:
        return samples

    frames = list(range(node.start_frame, max(node.start_frame, node.end_frame) + 1))
    orig_frame = scene.frame_current
    try:
        for frame in frames:
            scene.frame_set(frame)
            depsgraph = (
                bpy.context.evaluated_depsgraph_get()
                if bpy is not None and getattr(bpy, "context", None)
                else None
            )
            if depsgraph is not None:
                depsgraph.update()
            for slot, arm_obj in armatures_by_role.items():
                arm_eval = arm_obj.evaluated_get(depsgraph) if depsgraph is not None else arm_obj
                pose_bones = getattr(arm_eval, "pose", None)
                if pose_bones is None:
                    continue
                for bone_name in CONTACT_ANCHOR_CANDIDATE_BONES:
                    pbone = pose_bones.bones.get(bone_name)
                    if pbone is None:
                        continue
                    pos = (arm_eval.matrix_world @ pbone.matrix).to_translation()
                    samples[slot].setdefault(bone_name, []).append(
                        (float(pos.x), float(pos.y), float(pos.z))
                    )
    finally:
        scene.frame_set(orig_frame)
    return samples


def extract_from_blender_scene(scene: Any) -> SceneExportData:
    """Extract Backlot roles, sockets, timeline markers, IKPIN_* curves, and SKEL_ROOT motion from Blender."""
    fps = int(scene.render.fps)
    unit_scale = float(scene.unit_settings.scale_length)

    roles: List[RoleData] = []
    armatures_by_role: Dict[str, Any] = {}
    for obj in scene.objects:
        if obj.type == "ARMATURE" and "backlot_role" in obj:
            slot = str(obj["backlot_role"])
            roles.append(
                RoleData(
                    slot=slot,
                    anim_dict=str(obj.get("backlot_anim_dict", f"custom@{scene.name.lower()}")),
                    bone_mask=str(obj.get("backlot_bone_mask", "full_body_locomotion")),
                    allow_pelvis_compensation=bool(obj.get("backlot_allow_pelvis_comp", True)),
                    max_knee_flex_deg=float(obj.get("backlot_max_knee_flex_deg", 48.0)),
                    bones=[b.name for b in obj.data.bones],
                )
            )
            armatures_by_role[slot] = obj

    # Parse `node:<id>:<posture_in>-><posture_out>[:loop]` timeline markers.
    markers = sorted(scene.timeline_markers, key=lambda m: m.frame)
    node_markers = [m for m in markers if m.name.startswith("node:")]
    nodes: List[NodeData] = []
    if not node_markers:
        dur = max(1, scene.frame_end - scene.frame_start) / float(fps)
        nodes.append(
            NodeData(
                id="main_loop",
                start_frame=scene.frame_start,
                end_frame=scene.frame_end,
                duration_sec=dur,
                looping=True,
            )
        )
    else:
        for idx, m in enumerate(node_markers):
            parts = m.name.split(":")
            nid = parts[1]
            p_in, p_out = "standing", "standing"
            if len(parts) >= 3 and "->" in parts[2]:
                p_in, p_out = [p.strip() for p in parts[2].split("->", 1)]
            looping = any(p == "loop" for p in parts[3:])
            end_f = node_markers[idx + 1].frame if idx + 1 < len(node_markers) else scene.frame_end
            dur = max(1, end_f - m.frame) / float(fps)
            nodes.append(
                NodeData(
                    id=nid,
                    start_frame=m.frame,
                    end_frame=end_f,
                    duration_sec=dur,
                    looping=looping,
                    posture_in=p_in,
                    posture_out=p_out,
                )
            )

    # Parse `win:<hit|parry|branch_input>:<role>:<start|end>[:input_action]` markers.
    _extract_windows_from_markers(markers, nodes, fps)

    # Parse `kf:<kind>:<role>:<k=v,...>` and `kf:garment_state:<role>:<slot>:<state>` markers into matching nodes.
    for m in markers:
        if m.name.startswith("kf:"):
            for node in nodes:
                if node.start_frame <= m.frame <= node.end_frame:
                    parsed_kf = parse_keyframe_marker(
                        m.name,
                        time_sec=(m.frame - node.start_frame) / float(fps),
                    )
                    if parsed_kf is not None:
                        node.keyframes.append(parsed_kf)
                    break

    # Parse `anchor:<kind>:...` markers (presets and `bone_to_bone`) into matching nodes.
    for m in markers:
        if m.name.startswith("anchor:"):
            parsed_anchor = parse_contact_anchor_marker(m.name)
            if parsed_anchor is not None:
                for node in nodes:
                    if node.start_frame <= m.frame <= node.end_frame:
                        node.contact_anchor = parsed_anchor
                        break

    # Optional scene/armature custom property fallback for `contact_anchor`.
    fallback_anchor: Optional[ContactAnchorData] = None
    scene_anchor_raw = scene.get("backlot_contact_anchor", None)
    if scene_anchor_raw is not None:
        fallback_anchor = parse_contact_anchor_marker(str(scene_anchor_raw))
    if fallback_anchor is None:
        for slot, arm_obj in armatures_by_role.items():
            arm_anchor_raw = arm_obj.get("backlot_contact_anchor", None)
            if arm_anchor_raw is not None:
                fallback_anchor = parse_contact_anchor_marker(str(arm_anchor_raw), default_source_role=slot)
                if fallback_anchor is not None:
                    break
    if fallback_anchor is not None:
        for node in nodes:
            if node.contact_anchor is None:
                node.contact_anchor = ContactAnchorData(
                    source_role=fallback_anchor.source_role,
                    target_role=fallback_anchor.target_role,
                    kind=fallback_anchor.kind,
                    offset_local=list(fallback_anchor.offset_local),
                    source_bone=fallback_anchor.source_bone,
                    target_bone=fallback_anchor.target_bone,
                )

    # Optional auto-detection of close torso/head/pelvis contact anchors when enabled on the scene.
    if bool(scene.get("backlot_auto_contact_anchor", False)) and len(armatures_by_role) >= 2:
        auto_threshold = float(scene.get("backlot_auto_contact_anchor_threshold_m", 0.22))
        for node in nodes:
            if node.contact_anchor is not None:
                continue
            bone_samples = _sample_contact_anchor_bones_for_node(scene, armatures_by_role, node)
            suggested = detect_closest_contact_anchor_bones(bone_samples, threshold_m=auto_threshold)
            if suggested is not None:
                node.contact_anchor = suggested

    # Extract named mesh sockets from `SOCKET_*` Empties parented to an armature bone
    # or tagged with a `backlot_parent_bone` custom property.
    sockets: List[SocketData] = []
    seen_sockets: Set[str] = set()
    socket_sample_frame = nodes[0].start_frame if nodes else int(scene.frame_current)
    for obj in scene.objects:
        if obj.type != "EMPTY":
            continue
        sock_name = parse_socket_empty_name(obj.name)
        if sock_name is None or sock_name in seen_sockets:
            continue

        parent_bone = ""
        if getattr(obj, "parent_type", None) == "BONE" and getattr(obj, "parent_bone", ""):
            parent_bone = str(obj.parent_bone).strip()
        if not parent_bone:
            parent_bone = str(obj.get("backlot_parent_bone", "")).strip()
        if not parent_bone:
            continue

        parent_arm = None
        if getattr(obj, "parent", None) is not None and getattr(obj.parent, "type", None) == "ARMATURE":
            parent_arm = obj.parent
        else:
            role_hint = str(obj.get("backlot_target_role", "")).strip()
            if role_hint and role_hint in armatures_by_role:
                parent_arm = armatures_by_role[role_hint]
            else:
                for arm_obj in armatures_by_role.values():
                    if parent_bone in arm_obj.data.bones:
                        parent_arm = arm_obj
                        break

        off_local, rot_deg = _compute_socket_transform_local(
            scene, obj, parent_arm, parent_bone, socket_sample_frame
        )
        raw_proxy = str(obj.get("backlot_proxy_part", "")).strip().lower()
        proxy_part = raw_proxy if (raw_proxy and raw_proxy != "auto" and raw_proxy in VALID_PROXY_PARTS) else None

        raw_kind = str(obj.get("backlot_socket_kind", "point")).strip().lower() or "point"
        sock_kind = raw_kind if raw_kind in VALID_SOCKET_KINDS else "point"

        def _sock_prop(prop_name: str) -> Any:
            val = obj.get(prop_name, None)
            if val is None:
                val = obj.get(f"backlot_{prop_name}", None)
            return val

        def _opt_float(prop_name: str) -> Optional[float]:
            val = _sock_prop(prop_name)
            if val is None or val == "":
                return None
            return float(val)

        def _opt_str_list(prop_name: str) -> Optional[List[str]]:
            val = _sock_prop(prop_name)
            if val is None:
                return None
            if isinstance(val, str):
                items = [s.strip() for s in val.split(",") if s.strip()]
                return items or None
            try:
                items = [str(s).strip() for s in val if str(s).strip()]
                return items or None
            except TypeError:
                return None

        def _opt_float_list(prop_name: str) -> Optional[List[float]]:
            val = _sock_prop(prop_name)
            if val is None:
                return None
            if isinstance(val, str):
                items = [float(s.strip()) for s in val.split(",") if s.strip()]
                return items or None
            try:
                items = [float(v) for v in val]
                return items or None
            except TypeError:
                return None

        raw_bend = _sock_prop("curve_bend_deg")
        curve_bend: Optional[Tuple[float, float]] = None
        if raw_bend is not None and raw_bend != "":
            if isinstance(raw_bend, (int, float)):
                curve_bend = (float(raw_bend), 0.0)
            else:
                bend_vals = _opt_float_list("curve_bend_deg")
                if bend_vals:
                    curve_bend = (
                        bend_vals[0],
                        bend_vals[1] if len(bend_vals) > 1 else 0.0,
                    )

        raw_patch = _opt_float_list("patch_radii_m")
        patch_radii: Optional[Tuple[float, float, float]] = None
        if raw_patch is not None and len(raw_patch) >= 2:
            r2 = raw_patch[2] if len(raw_patch) >= 3 else min(raw_patch[0], raw_patch[1])
            patch_radii = (raw_patch[0], raw_patch[1], r2)
        raw_sdf = _sock_prop("sdf_path")
        sdf_path = str(raw_sdf).strip() if raw_sdf is not None and str(raw_sdf).strip() else None

        sockets.append(
            SocketData(
                name=sock_name,
                parent_bone=parent_bone,
                offset_local=off_local,
                rotation_deg=rot_deg,
                proxy_part=proxy_part,
                kind=sock_kind,
                entry_radius_m=_opt_float("entry_radius_m"),
                min_depth_m=_opt_float("min_depth_m"),
                max_depth_m=_opt_float("max_depth_m"),
                curve_bend_deg=curve_bend,
                chain_bones=_opt_str_list("chain_bones"),
                segment_radii_m=_opt_float_list("segment_radii_m"),
                max_bend_per_joint_deg=_opt_float("max_bend_per_joint_deg"),
                patch_radii_m=patch_radii,
                compliance=_opt_float("compliance"),
                max_squish_mm=_opt_float("max_squish_mm"),
                sdf_path=sdf_path,
            )
        )
        seen_sockets.add(sock_name)

    # Extract `IKPIN_<src>_<limb>_to_<dst>_<bone>` empties with animated `backlot_weight` curves.
    for obj in scene.objects:
        if obj.type != "EMPTY":
            continue
        match = _IK_PIN_NAME_RE.match(obj.name)
        if not match:
            continue
        src_role, limb, dst_role, dst_bone = match.groups()
        dst_arm = armatures_by_role.get(dst_role)
        for node in nodes:
            curve = _sample_ik_weight_curve(obj, node.start_frame, node.end_frame, fps, node.duration_sec)
            max_w = max((w for _, w in curve), default=0.0)
            if max_w <= 1e-4:
                continue
            best_t, _ = max(curve, key=lambda pt: pt[1])
            sample_frame = max(
                node.start_frame,
                min(node.end_frame, int(round(node.start_frame + best_t * fps))),
            )
            off = _compute_ik_pin_offset_local(scene, obj, dst_arm, dst_bone, sample_frame)
            node.ik_pins.append(
                IkPinData(
                    source_role=src_role,
                    limb=limb,
                    target_role=dst_role,
                    target_bone=dst_bone,
                    offset_local=off,
                    weight_curve=curve,
                )
            )

    # Extract SKEL_ROOT root-motion velocity telemetry and binary .bclip tracks per node.
    for node in nodes:
        node.root_motion = _extract_root_motion_for_node(scene, armatures_by_role, node, fps)
        node.bclips = _extract_bclips_for_node(scene, armatures_by_role, node, fps)

    capture_raw = scene.get("backlot_capture_radius_m", None)
    capture_radius = float(capture_raw) if capture_raw is not None else None

    return SceneExportData(
        pack_id=str(scene.get("backlot_pack_id", "custom.blender-pack")),
        pack_name=str(scene.get("backlot_pack_name", scene.name)),
        pack_version=str(scene.get("backlot_pack_version", "0.1.0")),
        scene_id=re.sub(r"[^a-z0-9_]+", "_", scene.name.lower()).strip("_") or "blender_scene",
        display_name=scene.name,
        fps=fps,
        unit_scale=unit_scale,
        roles=roles,
        nodes=nodes,
        sockets=sockets,
        capture_radius_m=capture_radius,
        move_speed=str(scene.get("backlot_move_speed", "walk")),
        max_slope_deg=float(scene.get("backlot_max_slope_deg", 15.0)),
        visibility_tags=_parse_csv_list(scene.get("backlot_visibility_tags"), []),
        allowed_anchors=_parse_csv_list(scene.get("backlot_allowed_anchors"), ["open_ground"]),
    )


def _probe_studio_running(port: int, timeout_sec: float = 0.3) -> bool:
    """Probe `http://127.0.0.1:<port>/api/pack` to check if Backlot Studio is already serving."""
    url = f"http://127.0.0.1:{port}/api/pack"
    req = urllib.request.Request(url, method="GET")
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with opener.open(req, timeout=timeout_sec) as resp:
            return 200 <= getattr(resp, "status", 200) < 300
    except (urllib.error.URLError, TimeoutError, OSError):
        return False


def _stop_studio_process() -> bool:
    global _STUDIO_PROC
    if _STUDIO_PROC is not None and _STUDIO_PROC.poll() is None:
        _STUDIO_PROC.terminate()
        try:
            _STUDIO_PROC.wait(timeout=2.0)
        except subprocess.TimeoutExpired:
            _STUDIO_PROC.kill()
        _STUDIO_PROC = None
        return True
    _STUDIO_PROC = None
    return False


if HAS_BPY:
    from mathutils import Matrix, Vector  # type: ignore

    _ROLE_ENUM_CACHE: List[Tuple[str, str, str]] = []

    _POSTURE_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("standing", "Standing", "Upright standing posture"),
        ("kneeling", "Kneeling", "Kneeling posture"),
        ("seated", "Seated", "Seated posture"),
        ("prone", "Prone", "Prone / ground posture"),
        ("wall", "Wall", "Wall-braced or pinned posture"),
        ("elevated", "Elevated", "Elevated surface posture"),
    )

    _LIMB_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("left_hand", "Left Hand", "Pin source actor's left hand"),
        ("right_hand", "Right Hand", "Pin source actor's right hand"),
        ("left_foot", "Left Foot", "Pin source actor's left foot"),
        ("right_foot", "Right Foot", "Pin source actor's right foot"),
    )

    _WINDOW_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("hit", "Hit", "Active strike / contact hit window"),
        ("parry", "Parry", "Defensive parry / counter window"),
        ("branch_input", "Branch Input", "Interactive branch input window"),
    )

    _KEYFRAME_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("audio_cue", "Audio Cue", "Trigger sound cue (e.g. cue=impact_heavy,volume=0.9)"),
        ("variation_swap", "Variation Swap", "Swap actor clothing / component variation"),
        ("prop_attach", "Prop Attach", "Attach or detach prop on a role"),
        ("euphoria_pulse", "Euphoria Pulse", "Trigger NM/Euphoria physics impulse"),
        ("garment_state", "Garment State", "Set actor garment slot state (worn, open, displaced, removed)"),
    )

    _GARMENT_SLOT_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("hat", "Hat", "Headwear / hat garment slot"),
        ("eyewear", "Eyewear", "Glasses / goggles eyewear slot"),
        ("mask", "Mask", "Face mask / balaclava slot"),
        ("outerwear", "Outerwear", "Jacket / coat outerwear slot"),
        ("top", "Top", "Shirt / primary top slot"),
        ("under_top", "Under Top", "Undershirt / bra under-top slot"),
        ("bottom", "Bottom", "Pants / skirt bottom slot"),
        ("under_bottom", "Under Bottom", "Underwear under-bottom slot"),
        ("footwear", "Footwear", "Shoes / boots footwear slot"),
        ("gloves", "Gloves", "Gloves / handwear slot"),
        ("accessory", "Accessory", "Belt / watch / bag accessory slot"),
    )

    _GARMENT_STATE_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("worn", "Worn", "Garment is worn normally"),
        ("open", "Open", "Garment is unbuttoned / unzipped / open"),
        ("displaced", "Displaced", "Garment is pulled aside / displaced"),
        ("removed", "Removed", "Garment is removed"),
    )

    _BONE_MASK_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("full_body_locomotion", "Full Body Locomotion", "Override full skeleton from SKEL_ROOT"),
        ("upper_body_additive", "Upper Body Additive", "Additive upper spine and arms"),
    )

    _CANONICAL_BONE_ITEMS: Tuple[Tuple[str, str, str], ...] = tuple(
        (bone_name, bone_name, f"Canonical rage9_biped_v1 bone (ID {bone_id})")
        for bone_name, bone_id in RAGE9_BIPED_V1_BONE_IDS.items()
    )

    _PROXY_PART_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("auto", "Auto (None)", "Do not force a contact proxy part override"),
        ("head", "Head", "Head contact proxy capsule"),
        ("chest", "Chest", "Upper torso / chest contact proxy capsule"),
        ("belly", "Belly", "Mid-torso / belly contact proxy capsule"),
        ("pelvis", "Pelvis", "Pelvis / hip contact proxy capsule"),
        ("l_upper_arm", "Left Upper Arm", "Left upper arm contact proxy"),
        ("l_forearm", "Left Forearm", "Left forearm contact proxy"),
        ("l_hand", "Left Hand", "Left hand contact proxy"),
        ("r_upper_arm", "Right Upper Arm", "Right upper arm contact proxy"),
        ("r_forearm", "Right Forearm", "Right forearm contact proxy"),
        ("r_hand", "Right Hand", "Right hand contact proxy"),
        ("l_thigh", "Left Thigh", "Left thigh contact proxy"),
        ("l_calf", "Left Calf", "Left calf contact proxy"),
        ("l_foot", "Left Foot", "Left foot contact proxy"),
        ("r_thigh", "Right Thigh", "Right thigh contact proxy"),
        ("r_calf", "Right Calf", "Right calf contact proxy"),
        ("r_foot", "Right Foot", "Right foot contact proxy"),
    )

    _CONTACT_ANCHOR_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("bone_to_bone", "Bone / Socket to Bone / Socket", "Generic alignment between any two bones or named sockets"),
        ("corridor_align", "Corridor Align", "Align a source bone or socket into a target corridor socket"),
        ("chest_to_chest", "Chest to Chest", "Align source chest to target chest"),
        ("pelvis_to_pelvis", "Pelvis to Pelvis", "Align source pelvis to target pelvis"),
        ("pelvis_to_thigh", "Pelvis to Thigh", "Align source pelvis to target thigh"),
    )

    _SOCKET_KIND_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("point", "Point", "Standard point socket (default)"),
        ("corridor", "Corridor", "Tubular corridor socket with entry radius, depth range, and curve bend"),
        ("chain", "Chain", "Multi-bone chain socket with segment radii and joint bend limit"),
        ("surface_patch", "Surface Patch", "Deformable surface patch socket with radii, compliance, and squish"),
    )

    def _collect_scene_roles(scene: Any) -> List[str]:
        roles: List[str] = []
        seen: Set[str] = set()
        if scene is None:
            return roles
        for obj in getattr(scene, "objects", []):
            if getattr(obj, "type", None) == "ARMATURE" and "backlot_role" in obj:
                slot = str(obj["backlot_role"]).strip()
                if slot and slot not in seen:
                    roles.append(slot)
                    seen.add(slot)
        return roles

    def _role_enum_items(_self: Any, context: Any) -> List[Tuple[str, str, str]]:
        global _ROLE_ENUM_CACHE
        scene = getattr(context, "scene", None) if context is not None else None
        roles = _collect_scene_roles(scene)
        if not roles:
            roles = ["initiator", "target"]
        _ROLE_ENUM_CACHE = [(r, r, f"Backlot role '{r}'") for r in roles]
        return _ROLE_ENUM_CACHE

    def _get_addon_prefs(context: Any) -> Any:
        addons = getattr(getattr(context, "preferences", None), "addons", None)
        if addons is None:
            return None
        addon = addons.get(__name__)
        return getattr(addon, "preferences", None) if addon is not None else None

    def _resolve_export_dir(context: Any, explicit_dir: str = "", default_leaf: str = "backlot-export") -> Path:
        if explicit_dir and explicit_dir.strip():
            return Path(bpy.path.abspath(explicit_dir.strip()))
        scene = getattr(context, "scene", None)
        scene_dir = str(getattr(scene, "backlot_export_dir", "") or "").strip() if scene is not None else ""
        if scene_dir:
            return Path(bpy.path.abspath(scene_dir))
        if _LAST_EXPORT_DIR:
            return Path(_LAST_EXPORT_DIR)
        return Path(tempfile.gettempdir()) / default_leaf

    def _sync_export_dir(context: Any, out_dir: Path) -> None:
        global _LAST_EXPORT_DIR
        _LAST_EXPORT_DIR = str(out_dir)
        scene = getattr(context, "scene", None)
        if scene is not None and hasattr(scene, "backlot_export_dir"):
            scene.backlot_export_dir = str(out_dir)

    def _find_active_armature(context: Any) -> Optional[Any]:
        active = getattr(context, "active_object", None)
        if active is not None and getattr(active, "type", None) == "ARMATURE":
            return active
        for obj in getattr(context, "selected_objects", []) or []:
            if getattr(obj, "type", None) == "ARMATURE":
                return obj
        return None

    def _format_nudge_entry(idx: int, entry: Dict[str, Any]) -> str:
        return (
            f"#{idx} scene=0x{entry['scene_hash']:x} "
            f"d=({entry['dx_m'] * 1000.0:+.1f}, {entry['dy_m'] * 1000.0:+.1f}, {entry['dz_m'] * 1000.0:+.1f})mm "
            f"yaw={entry['yaw_deg']:+.1f}deg"
        )

    class BacklotAddonPreferences(bpy.types.AddonPreferences):
        bl_idname = __name__

        backlot_cli_path: bpy.props.StringProperty(  # type: ignore
            name="backlot-cli Binary",
            description="Optional explicit path to backlot-cli (auto-detected from PATH or repo target/ when blank)",
            subtype="FILE_PATH",
            default="",
        )
        studio_port: bpy.props.IntProperty(  # type: ignore
            name="Studio Port",
            description="Local port for Backlot Live Studio preview server",
            default=7878,
            min=1024,
            max=65535,
        )

        def draw(self, _context: Any) -> None:
            layout = self.layout
            layout.prop(self, "backlot_cli_path")
            layout.prop(self, "studio_port")
            detected = discover_backlot_cli(self.backlot_cli_path or None)
            layout.label(text=f"Resolved CLI: {detected or 'Not found'}", icon="CHECKMARK" if detected else "ERROR")

    class BACKLOT_OT_setup_role(bpy.types.Operator):
        bl_idname = "backlot.setup_role"
        bl_label = "Setup Actor Role"
        bl_description = "Tag the active armature with Backlot role and retargeting metadata"
        bl_options = {"REGISTER", "UNDO"}

        role: bpy.props.StringProperty(  # type: ignore
            name="Role Slot",
            description="Role identifier (e.g. initiator, target)",
            default="initiator",
        )
        anim_dict: bpy.props.StringProperty(  # type: ignore
            name="Anim Dict",
            description="Target RAGE anim dictionary name (auto-generated when blank)",
            default="",
        )
        bone_mask: bpy.props.EnumProperty(  # type: ignore
            name="Bone Mask",
            description="Exported bone mask profile",
            items=_BONE_MASK_ITEMS,
            default="full_body_locomotion",
        )
        allow_pelvis_comp: bpy.props.BoolProperty(  # type: ignore
            name="Allow Pelvis Compensation",
            description="Allow automatic height-delta pelvis drop during IK retargeting",
            default=True,
        )
        max_knee_flex_deg: bpy.props.FloatProperty(  # type: ignore
            name="Max Knee Flex (deg)",
            description="Maximum knee flex angle allowed during pelvis height compensation",
            default=48.0,
            min=0.0,
            max=120.0,
        )

        def invoke(self, context: Any, _event: Any) -> set:
            arm_obj = _find_active_armature(context)
            if arm_obj is None:
                self.report({"ERROR"}, "Select an Armature object first to assign a Backlot role")
                return {"CANCELLED"}

            existing_roles = set(_collect_scene_roles(context.scene))
            if "backlot_role" in arm_obj:
                self.role = str(arm_obj["backlot_role"])
            else:
                self.role = "target" if "initiator" in existing_roles else "initiator"

            default_dict = f"custom@{re.sub(r'[^a-z0-9_]+', '_', context.scene.name.lower()).strip('_') or 'scene'}"
            self.anim_dict = str(arm_obj.get("backlot_anim_dict", default_dict))
            existing_mask = str(arm_obj.get("backlot_bone_mask", "full_body_locomotion"))
            if existing_mask in {"full_body_locomotion", "upper_body_additive"}:
                self.bone_mask = existing_mask
            self.allow_pelvis_comp = bool(arm_obj.get("backlot_allow_pelvis_comp", True))
            self.max_knee_flex_deg = float(arm_obj.get("backlot_max_knee_flex_deg", 48.0))
            return context.window_manager.invoke_props_dialog(self)

        def execute(self, context: Any) -> set:
            arm_obj = _find_active_armature(context)
            if arm_obj is None:
                self.report({"ERROR"}, "No active or selected Armature object")
                return {"CANCELLED"}
            try:
                role_slot = _sanitize_role_slot(self.role)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}

            scene_slug = re.sub(r"[^a-z0-9_]+", "_", context.scene.name.lower()).strip("_") or "scene"
            anim_dict = self.anim_dict.strip() or f"custom@{scene_slug}"
            arm_obj["backlot_role"] = role_slot
            arm_obj["backlot_anim_dict"] = anim_dict
            arm_obj["backlot_bone_mask"] = self.bone_mask
            arm_obj["backlot_allow_pelvis_comp"] = bool(self.allow_pelvis_comp)
            arm_obj["backlot_max_knee_flex_deg"] = float(self.max_knee_flex_deg)

            bone_names = {b.name for b in arm_obj.data.bones}
            missing = [b for b in REQUIRED_BIPED_BONES if b not in bone_names]
            if missing:
                self.report(
                    {"WARNING"},
                    f"Tagged '{arm_obj.name}' as role '{role_slot}' (missing {len(missing)} canonical bones: {', '.join(missing[:4])})",
                )
            else:
                self.report(
                    {"INFO"},
                    f"Tagged '{arm_obj.name}' as role '{role_slot}' (dict={anim_dict}, mask={self.bone_mask})",
                )
            return {"FINISHED"}

    class BACKLOT_OT_add_contact_pin(bpy.types.Operator):
        bl_idname = "backlot.add_contact_pin"
        bl_label = "Add Contact Pin"
        bl_description = "Create an IKPIN_* contact Empty at the target bone with a keyed backlot_weight curve"
        bl_options = {"REGISTER", "UNDO"}

        source_role: bpy.props.EnumProperty(  # type: ignore
            name="Source Role",
            description="Actor role whose limb is pinned",
            items=_role_enum_items,
        )
        limb: bpy.props.EnumProperty(  # type: ignore
            name="Limb",
            description="Source actor limb to pin",
            items=_LIMB_ITEMS,
            default="right_hand",
        )
        target_role: bpy.props.EnumProperty(  # type: ignore
            name="Target Role",
            description="Actor role receiving the contact pin",
            items=_role_enum_items,
        )
        target_bone: bpy.props.EnumProperty(  # type: ignore
            name="Target Bone",
            description="Canonical rage9_biped_v1 target bone",
            items=_CANONICAL_BONE_ITEMS,
            default="SKEL_Spine3",
        )
        ramp_frames: bpy.props.IntProperty(  # type: ignore
            name="Ramp Frames",
            description="Frames to ramp weight 0 -> 1 and 1 -> 0",
            default=6,
            min=1,
            max=300,
        )
        hold_frames: bpy.props.IntProperty(  # type: ignore
            name="Hold Frames",
            description="Frames to hold full 1.0 contact weight",
            default=18,
            min=1,
            max=1800,
        )
        surface_offset_y: bpy.props.FloatProperty(  # type: ignore
            name="Front Surface Offset Y (m)",
            description="Canonical front offset along target -Y forward axis (default -0.17m)",
            default=-0.17,
            min=-1.0,
            max=1.0,
            precision=3,
        )

        def invoke(self, context: Any, _event: Any) -> set:
            roles = _collect_scene_roles(context.scene)
            if len(roles) >= 2:
                self.source_role = roles[0]
                self.target_role = roles[1]
            elif len(roles) == 1:
                self.source_role = roles[0]
                self.target_role = roles[0]
            return context.window_manager.invoke_props_dialog(self)

        def execute(self, context: Any) -> set:
            scene = context.scene
            try:
                pin_name = build_ik_pin_name(self.source_role, self.limb, self.target_role, self.target_bone)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}

            pin_obj = scene.objects.get(pin_name)
            if pin_obj is None or pin_obj.type != "EMPTY":
                pin_obj = bpy.data.objects.new(pin_name, None)
                pin_obj.empty_display_type = "SPHERE"
                pin_obj.empty_display_size = 0.06
                target_collection = getattr(context, "collection", None) or scene.collection
                target_collection.objects.link(pin_obj)

            # Find target armature and position at target bone world pos + canonical front offset (-Y).
            target_arm = None
            for obj in scene.objects:
                if obj.type == "ARMATURE" and str(obj.get("backlot_role", "")) == self.target_role:
                    target_arm = obj
                    break

            if target_arm is not None:
                depsgraph = context.evaluated_depsgraph_get()
                depsgraph.update()
                arm_eval = target_arm.evaluated_get(depsgraph)
                pose_bones = getattr(arm_eval, "pose", None)
                dst_pbone = pose_bones.bones.get(self.target_bone) if pose_bones is not None else None
                if dst_pbone is not None:
                    bone_world_pos = (arm_eval.matrix_world @ dst_pbone.matrix).to_translation()
                else:
                    bone_world_pos = arm_eval.matrix_world.to_translation()
                canonical_rot = _canonical_root_rotation(arm_eval)
                world_pos = bone_world_pos + (canonical_rot @ Vector((0.0, float(self.surface_offset_y), 0.0)))

                pin_obj.parent = target_arm
                if self.target_bone in target_arm.data.bones:
                    pin_obj.parent_type = "BONE"
                    pin_obj.parent_bone = self.target_bone
                else:
                    pin_obj.parent_type = "OBJECT"
                pin_obj.matrix_parent_inverse = Matrix.Identity(4)
                context.view_layer.update()
                pin_obj.matrix_world = Matrix.Translation(world_pos)
            else:
                pin_obj.parent = None
                pin_obj.location = (0.0, float(self.surface_offset_y), 1.25)

            # Configure `backlot_weight` custom property and key 0 -> 1 -> 1 -> 0 F-curve.
            pin_obj["backlot_weight"] = 0.0
            try:
                ui = pin_obj.id_properties_ui("backlot_weight")
                ui.update(min=0.0, max=1.0, soft_min=0.0, soft_max=1.0, description="Backlot Two-Bone IK pin weight")
            except Exception:
                pass

            f0 = int(scene.frame_current)
            f1 = f0 + int(self.ramp_frames)
            f2 = f1 + int(self.hold_frames)
            f3 = f2 + int(self.ramp_frames)
            for frame, weight in ((f0, 0.0), (f1, 1.0), (f2, 1.0), (f3, 0.0)):
                pin_obj["backlot_weight"] = float(weight)
                pin_obj.keyframe_insert(data_path='["backlot_weight"]', frame=frame)
            pin_obj["backlot_weight"] = 0.0

            # Select and make active so the author can immediately tweak placement.
            try:
                for obj in context.selected_objects:
                    obj.select_set(False)
                pin_obj.select_set(True)
                context.view_layer.objects.active = pin_obj
            except Exception:
                pass

            self.report(
                {"INFO"},
                f"Created {pin_name} keyed 0->1->1->0 across frames [{f0}, {f1}, {f2}, {f3}]",
            )
            return {"FINISHED"}

    class BACKLOT_OT_mark_node(bpy.types.Operator):
        bl_idname = "backlot.mark_node"
        bl_label = "Mark Node"
        bl_description = "Insert a Backlot node boundary timeline marker at the current frame"
        bl_options = {"REGISTER", "UNDO"}

        node_id: bpy.props.StringProperty(  # type: ignore
            name="Node ID",
            description="Unique node identifier (e.g. pin_enter, pin_hold)",
            default="node_01",
        )
        posture_in: bpy.props.EnumProperty(  # type: ignore
            name="Posture In",
            description="Posture entering this node",
            items=_POSTURE_ITEMS,
            default="standing",
        )
        posture_out: bpy.props.EnumProperty(  # type: ignore
            name="Posture Out",
            description="Posture exiting this node",
            items=_POSTURE_ITEMS,
            default="standing",
        )
        looping: bpy.props.BoolProperty(  # type: ignore
            name="Looping",
            description="Loop this node continuously until a branch or exit triggers",
            default=False,
        )

        def invoke(self, context: Any, _event: Any) -> set:
            existing_nodes = sum(1 for m in context.scene.timeline_markers if m.name.startswith("node:"))
            self.node_id = f"node_{existing_nodes + 1:02d}"
            return context.window_manager.invoke_props_dialog(self)

        def execute(self, context: Any) -> set:
            try:
                marker_name = build_node_marker_name(self.node_id, self.posture_in, self.posture_out, self.looping)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}
            frame = int(context.scene.frame_current)
            context.scene.timeline_markers.new(marker_name, frame=frame)
            self.report({"INFO"}, f"Added marker '{marker_name}' at frame {frame}")
            return {"FINISHED"}

    class BACKLOT_OT_add_window(bpy.types.Operator):
        bl_idname = "backlot.add_window"
        bl_label = "Add Action Window"
        bl_description = "Insert matching start and end Backlot action window markers"
        bl_options = {"REGISTER", "UNDO"}

        kind: bpy.props.EnumProperty(  # type: ignore
            name="Window Kind",
            description="Gameplay window type",
            items=_WINDOW_ITEMS,
            default="hit",
        )
        role: bpy.props.EnumProperty(  # type: ignore
            name="Role",
            description="Actor role owning this action window",
            items=_role_enum_items,
        )
        duration_frames: bpy.props.IntProperty(  # type: ignore
            name="Duration (Frames)",
            description="Length of the action window in frames",
            default=12,
            min=1,
            max=1800,
        )
        input_action: bpy.props.StringProperty(  # type: ignore
            name="Input Action",
            description="Optional input action identifier (e.g. melee_counter)",
            default="",
        )

        def invoke(self, context: Any, _event: Any) -> set:
            return context.window_manager.invoke_props_dialog(self)

        def execute(self, context: Any) -> set:
            try:
                start_name, end_name = build_window_marker_names(self.kind, self.role, self.input_action)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}
            f_start = int(context.scene.frame_current)
            f_end = f_start + int(self.duration_frames)
            context.scene.timeline_markers.new(start_name, frame=f_start)
            context.scene.timeline_markers.new(end_name, frame=f_end)
            self.report({"INFO"}, f"Added '{start_name}' (f{f_start}) .. '{end_name}' (f{f_end})")
            return {"FINISHED"}

    class BACKLOT_OT_add_keyframe(bpy.types.Operator):
        bl_idname = "backlot.add_keyframe"
        bl_label = "Add Event Keyframe"
        bl_description = "Insert a Backlot event keyframe marker at the current frame"
        bl_options = {"REGISTER", "UNDO"}

        kind: bpy.props.EnumProperty(  # type: ignore
            name="Event Kind",
            description="Event keyframe category",
            items=_KEYFRAME_ITEMS,
            default="audio_cue",
        )
        role: bpy.props.EnumProperty(  # type: ignore
            name="Role",
            description="Actor role emitting this event keyframe",
            items=_role_enum_items,
        )
        params: bpy.props.StringProperty(  # type: ignore
            name="Params (k=v,...)",
            description="Comma-separated key=value event parameters",
            default="cue=impact_heavy,volume=0.9",
        )
        garment_slot: bpy.props.EnumProperty(  # type: ignore
            name="Garment Slot",
            description="Target garment slot for garment_state keyframes",
            items=_GARMENT_SLOT_ITEMS,
            default="outerwear",
        )
        garment_state: bpy.props.EnumProperty(  # type: ignore
            name="Garment State",
            description="Target garment state for garment_state keyframes",
            items=_GARMENT_STATE_ITEMS,
            default="open",
        )

        def draw(self, _context: Any) -> None:
            layout = self.layout
            layout.prop(self, "kind")
            layout.prop(self, "role")
            if self.kind == "garment_state":
                box = layout.box()
                box.label(text="Garment State Parameters")
                box.prop(self, "garment_slot")
                box.prop(self, "garment_state")
            else:
                layout.prop(self, "params")

        def invoke(self, context: Any, _event: Any) -> set:
            return context.window_manager.invoke_props_dialog(self)

        def execute(self, context: Any) -> set:
            try:
                if self.kind == "garment_state":
                    marker_name = build_keyframe_marker_name(
                        self.kind,
                        self.role,
                        garment_slot=self.garment_slot,
                        garment_state=self.garment_state,
                    )
                else:
                    marker_name = build_keyframe_marker_name(self.kind, self.role, self.params)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}
            frame = int(context.scene.frame_current)
            context.scene.timeline_markers.new(marker_name, frame=frame)
            self.report({"INFO"}, f"Added event marker '{marker_name}' at frame {frame}")
            return {"FINISHED"}

    class BACKLOT_OT_add_socket(bpy.types.Operator):
        bl_idname = "backlot.add_socket"
        bl_label = "Add Mesh Socket"
        bl_description = "Create a named SOCKET_<name> Empty parented to any armature bone for [sockets.<name>] export"
        bl_options = {"REGISTER", "UNDO"}

        socket_name: bpy.props.StringProperty(  # type: ignore
            name="Socket Name",
            description="Canonical socket identifier exported as [sockets.<name>] (e.g. mouth_center)",
            default="mouth_center",
        )
        target_role: bpy.props.EnumProperty(  # type: ignore
            name="Target Role",
            description="Actor role whose armature owns this socket",
            items=_role_enum_items,
        )
        parent_bone: bpy.props.StringProperty(  # type: ignore
            name="Parent Bone",
            description="Any bone name on the rig (canonical or custom, e.g. SKEL_Head)",
            default="SKEL_Head",
        )
        offset_y: bpy.props.FloatProperty(  # type: ignore
            name="Front Offset Y (m)",
            description="Initial offset along target -Y forward axis in meters (default -0.10m)",
            default=-0.10,
            min=-2.0,
            max=2.0,
            precision=3,
        )
        proxy_part: bpy.props.EnumProperty(  # type: ignore
            name="Proxy Part",
            description="Optional contact proxy capsule part associated with this socket",
            items=_PROXY_PART_ITEMS,
            default="auto",
        )
        kind: bpy.props.EnumProperty(  # type: ignore
            name="Socket Kind",
            description="Typed socket geometry (point, corridor, chain, or surface_patch)",
            items=_SOCKET_KIND_ITEMS,
            default="point",
        )
        entry_radius_m: bpy.props.FloatProperty(  # type: ignore
            name="Entry Radius (m)",
            description="Corridor entry radius in meters",
            default=0.025,
            min=0.001,
            max=1.0,
            precision=4,
        )
        min_depth_m: bpy.props.FloatProperty(  # type: ignore
            name="Min Depth (m)",
            description="Corridor minimum insertion depth in meters",
            default=0.02,
            min=0.0,
            max=2.0,
            precision=4,
        )
        max_depth_m: bpy.props.FloatProperty(  # type: ignore
            name="Max Depth (m)",
            description="Corridor maximum insertion depth in meters",
            default=0.15,
            min=0.0,
            max=2.0,
            precision=4,
        )
        curve_bend_deg: bpy.props.FloatVectorProperty(  # type: ignore
            name="Curve Bend (deg)",
            description="Corridor centerline bend angles [pitch_deg, yaw_deg]",
            size=2,
            default=(15.0, 0.0),
            min=-90.0,
            max=90.0,
            precision=2,
        )
        chain_bones: bpy.props.StringProperty(  # type: ignore
            name="Chain Bones",
            description="Comma-separated bone names forming the chain (e.g. SKEL_Spine1, SKEL_Spine2)",
            default="",
        )
        segment_radii_m: bpy.props.StringProperty(  # type: ignore
            name="Segment Radii (m)",
            description="Comma-separated capsule radii per chain segment in meters",
            default="0.025",
        )
        max_bend_per_joint_deg: bpy.props.FloatProperty(  # type: ignore
            name="Max Bend / Joint (deg)",
            description="Maximum bend angle per chain joint in degrees",
            default=25.0,
            min=0.0,
            max=120.0,
            precision=2,
        )
        patch_radii_m: bpy.props.FloatVectorProperty(  # type: ignore
            name="Patch Radii (m)",
            description="Surface patch (rx, ry, rz) half-extents in meters",
            size=3,
            default=(0.06, 0.05, 0.04),
            min=0.001,
            max=1.0,
            precision=4,
        )
        compliance: bpy.props.FloatProperty(  # type: ignore
            name="Compliance",
            description="Surface patch compliance factor [0..1]",
            default=0.35,
            min=0.0,
            max=1.0,
            precision=3,
        )
        max_squish_mm: bpy.props.FloatProperty(  # type: ignore
            name="Max Squish (mm)",
            description="Maximum surface patch compression in millimeters",
            default=12.0,
            min=0.0,
            max=200.0,
            precision=2,
        )
        sdf_path: bpy.props.StringProperty(  # type: ignore
            name="SDF Path",
            description="Optional relative path to baked .bsdf file (e.g. sdfs/mouth_center.bsdf)",
            default="",
        )

        def draw(self, _context: Any) -> None:
            layout = self.layout
            layout.prop(self, "socket_name")
            layout.prop(self, "kind")
            layout.prop(self, "target_role")
            layout.prop(self, "parent_bone")
            layout.prop(self, "offset_y")
            layout.prop(self, "proxy_part")
            if self.kind == "corridor":
                box = layout.box()
                box.label(text="Corridor Parameters")
                box.prop(self, "entry_radius_m")
                box.prop(self, "min_depth_m")
                box.prop(self, "max_depth_m")
                box.prop(self, "curve_bend_deg")
            elif self.kind == "chain":
                box = layout.box()
                box.label(text="Chain Parameters")
                box.prop(self, "chain_bones")
                box.prop(self, "segment_radii_m")
                box.prop(self, "max_bend_per_joint_deg")
            elif self.kind == "surface_patch":
                box = layout.box()
                box.label(text="Surface Patch Parameters")
                box.prop(self, "patch_radii_m")
                box.prop(self, "compliance")
                box.prop(self, "max_squish_mm")
            layout.prop(self, "sdf_path")

        def invoke(self, context: Any, _event: Any) -> set:
            roles = _collect_scene_roles(context.scene)
            active_arm = _find_active_armature(context)
            if active_arm is not None and "backlot_role" in active_arm:
                active_role = str(active_arm["backlot_role"]).strip()
                if active_role in roles:
                    self.target_role = active_role
            elif roles:
                self.target_role = roles[0]

            active_pbone = getattr(context, "active_pose_bone", None)
            if active_pbone is not None and getattr(active_pbone, "name", ""):
                self.parent_bone = str(active_pbone.name)
            elif active_arm is not None and getattr(active_arm.data.bones, "active", None) is not None:
                self.parent_bone = str(active_arm.data.bones.active.name)
            else:
                self.parent_bone = "SKEL_Head"
            return context.window_manager.invoke_props_dialog(self)

        def execute(self, context: Any) -> set:
            scene = context.scene
            try:
                empty_name = build_socket_empty_name(self.socket_name)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}

            bone_name = self.parent_bone.strip()
            if not bone_name or any(ch.isspace() for ch in bone_name):
                self.report({"ERROR"}, f"Invalid parent_bone '{self.parent_bone}'")
                return {"CANCELLED"}

            sock_obj = scene.objects.get(empty_name)
            if sock_obj is None or sock_obj.type != "EMPTY":
                sock_obj = bpy.data.objects.new(empty_name, None)
                sock_obj.empty_display_type = "PLAIN_AXES"
                sock_obj.empty_display_size = 0.05
                target_collection = getattr(context, "collection", None) or scene.collection
                target_collection.objects.link(sock_obj)

            target_arm = None
            for obj in scene.objects:
                if obj.type == "ARMATURE" and str(obj.get("backlot_role", "")) == self.target_role:
                    target_arm = obj
                    break

            if target_arm is not None:
                depsgraph = context.evaluated_depsgraph_get()
                depsgraph.update()
                arm_eval = target_arm.evaluated_get(depsgraph)
                pose_bones = getattr(arm_eval, "pose", None)
                parent_pbone = pose_bones.bones.get(bone_name) if pose_bones is not None else None
                if parent_pbone is not None:
                    bone_world_pos = (arm_eval.matrix_world @ parent_pbone.matrix).to_translation()
                else:
                    bone_world_pos = arm_eval.matrix_world.to_translation()
                canonical_rot = _canonical_root_rotation(arm_eval)
                world_pos = bone_world_pos + (canonical_rot @ Vector((0.0, float(self.offset_y), 0.0)))

                sock_obj.parent = target_arm
                if bone_name in target_arm.data.bones:
                    sock_obj.parent_type = "BONE"
                    sock_obj.parent_bone = bone_name
                else:
                    sock_obj.parent_type = "OBJECT"
                sock_obj.matrix_parent_inverse = Matrix.Identity(4)
                context.view_layer.update()
                sock_obj.matrix_world = Matrix.Translation(world_pos) @ canonical_rot.to_matrix().to_4x4()
            else:
                sock_obj.parent = None
                sock_obj.location = (0.0, float(self.offset_y), 1.55)

            sock_obj["backlot_parent_bone"] = bone_name
            sock_obj["backlot_target_role"] = self.target_role
            if self.proxy_part != "auto":
                sock_obj["backlot_proxy_part"] = self.proxy_part
            elif "backlot_proxy_part" in sock_obj:
                del sock_obj["backlot_proxy_part"]

            if self.kind != "point":
                sock_obj["backlot_socket_kind"] = self.kind
            elif "backlot_socket_kind" in sock_obj:
                del sock_obj["backlot_socket_kind"]

            for stale_key in (
                "entry_radius_m",
                "min_depth_m",
                "max_depth_m",
                "curve_bend_deg",
                "chain_bones",
                "segment_radii_m",
                "max_bend_per_joint_deg",
                "patch_radii_m",
                "compliance",
                "max_squish_mm",
            ):
                if stale_key in sock_obj:
                    del sock_obj[stale_key]

            if self.kind == "corridor":
                sock_obj["entry_radius_m"] = float(self.entry_radius_m)
                sock_obj["min_depth_m"] = float(self.min_depth_m)
                sock_obj["max_depth_m"] = float(self.max_depth_m)
                sock_obj["curve_bend_deg"] = [float(self.curve_bend_deg[0]), float(self.curve_bend_deg[1])]
            elif self.kind == "chain":
                if self.chain_bones.strip():
                    sock_obj["chain_bones"] = [b.strip() for b in self.chain_bones.split(",") if b.strip()]
                if self.segment_radii_m.strip():
                    try:
                        sock_obj["segment_radii_m"] = [
                            float(r.strip()) for r in self.segment_radii_m.split(",") if r.strip()
                        ]
                    except ValueError:
                        self.report({"ERROR"}, "segment_radii_m must be comma-separated floats")
                        return {"CANCELLED"}
                sock_obj["max_bend_per_joint_deg"] = float(self.max_bend_per_joint_deg)
            elif self.kind == "surface_patch":
                sock_obj["patch_radii_m"] = [
                    float(self.patch_radii_m[0]),
                    float(self.patch_radii_m[1]),
                    float(self.patch_radii_m[2]),
                ]
                sock_obj["compliance"] = float(self.compliance)
                sock_obj["max_squish_mm"] = float(self.max_squish_mm)

            if self.sdf_path.strip():
                sock_obj["sdf_path"] = self.sdf_path.strip()
            elif "sdf_path" in sock_obj:
                del sock_obj["sdf_path"]

            try:
                for obj in context.selected_objects:
                    obj.select_set(False)
                sock_obj.select_set(True)
                context.view_layer.objects.active = sock_obj
            except Exception:
                pass

            proxy_note = f", proxy_part={self.proxy_part}" if self.proxy_part != "auto" else ""
            self.report({"INFO"}, f"Created {empty_name} parented to {bone_name}{proxy_note}")
            return {"FINISHED"}

    class BACKLOT_OT_set_contact_anchor(bpy.types.Operator):
        bl_idname = "backlot.set_contact_anchor"
        bl_label = "Set Contact Anchor"
        bl_description = "Insert a contact-anchor timeline marker (preset or generic bone_to_bone / socket_to_socket) at the current frame"
        bl_options = {"REGISTER", "UNDO"}

        kind: bpy.props.EnumProperty(  # type: ignore
            name="Anchor Kind",
            description="Contact anchor alignment mode",
            items=_CONTACT_ANCHOR_ITEMS,
            default="bone_to_bone",
        )
        source_role: bpy.props.EnumProperty(  # type: ignore
            name="Source Role",
            description="Actor role aligned onto the target",
            items=_role_enum_items,
        )
        source_bone: bpy.props.StringProperty(  # type: ignore
            name="Source Bone / Socket",
            description="Any bone name (e.g. SKEL_Head) or socket (e.g. my_framework:mouth_center)",
            default="SKEL_Head",
        )
        target_role: bpy.props.EnumProperty(  # type: ignore
            name="Target Role",
            description="Reference actor role receiving the alignment",
            items=_role_enum_items,
        )
        target_bone: bpy.props.StringProperty(  # type: ignore
            name="Target Bone / Socket",
            description="Any bone name (e.g. SKEL_Pelvis) or socket (e.g. my_framework:hip_front)",
            default="SKEL_Pelvis",
        )

        def draw(self, _context: Any) -> None:
            layout = self.layout
            layout.prop(self, "kind")
            layout.prop(self, "source_role")
            if self.kind in ("bone_to_bone", "corridor_align"):
                layout.prop(self, "source_bone")
            layout.prop(self, "target_role")
            if self.kind in ("bone_to_bone", "corridor_align"):
                layout.prop(self, "target_bone")

        def invoke(self, context: Any, _event: Any) -> set:
            roles = _collect_scene_roles(context.scene)
            if len(roles) >= 2:
                self.source_role = roles[0]
                self.target_role = roles[1]
            elif len(roles) == 1:
                self.source_role = roles[0]
                self.target_role = roles[0]
            return context.window_manager.invoke_props_dialog(self)

        def execute(self, context: Any) -> set:
            try:
                marker_name = build_contact_anchor_marker_name(
                    self.kind,
                    self.source_role,
                    self.target_role,
                    source_bone=self.source_bone if self.kind in ("bone_to_bone", "corridor_align") else None,
                    target_bone=self.target_bone if self.kind in ("bone_to_bone", "corridor_align") else None,
                )
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}
            frame = int(context.scene.frame_current)
            context.scene.timeline_markers.new(marker_name, frame=frame)
            self.report({"INFO"}, f"Added contact anchor marker '{marker_name}' at frame {frame}")
            return {"FINISHED"}

    class BACKLOT_OT_bake_local_sdf(bpy.types.Operator):
        bl_idname = "backlot.bake_local_sdf"
        bl_label = "Bake Local SDF"
        bl_description = "Bake a 16x16x16 local .bsdf v1 signed-distance field around the active SOCKET_* Empty and set sdf_path"
        bl_options = {"REGISTER", "UNDO"}

        grid_dim: bpy.props.IntProperty(  # type: ignore
            name="Grid Dimension",
            description="Cubic voxel grid resolution (default 16 -> 16x16x16)",
            default=16,
            min=4,
            max=64,
        )
        voxel_size_mm: bpy.props.FloatProperty(  # type: ignore
            name="Voxel Size (mm)",
            description="Voxel spacing in millimeters",
            default=12.0,
            min=1.0,
            max=100.0,
            precision=2,
        )
        target_mesh: bpy.props.StringProperty(  # type: ignore
            name="Target Mesh",
            description="Optional mesh object name to sample (auto-detects parent armature's mesh when blank)",
            default="",
        )

        @staticmethod
        def _find_active_socket(context: Any) -> Optional[Any]:
            active = getattr(context, "active_object", None)
            if active is not None and getattr(active, "type", None) == "EMPTY":
                if parse_socket_empty_name(active.name) is not None:
                    return active
            for obj in getattr(context, "selected_objects", []):
                if getattr(obj, "type", None) == "EMPTY" and parse_socket_empty_name(obj.name) is not None:
                    return obj
            return None

        @staticmethod
        def _find_target_mesh(context: Any, sock_obj: Any, mesh_name: str) -> Optional[Any]:
            scene = context.scene
            if mesh_name.strip():
                cand = scene.objects.get(mesh_name.strip())
                if cand is not None and getattr(cand, "type", None) == "MESH":
                    return cand
                return None
            parent_arm = getattr(sock_obj, "parent", None)
            if parent_arm is not None:
                for obj in scene.objects:
                    if getattr(obj, "type", None) == "MESH" and getattr(obj, "parent", None) == parent_arm:
                        return obj
            for obj in getattr(context, "selected_objects", []):
                if getattr(obj, "type", None) == "MESH":
                    return obj
            for obj in scene.objects:
                if getattr(obj, "type", None) == "MESH":
                    return obj
            return None

        @staticmethod
        def _parity_is_inside(bvh: Any, pt: Any) -> bool:
            # Majority vote across 3 cardinal ray directions for robust watertight parity sign check.
            inside_votes = 0
            for dvec in (Vector((1.0, 0.0, 0.0)), Vector((0.0, 1.0, 0.0)), Vector((0.0, 0.0, 1.0))):
                hits = 0
                origin = pt.copy()
                for _ in range(64):
                    loc, _norm, _idx, _dist = bvh.ray_cast(origin, dvec)
                    if loc is None:
                        break
                    hits += 1
                    origin = loc + dvec * 1e-4
                if hits % 2 == 1:
                    inside_votes += 1
            return inside_votes >= 2

        def invoke(self, context: Any, _event: Any) -> set:
            return context.window_manager.invoke_props_dialog(self)

        def execute(self, context: Any) -> set:
            from mathutils.bvhtree import BVHTree  # type: ignore

            sock_obj = self._find_active_socket(context)
            if sock_obj is None:
                self.report({"ERROR"}, "Select or activate a SOCKET_* Empty first")
                return {"CANCELLED"}

            sock_name = parse_socket_empty_name(sock_obj.name)
            if sock_name is None:
                self.report({"ERROR"}, f"Invalid socket name '{sock_obj.name}'")
                return {"CANCELLED"}

            mesh_obj = self._find_target_mesh(context, sock_obj, self.target_mesh)
            if mesh_obj is None:
                self.report({"ERROR"}, "No target MESH object found to bake SDF from")
                return {"CANCELLED"}

            depsgraph = context.evaluated_depsgraph_get()
            depsgraph.update()
            bvh = BVHTree.FromObject(mesh_obj, depsgraph)

            sock_world = sock_obj.matrix_world.copy()
            mesh_inv = mesh_obj.matrix_world.inverted()

            dim = int(self.grid_dim)
            voxel_mm = float(self.voxel_size_mm)
            half_extent_m = 0.5 * dim * (voxel_mm * 0.001)
            origin_local = (-half_extent_m, -half_extent_m, -half_extent_m)

            parent_bone = str(sock_obj.get("backlot_parent_bone", "") or getattr(sock_obj, "parent_bone", "")).strip()
            if parent_bone in REQUIRED_BIPED_BONES:
                parent_bone_id = REQUIRED_BIPED_BONES.index(parent_bone)
            elif parent_bone:
                parent_bone_id = _fnv1a_64(parent_bone.encode("utf-8")) & 0xFFFF
            else:
                parent_bone_id = 0

            def _sample_local(local_pt: Tuple[float, float, float]) -> float:
                world_pt = sock_world @ Vector(local_pt)
                mesh_pt = mesh_inv @ world_pt
                loc, _norm, _idx, dist = bvh.find_nearest(mesh_pt)
                if loc is None:
                    return 1.0
                d = float(dist)
                return -d if self._parity_is_inside(bvh, mesh_pt) else d

            bsdf_bytes = bake_sdf_from_sampler(
                (dim, dim, dim),
                voxel_mm,
                origin_local,
                parent_bone_id,
                _sample_local,
            )
            info = verify_bsdf_bytes(bsdf_bytes)

            export_dir = _resolve_export_dir(context)
            rel_path = f"sdfs/{sock_name}.bsdf"
            out_path = export_dir / rel_path
            out_path.parent.mkdir(parents=True, exist_ok=True)
            out_path.write_bytes(bsdf_bytes)

            sock_obj["sdf_path"] = rel_path
            self.report(
                {"INFO"},
                f"Baked {out_path} ({info['byte_size']} bytes, {dim}x{dim}x{dim}) and set sdf_path='{rel_path}'",
            )
            return {"FINISHED"}

    class BACKLOT_OT_import_studio_nudges(bpy.types.Operator):
        bl_idname = "backlot.import_studio_nudges"
        bl_label = "Import Studio Nudges"
        bl_description = "Load .backlot_studio_nudges.json from the export directory and optionally apply a nudge to the active IKPIN_* Empty"
        bl_options = {"REGISTER", "UNDO"}

        nudge_index: bpy.props.IntProperty(  # type: ignore
            name="Nudge Entry Index",
            description="0-based index of the saved Studio nudge entry to apply",
            default=0,
            min=0,
        )
        apply_to_active_pin: bpy.props.BoolProperty(  # type: ignore
            name="Apply to Active IKPIN Empty",
            description="Add the selected nudge (dx_m, dy_m, dz_m) onto the active IKPIN_* Empty",
            default=True,
        )

        _loaded_preview: List[Dict[str, Any]] = []

        def _nudge_path(self, context: Any) -> Path:
            return _resolve_export_dir(context, default_leaf="backlot-studio-preview") / STUDIO_NUDGE_FILENAME

        def draw(self, context: Any) -> None:
            layout = self.layout
            if not self._loaded_preview:
                layout.label(text="No saved nudges loaded.", icon="INFO")
                return
            box = layout.box()
            box.label(text=f"Saved Studio Nudges ({len(self._loaded_preview)}):", icon="PRESET")
            for idx, entry in enumerate(self._loaded_preview[:6]):
                box.label(text=_format_nudge_entry(idx, entry))
            if len(self._loaded_preview) > 6:
                box.label(text=f"... and {len(self._loaded_preview) - 6} more")
            layout.prop(self, "nudge_index")
            active = getattr(context, "active_object", None)
            has_pin = active is not None and active.type == "EMPTY" and active.name.startswith("IKPIN_")
            row = layout.row()
            row.enabled = has_pin
            row.prop(self, "apply_to_active_pin")
            if not has_pin:
                layout.label(text="Select an IKPIN_* Empty to apply delta.", icon="INFO")

        def invoke(self, context: Any, _event: Any) -> set:
            nudge_path = self._nudge_path(context)
            if not nudge_path.is_file():
                self.report({"INFO"}, f"No {STUDIO_NUDGE_FILENAME} found in {nudge_path.parent}")
                return {"CANCELLED"}
            try:
                entries = load_studio_nudges_json(nudge_path)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}
            self._loaded_preview = entries
            if not entries:
                self.report({"INFO"}, f"{nudge_path.name} contains 0 saved pair nudges")
                return {"FINISHED"}
            self.nudge_index = min(self.nudge_index, len(entries) - 1)
            return context.window_manager.invoke_props_dialog(self, width=380)

        def execute(self, context: Any) -> set:
            nudge_path = self._nudge_path(context)
            if not nudge_path.is_file():
                self.report({"INFO"}, f"No {STUDIO_NUDGE_FILENAME} found in {nudge_path.parent}")
                return {"CANCELLED"}
            try:
                entries = load_studio_nudges_json(nudge_path)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}
            if not entries:
                self.report({"INFO"}, f"{nudge_path.name} contains 0 saved pair nudges")
                return {"FINISHED"}

            summary = "; ".join(_format_nudge_entry(i, e) for i, e in enumerate(entries[:3]))
            if len(entries) > 3:
                summary += f" (+{len(entries) - 3} more)"

            active = getattr(context, "active_object", None)
            if (
                self.apply_to_active_pin
                and active is not None
                and active.type == "EMPTY"
                and active.name.startswith("IKPIN_")
            ):
                idx = min(max(0, int(self.nudge_index)), len(entries) - 1)
                chosen = entries[idx]
                delta_canonical = Vector((chosen["dx_m"], chosen["dy_m"], chosen["dz_m"]))

                # Transform canonical delta into world space via target armature's root frame when available.
                delta_world = delta_canonical
                match = _IK_PIN_NAME_RE.match(active.name)
                if match:
                    dst_role = match.group(3)
                    dst_arm = next(
                        (
                            o
                            for o in context.scene.objects
                            if o.type == "ARMATURE" and str(o.get("backlot_role", "")) == dst_role
                        ),
                        None,
                    )
                    if dst_arm is not None:
                        depsgraph = context.evaluated_depsgraph_get()
                        depsgraph.update()
                        arm_eval = dst_arm.evaluated_get(depsgraph)
                        delta_world = _canonical_root_rotation(arm_eval) @ delta_canonical

                new_world_pos = active.matrix_world.to_translation() + delta_world
                active.matrix_world = Matrix.Translation(new_world_pos)
                self.report(
                    {"INFO"},
                    f"Applied nudge #{idx} ({chosen['dx_m']:+.4f}, {chosen['dy_m']:+.4f}, {chosen['dz_m']:+.4f})m to {active.name} | {len(entries)} total: {summary}",
                )
            else:
                self.report({"INFO"}, f"Loaded {len(entries)} Studio nudge(s): {summary}")
            return {"FINISHED"}

    class EXPORT_SCENE_OT_backlot_pack(bpy.types.Operator):
        bl_idname = "export_scene.backlot_pack"
        bl_label = "Export Backlot Scene Pack (manifest.toml)"
        bl_description = "Export roles, timeline markers, IK weight curves, and root motion to manifest.toml"
        directory: bpy.props.StringProperty(subtype="DIR_PATH")  # type: ignore
        use_scene_dir: bpy.props.BoolProperty(default=False, options={"SKIP_SAVE"})  # type: ignore

        def execute(self, context: Any) -> set:
            try:
                out_dir = _resolve_export_dir(context, explicit_dir=self.directory, default_leaf="backlot-export")
                data = extract_from_blender_scene(context.scene)
                manifest_path, _ = write_export_bundle(data, out_dir)
                _sync_export_dir(context, out_dir)
                prefs = _get_addon_prefs(context)
                cli_override = getattr(prefs, "backlot_cli_path", None) or None
                ok, msg = run_backlot_lint(manifest_path, cli_override)
                self.report({"INFO" if ok else "WARNING"}, f"Exported {manifest_path} ({msg[:140]})")
                return {"FINISHED"}
            except Exception as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}

        def invoke(self, context: Any, _event: Any) -> set:
            scene_dir = str(getattr(context.scene, "backlot_export_dir", "") or "").strip()
            if self.use_scene_dir and scene_dir:
                self.directory = scene_dir
                return self.execute(context)
            if not self.directory and scene_dir:
                self.directory = scene_dir
            elif not self.directory and _LAST_EXPORT_DIR:
                self.directory = _LAST_EXPORT_DIR
            context.window_manager.fileselect_add(self)
            return {"RUNNING_MODAL"}

    class BACKLOT_OT_preview_studio(bpy.types.Operator):
        bl_idname = "backlot.preview_studio"
        bl_label = "Preview in Backlot Studio"
        bl_description = "Export current scene, lint it, and launch or hot-reload Backlot Live Studio"
        open_browser: bpy.props.BoolProperty(default=True)  # type: ignore

        def execute(self, context: Any) -> set:
            global _STUDIO_PROC, _STUDIO_PORT
            try:
                prefs = _get_addon_prefs(context)
                cli_override = getattr(prefs, "backlot_cli_path", None) or None
                port = int(getattr(prefs, "studio_port", 7878))
                cli_bin = discover_backlot_cli(cli_override)
                studio_already_running = _probe_studio_running(port, timeout_sec=0.3)

                if not studio_already_running and not cli_bin:
                    self.report({"ERROR"}, "backlot-cli not found; build it (`cargo build -p backlot-cli`) or set path in Add-on Preferences")
                    return {"CANCELLED"}

                out_dir = _resolve_export_dir(context, default_leaf="backlot-studio-preview")
                data = extract_from_blender_scene(context.scene)
                manifest_path, _ = write_export_bundle(data, out_dir)
                _sync_export_dir(context, out_dir)

                lint_ok, lint_msg = run_backlot_lint(manifest_path, cli_bin) if cli_bin else (True, "")
                url = f"http://127.0.0.1:{port}"

                # If Studio is already running on this port, finish exporting in place so its
                # hot-reload picks up the updated manifest/.bclip files without respawning or
                # opening duplicate browser tabs.
                if studio_already_running:
                    _STUDIO_PORT = port
                    if not lint_ok:
                        self.report(
                            {"WARNING"},
                            f"Exported {manifest_path.name} for hot-reload at {url} (lint issues visible in Studio banner: {lint_msg[:120]})",
                        )
                    else:
                        self.report({"INFO"}, f"Updated {manifest_path.name} in place for running Backlot Studio at {url}")
                    return {"FINISHED"}

                # Do NOT abort on lint errors: Studio displays a live lint banner so authors
                # can inspect and fix issues visually.
                _stop_studio_process()
                _STUDIO_PORT = port
                stderr_log_path = Path(tempfile.gettempdir()) / f"backlot-studio-{port}.stderr.log"
                stderr_file = open(stderr_log_path, "w+b")
                try:
                    _STUDIO_PROC = subprocess.Popen(
                        [cli_bin, "studio", "--pack", str(manifest_path), "--port", str(port)],
                        stdout=subprocess.DEVNULL,
                        stderr=stderr_file,
                    )
                except OSError as spawn_exc:
                    stderr_file.close()
                    _STUDIO_PROC = None
                    self.report({"WARNING"}, f"Failed to spawn Backlot Studio ({cli_bin}): {spawn_exc}")
                    return {"CANCELLED"}

                deadline = time.monotonic() + 0.5
                while time.monotonic() < deadline:
                    if _STUDIO_PROC.poll() is not None:
                        break
                    if _probe_studio_running(port, timeout_sec=0.15):
                        break
                    time.sleep(0.05)

                exit_code = _STUDIO_PROC.poll()
                if exit_code is not None:
                    stderr_file.flush()
                    stderr_file.seek(0)
                    err_text = stderr_file.read().decode("utf-8", errors="replace").strip()
                    stderr_file.close()
                    _STUDIO_PROC = None
                    detail = err_text[-240:] if err_text else f"exited with status {exit_code}"
                    self.report({"WARNING"}, f"Backlot Studio exited early (code {exit_code}): {detail}")
                    return {"CANCELLED"}

                stderr_file.close()
                if self.open_browser:
                    webbrowser.open(url)
                if not lint_ok:
                    self.report(
                        {"WARNING"},
                        f"Backlot Studio serving {manifest_path.name} at {url} (lint issues visible in Studio banner: {lint_msg[:120]})",
                    )
                else:
                    self.report({"INFO"}, f"Backlot Studio serving {manifest_path.name} at {url}")
                return {"FINISHED"}
            except Exception as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}

    class BACKLOT_OT_stop_studio(bpy.types.Operator):
        bl_idname = "backlot.stop_studio"
        bl_label = "Stop Studio Server"
        bl_description = "Stop the background Backlot Live Studio server started from Blender"

        def execute(self, _context: Any) -> set:
            stopped = _stop_studio_process()
            self.report({"INFO"}, "Stopped Backlot Studio server" if stopped else "Backlot Studio was not running")
            return {"FINISHED"}

    class BACKLOT_OT_import_animation(bpy.types.Operator):
        bl_idname = "backlot.import_animation"
        bl_label = "Import Anim (FBX/BVH)"
        bl_description = "Import FBX or BVH animation and auto-remap Mixamo/BVH bones to rage9_biped_v1"
        bl_options = {"REGISTER", "UNDO"}

        filepath: bpy.props.StringProperty(  # type: ignore
            name="Animation File",
            description="Path to an FBX or BVH animation file",
            subtype="FILE_PATH",
        )
        filter_glob: bpy.props.StringProperty(  # type: ignore
            default="*.fbx;*.bvh",
            options={"HIDDEN"},
        )

        def invoke(self, context: Any, _event: Any) -> set:
            context.window_manager.fileselect_add(self)
            return {"RUNNING_MODAL"}

        def execute(self, context: Any) -> set:
            path = Path(self.filepath)
            ext = path.suffix.lower()
            if ext not in (".fbx", ".bvh"):
                self.report({"ERROR"}, f"Unsupported animation format '{ext}'. Expected .fbx or .bvh")
                return {"CANCELLED"}

            target_arm = context.active_object if (
                context.active_object is not None and context.active_object.type == "ARMATURE"
            ) else None
            if target_arm is None:
                for obj in context.scene.objects:
                    if obj.type == "ARMATURE" and obj.get("backlot_role"):
                        target_arm = obj
                        break

            before_objs = set(bpy.data.objects)
            if ext == ".bvh":
                bpy.ops.import_anim.bvh(filepath=str(path))
            else:
                bpy.ops.import_scene.fbx(filepath=str(path))

            new_armatures = [
                obj for obj in bpy.data.objects
                if obj not in before_objs and obj.type == "ARMATURE"
            ]
            if not new_armatures:
                self.report({"WARNING"}, f"Imported {path.name}, but no armature was created")
                return {"FINISHED"}

            imported_arm = new_armatures[0]
            remapped_count = 0
            existing_names = {b.name for b in imported_arm.data.bones}
            for bone in list(imported_arm.data.bones):
                mapped = _remap_bone_name(bone.name)
                if mapped != bone.name and mapped not in existing_names:
                    existing_names.discard(bone.name)
                    bone.name = mapped
                    existing_names.add(mapped)
                    remapped_count += 1

            action = imported_arm.animation_data.action if imported_arm.animation_data else None
            if target_arm is not None and target_arm is not imported_arm and action is not None:
                if target_arm.animation_data is None:
                    target_arm.animation_data_create()
                target_arm.animation_data.action = action
                bpy.data.objects.remove(imported_arm, do_unlink=True)
                self.report(
                    {"INFO"},
                    f"Imported '{action.name}' onto '{target_arm.name}' ({remapped_count} bones remapped to rage9_biped_v1)",
                )
            else:
                self.report(
                    {"INFO"},
                    f"Imported '{imported_arm.name}' ({remapped_count} bones remapped to rage9_biped_v1)",
                )
            return {"FINISHED"}

    class VIEW3D_PT_backlot_export(bpy.types.Panel):
        bl_label = "Backlot Scene Pack"
        bl_idname = "VIEW3D_PT_backlot_export"
        bl_space_type = "VIEW_3D"
        bl_region_type = "UI"
        bl_category = "Backlot"

        def draw(self, context: Any) -> None:
            layout = self.layout
            scene = context.scene

            # 1. Authoring Tools (1-Click)
            author_box = layout.box()
            author_box.label(text="1. Authoring Tools (1-Click)", icon="TOOL_SETTINGS")
            author_col = author_box.column(align=True)
            author_col.operator("backlot.setup_role", text="Setup Actor Role", icon="ARMATURE_DATA")
            author_col.operator("backlot.import_animation", text="Import Anim (FBX/BVH)", icon="IMPORT")
            author_col.operator("backlot.add_contact_pin", text="Add Contact Pin", icon="EMPTY_AXIS")
            author_col.operator("backlot.add_socket", text="Add Mesh Socket", icon="EMPTY_ARROWS")
            author_col.operator("backlot.bake_local_sdf", text="Bake Local SDF", icon="MOD_SOLIDIFY")
            author_col.operator("backlot.set_contact_anchor", text="Set Contact Anchor", icon="LINKED")
            author_col.operator("backlot.mark_node", text="Mark Node", icon="MARKER_HLT")
            author_col.operator("backlot.add_window", text="Add Action Window", icon="TIME")
            author_col.operator("backlot.add_keyframe", text="Add Event Keyframe", icon="KEYFRAME_HLT")

            # 2. Export & Live Studio
            export_box = layout.box()
            export_box.label(text="2. Export & Live Studio", icon="EXPORT")
            export_box.prop(scene, "backlot_export_dir", text="Dir")
            export_col = export_box.column(align=True)
            export_op = export_col.operator("export_scene.backlot_pack", text="Export & Lint Pack", icon="EXPORT")
            export_op.use_scene_dir = True
            export_col.operator("backlot.preview_studio", text="Preview in Backlot Studio", icon="PLAY")
            export_col.operator("backlot.import_studio_nudges", text="Import Studio Nudges", icon="IMPORT")
            if _STUDIO_PROC is not None and _STUDIO_PROC.poll() is None:
                export_col.operator("backlot.stop_studio", text=f"Stop Studio (:{_STUDIO_PORT})", icon="CANCEL")

            # 3. Scene Summary
            summary_box = layout.box()
            summary_box.label(text="3. Scene Summary", icon="INFO")
            role_names = _collect_scene_roles(scene)
            sorted_markers = sorted(scene.timeline_markers, key=lambda m: m.frame)
            node_ids = [
                m.name.split(":")[1]
                for m in sorted_markers
                if m.name.startswith("node:") and len(m.name.split(":")) >= 2
            ]
            pin_count = sum(1 for o in scene.objects if o.type == "EMPTY" and o.name.startswith("IKPIN_"))
            socket_count = sum(
                1 for o in scene.objects if o.type == "EMPTY" and parse_socket_empty_name(o.name) is not None
            )
            win_count = sum(1 for m in sorted_markers if m.name.startswith("win:"))
            kf_count = sum(1 for m in sorted_markers if m.name.startswith("kf:"))

            roles_text = ", ".join(role_names[:4]) + ("..." if len(role_names) > 4 else "") if role_names else "None"
            nodes_text = ", ".join(node_ids[:4]) + ("..." if len(node_ids) > 4 else "") if node_ids else "Auto (main_loop)"
            summary_box.label(text=f"Armatures ({len(role_names)}): {roles_text}", icon="ARMATURE_DATA")
            summary_box.label(text=f"Nodes ({len(node_ids)}): {nodes_text}", icon="MARKER_HLT")
            summary_box.label(
                text=f"IK Pins: {pin_count}  |  Sockets: {socket_count}  |  Win: {win_count}  |  KF: {kf_count}",
                icon="CONSTRAINT",
            )
            scale_ok = abs(float(scene.unit_settings.scale_length) - 1.0) <= 1e-4
            fps_ok = int(scene.render.fps) in (24, 30, 60)
            summary_box.label(
                text=f"FPS: {scene.render.fps}  |  Scale: {scene.unit_settings.scale_length:.2f}m",
                icon="CHECKMARK" if (scale_ok and fps_ok) else "ERROR",
            )

    def menu_func_export(self: Any, _context: Any) -> None:
        self.layout.operator(EXPORT_SCENE_OT_backlot_pack.bl_idname, text="Backlot Scene Pack (manifest.toml)")

    classes = (
        BacklotAddonPreferences,
        BACKLOT_OT_setup_role,
        BACKLOT_OT_import_animation,
        BACKLOT_OT_add_contact_pin,
        BACKLOT_OT_add_socket,
        BACKLOT_OT_bake_local_sdf,
        BACKLOT_OT_set_contact_anchor,
        BACKLOT_OT_mark_node,
        BACKLOT_OT_add_window,
        BACKLOT_OT_add_keyframe,
        BACKLOT_OT_import_studio_nudges,
        EXPORT_SCENE_OT_backlot_pack,
        BACKLOT_OT_preview_studio,
        BACKLOT_OT_stop_studio,
        VIEW3D_PT_backlot_export,
    )
    _CLASSES = classes

    def register() -> None:
        bpy.types.Scene.backlot_export_dir = bpy.props.StringProperty(
            name="Export Directory",
            description="Target directory for Backlot manifest.toml export and Studio nudge sync",
            subtype="DIR_PATH",
            default="",
        )
        for cls in classes:
            bpy.utils.register_class(cls)
        bpy.types.TOPBAR_MT_file_export.append(menu_func_export)

    def unregister() -> None:
        _stop_studio_process()
        try:
            bpy.types.TOPBAR_MT_file_export.remove(menu_func_export)
        except Exception:
            pass
        for cls in reversed(classes):
            bpy.utils.unregister_class(cls)
        if hasattr(bpy.types.Scene, "backlot_export_dir"):
            del bpy.types.Scene.backlot_export_dir


def _build_demo_bsdf_bytes() -> bytes:
    """Build and verify a deterministic 16x16x16 sphere `.bsdf` v1 buffer (4,136 bytes)."""
    return bake_sdf_from_sampler(
        dims=(16, 16, 16),
        voxel_size_mm=10.0,
        origin_local=(-0.08, -0.08, -0.08),
        parent_bone_id=0,
        sampler_fn=lambda p: math.sqrt(p[0] * p[0] + p[1] * p[1] + p[2] * p[2]) - 0.05,
    )


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="Backlot Blender-to-manifest.toml exporter")
    parser.add_argument("--demo-export", type=Path, help="Write a validated demo pack to OUT_DIR")
    parser.add_argument("--convert-bvh", type=Path, help="Convert a BVH file into a verified .bclip + starter manifest.toml")
    parser.add_argument("--out", type=Path, default=None, help="Output directory for --convert-bvh")
    parser.add_argument("--test-bsdf", action="store_true", help="Run standalone .bsdf v1 serialization & verification checks")
    parser.add_argument("--lint", action="store_true", help="Run backlot-cli lint automatically after export")
    parser.add_argument("--lint-bin", type=str, default=None, help="Optional path to backlot-cli binary")
    args = parser.parse_args(argv)

    if args.convert_bvh:
        out_dir = args.out if args.out is not None else args.convert_bvh.parent / f"{args.convert_bvh.stem}_pack"
        bclip_path, manifest_path, info = convert_bvh_file_to_pack(args.convert_bvh, out_dir)
        print(
            f"[backlot-export] converted {args.convert_bvh} -> {bclip_path} "
            f"({info['bone_count']} bones, {info['frame_count']} frames @ {info['fps']} fps, "
            f"checksum={info['checksum_fnv1a64']:#018x})"
        )
        print(f"[backlot-export] wrote {manifest_path}")
        if args.lint or args.lint_bin:
            ok, output = run_backlot_lint(manifest_path, args.lint_bin)
            print(output)
            return 0 if ok else 1
        return 0

    if args.test_bsdf:
        bsdf_bytes = _build_demo_bsdf_bytes()
        info = verify_bsdf_bytes(bsdf_bytes)
        assert info["byte_size"] == 4136, f"Expected 4136 bytes, got {info['byte_size']}"
        print(
            f"[backlot-export] bsdf self-test OK: {info['dims']} -> {info['byte_size']} bytes, "
            f"checksum={info['checksum_fnv1a64']:#018x}"
        )
        if not args.demo_export:
            return 0

    if args.demo_export:
        manifest_path, report_path = write_export_bundle(build_demo_scene(), args.demo_export)
        bsdf_path = args.demo_export / "sdfs" / "demo_sphere.bsdf"
        bsdf_path.parent.mkdir(parents=True, exist_ok=True)
        bsdf_bytes = _build_demo_bsdf_bytes()
        bsdf_info = verify_bsdf_bytes(bsdf_bytes)
        bsdf_path.write_bytes(bsdf_bytes)
        print(f"[backlot-export] wrote {manifest_path}")
        print(f"[backlot-export] wrote {report_path}")
        print(f"[backlot-export] wrote {bsdf_path} ({bsdf_info['byte_size']} bytes, verified)")
        if args.lint or args.lint_bin:
            ok, output = run_backlot_lint(manifest_path, args.lint_bin)
            print(output)
            return 0 if ok else 1
        return 0

    parser.print_help()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
