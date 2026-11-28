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
import webbrowser
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Dict, Iterable, List, Optional, Tuple

bl_info = {
    "name": "Backlot Scene Pack Exporter",
    "author": "Backlot Framework",
    "version": (0, 3, 0),
    "blender": (4, 0, 0),
    "location": "View3D > Sidebar > Backlot & File > Export",
    "description": "Export multi-actor Blender animations, IK weight curves, and root motion to Backlot manifest.toml",
    "category": "Import-Export",
}

VALID_POSTURES = {"standing", "kneeling", "seated", "prone", "wall", "elevated"}
VALID_LIMBS = {"left_hand", "right_hand", "left_foot", "right_foot"}
VALID_WINDOWS = {"hit", "parry", "branch_input"}
VALID_KEYFRAMES = {"audio_cue", "prop_attach", "variation_swap", "euphoria_pulse"}
VALID_MOVE_SPEEDS = {"walk", "jog", "sprint"}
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


@dataclass
class RootMotionMetrics:
    bone: str = "SKEL_ROOT"
    displacement_m: List[float] = field(default_factory=lambda: [0.0, 0.0, 0.0])
    horizontal_distance_m: float = 0.0
    avg_speed_mps: float = 0.0
    peak_speed_mps: float = 0.0
    yaw_delta_deg: float = 0.0


@dataclass
class NodeData:
    id: str
    start_frame: int
    end_frame: int
    duration_sec: float
    looping: bool = False
    posture_in: str = "standing"
    posture_out: str = "standing"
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
_BCLIP_HEADER_STRUCT = struct.Struct("<4sHHHHHIHIQ")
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
    if not (0 <= len(clip.tracks) <= 256):
        raise ValueError(f"bclip bone_count out of range [0, 256]: {len(clip.tracks)}")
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
    for node in data.nodes:
        if node.duration_sec <= 0.0:
            errors.append(f"Node '{node.id}' has non-positive duration {node.duration_sec}")
        if node.posture_in not in VALID_POSTURES or node.posture_out not in VALID_POSTURES:
            errors.append(
                f"Node '{node.id}' has invalid posture ({node.posture_in} -> {node.posture_out})"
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
    ]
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
            param_str = ", ".join(f"{k} = {_toml_val(v)}" for k, v in kf.params.items())
            lines.extend([
                "  [[scenes.nodes.keyframes]]",
                f"  time_sec = {kf.time_sec:.3f}",
                f"  kind = {_toml_str(kf.kind)}",
                f"  role = {_toml_str(kf.role)}",
                f"  params = {{ {param_str} }}",
                "",
            ])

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
        "bclips": written_bclips,
        "nodes": [
            {
                "id": n.id,
                "start_frame": n.start_frame,
                "end_frame": n.end_frame,
                "duration_sec": round(n.duration_sec, 4),
                "posture": f"{n.posture_in} -> {n.posture_out}",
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
    frame_count = max(1, node.end_frame - node.start_frame + 1)
    duration_ms = max(1, int(round(node.duration_sec * 1000.0)))
    is_initiator = role_slot == "initiator"
    sign = 1.0 if is_initiator else -1.0

    pelvis_t: List[Tuple[float, float, float]] = []
    pelvis_r: List[Tuple[float, float, float, float]] = []
    spine3_r: List[Tuple[float, float, float, float]] = []
    head_r: List[Tuple[float, float, float, float]] = []
    lhand_t: List[Tuple[float, float, float]] = []
    lhand_r: List[Tuple[float, float, float, float]] = []
    rhand_t: List[Tuple[float, float, float]] = []
    rhand_r: List[Tuple[float, float, float, float]] = []

    rm_metrics = node.root_motion.get(role_slot, RootMotionMetrics())
    root_motion_frames: List[Tuple[float, float, float, float]] = []
    prev_disp = (0.0, 0.0, 0.0, 0.0)

    denom = float(max(1, frame_count - 1))
    for i in range(frame_count):
        u = i / denom
        ease = 0.5 - 0.5 * math.cos(math.pi * u)
        wave = math.sin(2.0 * math.pi * u)

        pelvis_t.append((0.0, 0.02 * sign * ease, 0.94 + 0.025 * wave))
        pelvis_r.append(_euler_xyz_to_quat(0.06 * sign * ease, 0.02 * wave, 0.04 * sign * ease))
        spine3_r.append(_euler_xyz_to_quat(0.14 * sign * ease, 0.0, -0.08 * sign * ease))
        head_r.append(_euler_xyz_to_quat(-0.08 * sign * ease, 0.03 * wave, 0.05 * sign * ease))

        lhand_t.append((-0.24, -0.32 * ease if is_initiator else -0.18, 1.32 + 0.05 * wave))
        lhand_r.append(_euler_xyz_to_quat(0.35 * ease, -0.15 * sign, 0.1 * wave))
        rhand_t.append((0.22, -0.45 * ease if is_initiator else -0.15, 1.38 + 0.08 * ease))
        rhand_r.append(_euler_xyz_to_quat(0.45 * ease, 0.20 * sign, -0.1 * wave))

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
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_L_Hand"], translations=lhand_t, rotations=lhand_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_R_Hand"], translations=rhand_t, rotations=rhand_r),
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


def _extract_bclips_for_node(
    scene: Any,
    armatures_by_role: Dict[str, Any],
    node: NodeData,
    fps: int,
    root_bone_name: str = "SKEL_ROOT",
) -> Dict[str, BclipData]:
    """Sample local canonical bone transforms, SKEL_ROOT deltas, and markers into BclipData."""
    if not armatures_by_role:
        return {}

    frames = list(range(node.start_frame, max(node.start_frame, node.end_frame) + 1))
    frame_count = len(frames)
    duration_ms = max(1, int(round(node.duration_sec * 1000.0)))

    present_bones: Dict[str, List[str]] = {}
    trans_samples: Dict[str, Dict[str, List[Tuple[float, float, float]]]] = {}
    rot_samples: Dict[str, Dict[str, List[Tuple[float, float, float, float]]]] = {}
    root_world: Dict[str, List[Tuple[Tuple[float, float, float], float]]] = {}

    for slot, arm_obj in armatures_by_role.items():
        bones_present = [name for name in RAGE9_BIPED_V1_BONE_IDS if name in arm_obj.data.bones]
        present_bones[slot] = bones_present
        trans_samples[slot] = {b: [] for b in bones_present}
        rot_samples[slot] = {b: [] for b in bones_present}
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

                for bone_name in present_bones[slot]:
                    pbone = pose_bones.bones.get(bone_name) if pose_bones is not None else None
                    if pbone is not None:
                        local_mat = (
                            pbone.parent.matrix.inverted() @ pbone.matrix
                            if pbone.parent is not None
                            else pbone.matrix
                        )
                        loc = local_mat.to_translation()
                        quat = local_mat.to_quaternion().normalized()
                        trans_samples[slot][bone_name].append((float(loc.x), float(loc.y), float(loc.z)))
                        rot_samples[slot][bone_name].append((float(quat.x), float(quat.y), float(quat.z), float(quat.w)))
                    else:
                        trans_samples[slot][bone_name].append((0.0, 0.0, 0.0))
                        rot_samples[slot][bone_name].append((0.0, 0.0, 0.0, 1.0))
    finally:
        scene.frame_set(orig_frame)

    clips: Dict[str, BclipData] = {}
    for slot in armatures_by_role:
        tracks = [
            BclipBoneTrack(
                bone_id=RAGE9_BIPED_V1_BONE_IDS[bone_name],
                translations=trans_samples[slot][bone_name],
                rotations=rot_samples[slot][bone_name],
            )
            for bone_name in present_bones[slot]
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


def extract_from_blender_scene(scene: Any) -> SceneExportData:
    """Extract Backlot roles, timeline markers, IKPIN_* curves, and SKEL_ROOT motion from Blender."""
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

    # Parse `kf:<kind>:<role>:<k=v,...>` markers into matching nodes.
    for m in markers:
        if m.name.startswith("kf:"):
            parts = m.name.split(":", 3)
            if len(parts) == 4 and parts[1] in VALID_KEYFRAMES:
                for node in nodes:
                    if node.start_frame <= m.frame <= node.end_frame:
                        node.keyframes.append(
                            KeyframeData(
                                time_sec=(m.frame - node.start_frame) / float(fps),
                                kind=parts[1],
                                role=parts[2],
                                params=_parse_kv_params(parts[3]),
                            )
                        )
                        break

    # Extract `IKPIN_<src>_<limb>_to_<dst>_<bone>` empties with animated `backlot_weight` curves.
    pin_re = re.compile(r"^IKPIN_([a-z0-9_]+)_(left_hand|right_hand|left_foot|right_foot)_to_([a-z0-9_]+)_(.+)$")
    for obj in scene.objects:
        if obj.type != "EMPTY":
            continue
        match = pin_re.match(obj.name)
        if not match:
            continue
        src_role, limb, dst_role, dst_bone = match.groups()
        off = [float(obj.location.x), float(obj.location.y), float(obj.location.z)]
        for node in nodes:
            curve = _sample_ik_weight_curve(obj, node.start_frame, node.end_frame, fps, node.duration_sec)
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
        capture_radius_m=capture_radius,
        move_speed=str(scene.get("backlot_move_speed", "walk")),
        max_slope_deg=float(scene.get("backlot_max_slope_deg", 15.0)),
        visibility_tags=_parse_csv_list(scene.get("backlot_visibility_tags"), []),
        allowed_anchors=_parse_csv_list(scene.get("backlot_allowed_anchors"), ["open_ground"]),
    )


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


if bpy is not None:

    def _get_addon_prefs(context: Any) -> Any:
        addons = getattr(getattr(context, "preferences", None), "addons", None)
        if addons is None:
            return None
        addon = addons.get(__name__)
        return getattr(addon, "preferences", None) if addon is not None else None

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

    class EXPORT_SCENE_OT_backlot_pack(bpy.types.Operator):
        bl_idname = "export_scene.backlot_pack"
        bl_label = "Export Backlot Scene Pack (manifest.toml)"
        bl_description = "Export roles, timeline markers, IK weight curves, and root motion to manifest.toml"
        directory: bpy.props.StringProperty(subtype="DIR_PATH")  # type: ignore

        def execute(self, context: Any) -> set:
            global _LAST_EXPORT_DIR
            try:
                out_dir = Path(bpy.path.abspath(self.directory)) if self.directory else Path(tempfile.gettempdir()) / "backlot-export"
                data = extract_from_blender_scene(context.scene)
                manifest_path, _ = write_export_bundle(data, out_dir)
                _LAST_EXPORT_DIR = str(out_dir)
                prefs = _get_addon_prefs(context)
                cli_override = getattr(prefs, "backlot_cli_path", None) or None
                ok, msg = run_backlot_lint(manifest_path, cli_override)
                self.report({"INFO" if ok else "WARNING"}, f"Exported {manifest_path} ({msg[:140]})")
                return {"FINISHED"}
            except Exception as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}

        def invoke(self, context: Any, _event: Any) -> set:
            context.window_manager.fileselect_add(self)
            return {"RUNNING_MODAL"}

    class BACKLOT_OT_preview_studio(bpy.types.Operator):
        bl_idname = "backlot.preview_studio"
        bl_label = "Preview in Backlot Studio"
        bl_description = "Export current scene, lint it, and launch Backlot Live Studio in your browser"
        open_browser: bpy.props.BoolProperty(default=True)  # type: ignore

        def execute(self, context: Any) -> set:
            global _STUDIO_PROC, _STUDIO_PORT, _LAST_EXPORT_DIR
            try:
                prefs = _get_addon_prefs(context)
                cli_override = getattr(prefs, "backlot_cli_path", None) or None
                port = int(getattr(prefs, "studio_port", 7878))
                cli_bin = discover_backlot_cli(cli_override)
                if not cli_bin:
                    self.report({"ERROR"}, "backlot-cli not found; build it (`cargo build -p backlot-cli`) or set path in Add-on Preferences")
                    return {"CANCELLED"}

                out_dir = Path(_LAST_EXPORT_DIR) if _LAST_EXPORT_DIR else (Path(tempfile.gettempdir()) / "backlot-studio-preview")
                data = extract_from_blender_scene(context.scene)
                manifest_path, _ = write_export_bundle(data, out_dir)
                _LAST_EXPORT_DIR = str(out_dir)

                ok, lint_msg = run_backlot_lint(manifest_path, cli_bin)
                if not ok:
                    self.report({"WARNING"}, f"Lint failed before Studio launch: {lint_msg[:140]}")
                    return {"CANCELLED"}

                _stop_studio_process()
                _STUDIO_PORT = port
                _STUDIO_PROC = subprocess.Popen(
                    [cli_bin, "studio", "--pack", str(manifest_path), "--port", str(port)],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
                time.sleep(0.25)
                url = f"http://127.0.0.1:{port}"
                if self.open_browser:
                    webbrowser.open(url)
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

    class VIEW3D_PT_backlot_panel(bpy.types.Panel):
        bl_label = "Backlot Exporter"
        bl_idname = "VIEW3D_PT_backlot_panel"
        bl_space_type = "VIEW_3D"
        bl_region_type = "UI"
        bl_category = "Backlot"

        def draw(self, context: Any) -> None:
            layout = self.layout
            scene = context.scene
            role_count = sum(1 for o in scene.objects if o.type == "ARMATURE" and "backlot_role" in o)
            pin_count = sum(1 for o in scene.objects if o.type == "EMPTY" and o.name.startswith("IKPIN_"))
            node_count = sum(1 for m in scene.timeline_markers if m.name.startswith("node:"))
            win_count = sum(1 for m in scene.timeline_markers if m.name.startswith("win:"))

            box = layout.box()
            box.label(text=f"Roles: {role_count}  |  Nodes: {node_count}", icon="ARMATURE_DATA")
            box.label(text=f"IK Pins: {pin_count}  |  Win Markers: {win_count}", icon="CONSTRAINT")
            box.label(text=f"FPS: {scene.render.fps}  |  Scale: {scene.unit_settings.scale_length:.2f}m")

            layout.separator()
            layout.operator("export_scene.backlot_pack", text="Export & Lint Pack", icon="EXPORT")
            layout.operator("backlot.preview_studio", text="Preview in Backlot Studio", icon="PLAY")
            if _STUDIO_PROC is not None and _STUDIO_PROC.poll() is None:
                layout.operator("backlot.stop_studio", text=f"Stop Studio (:{_STUDIO_PORT})", icon="CANCEL")

    def menu_func_export(self: Any, _context: Any) -> None:
        self.layout.operator(EXPORT_SCENE_OT_backlot_pack.bl_idname, text="Backlot Scene Pack (manifest.toml)")

    _CLASSES = (
        BacklotAddonPreferences,
        EXPORT_SCENE_OT_backlot_pack,
        BACKLOT_OT_preview_studio,
        BACKLOT_OT_stop_studio,
        VIEW3D_PT_backlot_panel,
    )

    def register() -> None:
        for cls in _CLASSES:
            bpy.utils.register_class(cls)
        bpy.types.TOPBAR_MT_file_export.append(menu_func_export)

    def unregister() -> None:
        _stop_studio_process()
        try:
            bpy.types.TOPBAR_MT_file_export.remove(menu_func_export)
        except Exception:
            pass
        for cls in reversed(_CLASSES):
            bpy.utils.unregister_class(cls)


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="Backlot Blender-to-manifest.toml exporter")
    parser.add_argument("--demo-export", type=Path, help="Write a validated demo pack to OUT_DIR")
    parser.add_argument("--lint", action="store_true", help="Run backlot-cli lint automatically after export")
    parser.add_argument("--lint-bin", type=str, default=None, help="Optional path to backlot-cli binary")
    args = parser.parse_args(argv)

    if args.demo_export:
        manifest_path, report_path = write_export_bundle(build_demo_scene(), args.demo_export)
        print(f"[backlot-export] wrote {manifest_path}")
        print(f"[backlot-export] wrote {report_path}")
        if args.lint or args.lint_bin:
            ok, output = run_backlot_lint(manifest_path, args.lint_bin)
            print(output)
            return 0 if ok else 1
        return 0

    parser.print_help()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
