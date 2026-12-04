#!/usr/bin/env python3
"""
Backlot Blender 5.3 Headless Visual QA & Deformation Verification Suite.

Verifies end-to-end Tier 1 anatomical body rigs, drop-in body pack exports,
and Tier 1 (helper-bone) vs Tier 2 (vanilla-mesh GPU deform field) corridor
penetration physics across three automated stages:

1. `stage_body_rig_audit`:
   - Builds stylized dual mannequin + 46-bone Tier 1 rig + geodesic 4-bone weights.
   - Audits all 46 bones (22 canonical `rage9_biped_v1` + 24 helpers), weight
     normalization (`unweighted == 0`, `max_influences <= 4`, `max_norm_error < 1e-5`),
     and active vertex ownership across all 24 helper bones.
   - Runs a 30-frame Rig Calibration Stress Dance exercising every helper zone,
     verifying depsgraph-evaluated meshes have zero NaN/Inf and `max_edge_stretch_ratio < 3.0`.
   - Exports a drop-in Tier 1 Body Pack (`body_profile.toml`, `sdfs/head_oral.bsdf`,
     `sdfs/pelvis_corridor.bsdf`) and validates TOML + `.bsdf` checksums.
   - Renders `rig_audit_turntable.mp4` + `rig_audit_keyframes.png`.

2. `stage_mouth_corridor`:
   - Loads `<traces_dir>/mouth_corridor_trace.json` from `backlot-cli physics-test --export-blender-traces`.
   - Left Lane (`X = -0.45 m`): Tier 1 46-bone rig driven by `target_bone_deltas` + probe cylinder.
   - Right Lane (`X = +0.45 m`): Tier 2 22-bone vanilla mesh (ZERO helpers) deformed per-frame
     by an exact 1:1 NumPy mirror of `crates/backlot-stage/src/deform_field.rs` /
     `backlot_tier2_deform.hlsl` driven by real Rust `deform_fields`, tinted with a
     displacement heat map (`0..15 mm`).
   - Renders `mouth_wide_comparison.mp4`, `mouth_side_profile.mp4`, `mouth_closeup.mp4`,
     and `mouth_keyframes.png`, and logs evaluated-mesh metrics to `blender_qa_report.json`.

3. `stage_pelvis_corridor`:
   - Loads `<traces_dir>/pelvis_corridor_trace.json`.
   - Left Lane (`X = -0.55 m`): Tier 1 rigged Receiver + translucent Initiator pair with
     3-segment flexible probe chain (`AUX_genital_01..03`) conforming inside the curved canal.
   - Right Lane (`X = +0.55 m`): Tier 2 22-bone vanilla mesh deformed per-frame by exact
     `deform_fields` + matching 3-segment probe-chain capsule visualization.
   - Renders `pelvis_wide_comparison.mp4`, `pelvis_side_profile.mp4`, `pelvis_closeup.mp4`
     (with translucent cutaway outer shell on target so internal probe conformance AND
     belly/glute deformation are simultaneously visible), and `pelvis_keyframes.png`.

Usage (Headless Blender 5.3):
    "C:\\Program Files\\Blender Foundation\\Blender 5.3\\blender.exe" --background ^
        --python tools/blender/verify_body_rig_and_corridors.py -- ^
        --traces-dir <DIR> --out-dir <OUT_DIR> --res 640x480 --frame-step 2 --fps 15
"""

from __future__ import annotations

import argparse
import json
import math
import os
import sys
import tempfile
import time
import tomllib
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable, Dict, Iterable, List, Optional, Sequence, Tuple

import numpy as np

THIS_DIR = Path(__file__).resolve().parent
if str(THIS_DIR) not in sys.path:
    sys.path.insert(0, str(THIS_DIR))

import backlot_body_kit as kit  # noqa: E402

try:
    import bpy  # type: ignore
    import bmesh  # type: ignore
    from mathutils import Euler, Matrix, Quaternion, Vector  # type: ignore
except ImportError:
    bpy = None  # type: ignore
    bmesh = None  # type: ignore
    Euler = None  # type: ignore
    Matrix = None  # type: ignore
    Quaternion = None  # type: ignore
    Vector = None  # type: ignore

HAS_BPY = bpy is not None


# ---------------------------------------------------------------------------
# Exact Mirror of `crates/backlot-stage/src/deform_field.rs` &
# `crates/backlot-native/shaders/backlot_tier2_deform.hlsl`
# ---------------------------------------------------------------------------
MAX_DEFORM_ACTORS = 8
MAX_DEFORM_PRIMITIVES_PER_ACTOR = 24
MAX_TOTAL_DEFORM_PRIMITIVES = MAX_DEFORM_ACTORS * MAX_DEFORM_PRIMITIVES_PER_ACTOR
MAX_VERTEX_DISPLACEMENT_M = 0.065
DEFORM_NORMAL_EPS_M = 0.002
MIN_DEFORM_RADIUS_M = 1e-4

DEFORM_REGION_HEAD_FACE = 1 << 0
DEFORM_REGION_TORSO_CHEST = 1 << 1
DEFORM_REGION_BELLY = 1 << 2
DEFORM_REGION_PELVIS_LOWER = 1 << 3
DEFORM_REGION_LIMB = 1 << 4
DEFORM_REGION_ALL = 0xFFFFFFFF

DEFORM_FLAG_VOLUME_PRESERVE = 1 << 0
DEFORM_FLAG_MICRO_SURFACE_ONLY = 1 << 1

DEFORM_KIND_INDENT = 0
DEFORM_KIND_CORRIDOR_BULGE = 1
DEFORM_KIND_SURFACE_DRAG = 2
DEFORM_KIND_SQUASH_VOLUME = 3
DEFORM_KIND_RADIAL_STRETCH = 4

_DEFORM_KIND_STR_MAP: Dict[str, int] = {
    "0": DEFORM_KIND_INDENT,
    "indent": DEFORM_KIND_INDENT,
    "1": DEFORM_KIND_CORRIDOR_BULGE,
    "corridorbulge": DEFORM_KIND_CORRIDOR_BULGE,
    "corridor_bulge": DEFORM_KIND_CORRIDOR_BULGE,
    "2": DEFORM_KIND_SURFACE_DRAG,
    "surfacedrag": DEFORM_KIND_SURFACE_DRAG,
    "surface_drag": DEFORM_KIND_SURFACE_DRAG,
    "3": DEFORM_KIND_SQUASH_VOLUME,
    "squashvolume": DEFORM_KIND_SQUASH_VOLUME,
    "squash_volume": DEFORM_KIND_SQUASH_VOLUME,
    "4": DEFORM_KIND_RADIAL_STRETCH,
    "radialstretch": DEFORM_KIND_RADIAL_STRETCH,
    "radial_stretch": DEFORM_KIND_RADIAL_STRETCH,
}


def parse_deform_kind(raw: Any) -> int:
    if isinstance(raw, (int, np.integer)):
        iv = int(raw)
        return iv if 0 <= iv <= 4 else DEFORM_KIND_INDENT
    if isinstance(raw, str):
        key = raw.strip().lower().replace("-", "_")
        if key in _DEFORM_KIND_STR_MAP:
            return _DEFORM_KIND_STR_MAP[key]
        key_compact = key.replace("_", "")
        if key_compact in _DEFORM_KIND_STR_MAP:
            return _DEFORM_KIND_STR_MAP[key_compact]
    return DEFORM_KIND_INDENT


def _f32_finite(val: Any, fallback: float) -> float:
    try:
        fv = float(val)
        return fv if math.isfinite(fv) else fallback
    except (TypeError, ValueError):
        return fallback


def _sanitize_vec3_clamped(
    raw: Any,
    fallback: Tuple[float, float, float],
    max_abs: float,
) -> Tuple[float, float, float]:
    if not isinstance(raw, (list, tuple, np.ndarray)) or len(raw) < 3:
        return fallback
    out = []
    for i in range(3):
        v = _f32_finite(raw[i], fallback[i])
        if v < -max_abs:
            v = -max_abs
        elif v > max_abs:
            v = max_abs
        out.append(v)
    return (out[0], out[1], out[2])


def _safe_normalize_vec3(
    v: Tuple[float, float, float],
    fallback: Tuple[float, float, float],
) -> Tuple[float, float, float]:
    if all(math.isfinite(c) for c in v):
        lsq = v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
        if lsq > 1e-10:
            inv = 1.0 / math.sqrt(lsq)
            return (v[0] * inv, v[1] * inv, v[2] * inv)
    return fallback


@dataclass(frozen=True)
class DeformFieldPod:
    """Exact Python mirror of Rust `backlot_stage::deform_field::DeformFieldPod`."""

    center_world: Tuple[float, float, float] = (0.0, 0.0, 0.0)
    radius_m: float = 0.05
    axis_world: Tuple[float, float, float] = (0.0, 1.0, 0.0)
    strength_m: float = 0.0
    aux_vec: Tuple[float, float, float] = (0.0, 0.0, 0.0)
    falloff_pow: float = 2.0
    kind: int = DEFORM_KIND_INDENT
    actor_slot: int = 0
    region_mask: int = DEFORM_REGION_ALL
    flags: int = 0

    @classmethod
    def from_dict(
        cls,
        raw: Dict[str, Any],
        world_offset: Tuple[float, float, float] = (0.0, 0.0, 0.0),
    ) -> "DeformFieldPod":
        center = _sanitize_vec3_clamped(raw.get("center_world", (0.0, 0.0, 0.0)), (0.0, 0.0, 0.0), 1_000_000.0)
        center = (center[0] + world_offset[0], center[1] + world_offset[1], center[2] + world_offset[2])
        radius_m = _f32_finite(raw.get("radius_m", 0.05), 0.05)
        radius_m = max(MIN_DEFORM_RADIUS_M, min(2.0, radius_m))
        axis_raw = _sanitize_vec3_clamped(raw.get("axis_world", (0.0, 1.0, 0.0)), (0.0, 1.0, 0.0), 1_000_000.0)
        axis = _safe_normalize_vec3(axis_raw, (0.0, 1.0, 0.0))
        strength_m = _f32_finite(raw.get("strength_m", 0.0), 0.0)
        strength_m = max(-MAX_VERTEX_DISPLACEMENT_M, min(MAX_VERTEX_DISPLACEMENT_M, strength_m))
        falloff_pow = _f32_finite(raw.get("falloff_pow", 2.0), 2.0)
        falloff_pow = max(0.5, min(8.0, falloff_pow))
        kind = parse_deform_kind(raw.get("kind", 0))
        aux_raw = _sanitize_vec3_clamped(raw.get("aux_vec", (0.0, 0.0, 0.0)), (0.0, 0.0, 0.0), 100.0)
        if kind == DEFORM_KIND_RADIAL_STRETCH:
            aux_vec = (max(0.0, min(radius_m * 0.85, aux_raw[0])), aux_raw[1], aux_raw[2])
        elif kind == DEFORM_KIND_SURFACE_DRAG:
            aux_vec = _safe_normalize_vec3(aux_raw, axis)
        else:
            aux_vec = aux_raw
        actor_slot = int(raw.get("actor_slot", 0) or 0)
        region_mask = int(raw.get("region_mask", DEFORM_REGION_ALL) or 0)
        if region_mask == 0:
            region_mask = DEFORM_REGION_ALL
        flags = int(raw.get("flags", 0) or 0)
        return cls(
            center_world=center,
            radius_m=radius_m,
            axis_world=axis,
            strength_m=strength_m,
            aux_vec=aux_vec,
            falloff_pow=falloff_pow,
            kind=kind,
            actor_slot=actor_slot,
            region_mask=region_mask,
            flags=flags,
        )

    def sanitized(self) -> "DeformFieldPod":
        return DeformFieldPod.from_dict(
            {
                "center_world": self.center_world,
                "radius_m": self.radius_m,
                "axis_world": self.axis_world,
                "strength_m": self.strength_m,
                "aux_vec": self.aux_vec,
                "falloff_pow": self.falloff_pow,
                "kind": self.kind,
                "actor_slot": self.actor_slot,
                "region_mask": self.region_mask,
                "flags": self.flags,
            }
        )


def deform_falloff_c2(dist_norm: float, falloff_pow: float) -> float:
    """Exact scalar mirror of `backlot_stage::deform_field::deform_falloff_c2`."""
    if not math.isfinite(dist_norm) or dist_norm >= 1.0:
        return 0.0
    t = max(dist_norm, 0.0)
    u = 1.0 - t
    p = max(0.5, min(8.0, falloff_pow)) if math.isfinite(falloff_pow) else 2.0
    k = p + 2.0
    return (u ** k) * (1.0 + k * t)


def _deform_falloff_c2_np(dist_norm: np.ndarray, falloff_pow: float) -> np.ndarray:
    """Vectorized NumPy exact mirror of `deform_falloff_c2`."""
    p = max(0.5, min(8.0, falloff_pow)) if math.isfinite(falloff_pow) else 2.0
    k = p + 2.0
    valid = np.isfinite(dist_norm) & (dist_norm < 1.0)
    t = np.where(valid, np.maximum(dist_norm, 0.0), 1.0)
    u = 1.0 - t
    out = np.where(valid, np.power(u, k) * (1.0 + k * t), 0.0)
    return out.astype(np.float64, copy=False)


def _compute_radial_dir_np(rel: np.ndarray, axis: np.ndarray, normal: np.ndarray) -> np.ndarray:
    """Vectorized NumPy exact mirror of `compute_radial_dir(rel, axis, normal)`."""
    axial = np.sum(rel * axis, axis=-1, keepdims=True)
    radial_vec = rel - axis * axial
    radial_len_sq = np.sum(radial_vec * radial_vec, axis=-1, keepdims=True)
    has_radial = radial_len_sq > 1e-10

    n_perp = normal - axis * np.sum(normal * axis, axis=-1, keepdims=True)
    n_perp_sq = np.sum(n_perp * n_perp, axis=-1, keepdims=True)
    has_nperp = (~has_radial) & (n_perp_sq > 1e-10)

    safe_r_denom = np.where(has_radial, np.sqrt(np.maximum(radial_len_sq, 1e-20)), 1.0)
    safe_n_denom = np.where(has_nperp, np.sqrt(np.maximum(n_perp_sq, 1e-20)), 1.0)

    out = np.zeros_like(rel, dtype=np.float64)
    out = np.where(has_radial, radial_vec / safe_r_denom, out)
    out = np.where(has_nperp, n_perp / safe_n_denom, out)
    return out


def _evaluate_total_displacement_np(
    positions: np.ndarray,
    unit_normals: np.ndarray,
    primitives: Sequence[DeformFieldPod],
    actor_slot_filter: Optional[int],
    region_mask_filter: int,
    range_pad: float,
) -> Tuple[np.ndarray, np.ndarray]:
    """Vectorized NumPy exact mirror of `evaluate_total_displacement_cpu`."""
    n_verts = positions.shape[0]
    total_disp = np.zeros((n_verts, 3), dtype=np.float64)
    touched = np.zeros((n_verts,), dtype=bool)

    for raw_prim in list(primitives)[:MAX_TOTAL_DEFORM_PRIMITIVES]:
        prim = raw_prim.sanitized()
        if actor_slot_filter is not None and prim.actor_slot != actor_slot_filter:
            continue
        if region_mask_filter != 0 and (prim.region_mask & region_mask_filter) == 0:
            continue

        radius = max(prim.radius_m, MIN_DEFORM_RADIUS_M)
        strength = prim.strength_m
        if abs(strength) < 1e-7:
            continue

        center = np.array(prim.center_world, dtype=np.float64)
        axis = np.array(prim.axis_world, dtype=np.float64)
        rel = positions - center
        dist_sq = np.sum(rel * rel, axis=-1)
        padded_r = radius + range_pad
        in_pad = np.isfinite(dist_sq) & (dist_sq < (padded_r * padded_r))
        if not np.any(in_pad):
            continue

        touched |= in_pad
        idx = np.flatnonzero(in_pad)
        dist = np.sqrt(dist_sq[idx])
        in_r_local = dist < radius
        if not np.any(in_r_local):
            continue

        active_idx = idx[in_r_local]
        dist_a = dist[in_r_local]
        rel_a = rel[active_idx]
        nrm_a = unit_normals[active_idx]
        t = dist_a / radius
        w = _deform_falloff_c2_np(t, prim.falloff_pow)
        w_col = w[:, None]

        kind = prim.kind
        if kind == DEFORM_KIND_INDENT:
            disp = axis[None, :] * (strength * w_col)
            if (prim.flags & DEFORM_FLAG_VOLUME_PRESERVE) != 0:
                ring_w = (4.0 * t * (1.0 - t) * w)[:, None]
                radial_dir = _compute_radial_dir_np(rel_a, axis[None, :], nrm_a)
                disp = disp + radial_dir * (abs(strength) * 0.35 * ring_w)
        elif kind == DEFORM_KIND_CORRIDOR_BULGE:
            radial_dir = _compute_radial_dir_np(rel_a, axis[None, :], nrm_a)
            disp = radial_dir * (strength * w_col)
        elif kind == DEFORM_KIND_SURFACE_DRAG:
            drag_dir = np.array(_safe_normalize_vec3(prim.aux_vec, prim.axis_world), dtype=np.float64)
            disp = drag_dir[None, :] * (strength * w_col)
        elif kind == DEFORM_KIND_SQUASH_VOLUME:
            radial_dir = _compute_radial_dir_np(rel_a, axis[None, :], nrm_a)
            axial_norm = np.clip(np.sum(rel_a * axis[None, :], axis=-1) / radius, -1.0, 1.0)[:, None]
            radial_disp = radial_dir * (strength * w_col)
            axial_disp = axis[None, :] * (-0.5 * strength * w_col * axial_norm)
            disp = radial_disp + axial_disp
        elif kind == DEFORM_KIND_RADIAL_STRETCH:
            inner_r = max(0.0, min(radius * 0.85, prim.aux_vec[0]))
            if inner_r > 1e-5:
                denom = max(radius - inner_r, MIN_DEFORM_RADIUS_M)
                ring_t = (dist_a - inner_r) / denom
                w_outer = _deform_falloff_c2_np(ring_t, prim.falloff_pow)
                w_stretch = np.where(dist_a <= inner_r, 1.0, w_outer)[:, None]
            else:
                w_stretch = w_col
            radial_dir = _compute_radial_dir_np(rel_a, axis[None, :], nrm_a)
            disp = radial_dir * (strength * w_stretch)
        else:
            disp = np.zeros_like(rel_a)

        finite_mask = np.all(np.isfinite(disp), axis=-1, keepdims=True)
        disp = np.where(finite_mask, disp, 0.0)
        total_disp[active_idx] += disp

    disp_len_sq = np.sum(total_disp * total_disp, axis=-1, keepdims=True)
    max_sq = MAX_VERTEX_DISPLACEMENT_M * MAX_VERTEX_DISPLACEMENT_M
    over = (disp_len_sq > max_sq) & (disp_len_sq > 1e-12)
    scale = np.where(over, MAX_VERTEX_DISPLACEMENT_M / np.sqrt(np.maximum(disp_len_sq, 1e-20)), 1.0)
    total_disp = total_disp * scale
    total_disp = np.where(np.all(np.isfinite(total_disp), axis=-1, keepdims=True), total_disp, 0.0)
    return total_disp, touched


def evaluate_deform_mesh_numpy(
    positions: np.ndarray,
    normals: np.ndarray,
    primitives: Sequence[DeformFieldPod],
    actor_slot_filter: Optional[int] = None,
    region_mask_filter: int = 0,
) -> Tuple[np.ndarray, np.ndarray, np.ndarray]:
    """
    Exact vectorized NumPy mirror of `evaluate_deform_vertex_cpu_filtered` /
    `backlot_tier2_deform.hlsl::CSMain`.

    Returns `(out_positions, out_normals, disp_magnitudes_m)` in float64.
    """
    pos = np.asarray(positions, dtype=np.float64)
    nrm = np.asarray(normals, dtype=np.float64)
    if pos.ndim != 2 or pos.shape[1] != 3:
        raise ValueError(f"Expected (N, 3) positions array, got {pos.shape}")
    if nrm.shape != pos.shape:
        raise ValueError(f"Normals shape {nrm.shape} does not match positions {pos.shape}")

    safe_pos = np.where(np.isfinite(pos), np.clip(pos, -1_000_000.0, 1_000_000.0), 0.0)
    n_finite = np.all(np.isfinite(nrm), axis=-1, keepdims=True)
    n_lsq = np.sum(nrm * nrm, axis=-1, keepdims=True)
    n_ok = n_finite & (n_lsq > 1e-10)
    unit_n = np.where(
        n_ok,
        nrm / np.sqrt(np.where(n_ok, n_lsq, 1.0)),
        np.array([0.0, 0.0, 1.0], dtype=np.float64),
    )

    if not primitives:
        return safe_pos.copy(), unit_n.copy(), np.zeros((pos.shape[0],), dtype=np.float64)

    d0, touched = _evaluate_total_displacement_np(
        safe_pos,
        unit_n,
        primitives,
        actor_slot_filter=actor_slot_filter,
        region_mask_filter=region_mask_filter,
        range_pad=DEFORM_NORMAL_EPS_M * 2.0,
    )

    out_pos = safe_pos + d0
    out_normal = unit_n.copy()
    disp_mag = np.linalg.norm(d0, axis=-1)

    t_idx = np.flatnonzero(touched)
    if t_idx.size > 0:
        sp = safe_pos[t_idx]
        un = unit_n[t_idx]
        d0_t = d0[t_idx]

        # Deterministic right-handed orthonormal tangent frame (t1, t2, unit_n)
        use_z = np.abs(un[:, 2:3]) < 0.9
        up_hint = np.where(
            use_z,
            np.array([0.0, 0.0, 1.0], dtype=np.float64),
            np.array([1.0, 0.0, 0.0], dtype=np.float64),
        )
        t1_raw = np.cross(up_hint, un)
        t1_lsq = np.sum(t1_raw * t1_raw, axis=-1, keepdims=True)
        t1_ok = np.all(np.isfinite(t1_raw), axis=-1, keepdims=True) & (t1_lsq > 1e-10)
        t1 = np.where(
            t1_ok,
            t1_raw / np.sqrt(np.where(t1_ok, t1_lsq, 1.0)),
            np.array([1.0, 0.0, 0.0], dtype=np.float64),
        )
        t2 = np.cross(un, t1)

        d1, _ = _evaluate_total_displacement_np(
            sp + t1 * DEFORM_NORMAL_EPS_M,
            un,
            primitives,
            actor_slot_filter=actor_slot_filter,
            region_mask_filter=region_mask_filter,
            range_pad=0.0,
        )
        d2, _ = _evaluate_total_displacement_np(
            sp + t2 * DEFORM_NORMAL_EPS_M,
            un,
            primitives,
            actor_slot_filter=actor_slot_filter,
            region_mask_filter=region_mask_filter,
            range_pad=0.0,
        )

        e1 = t1 * DEFORM_NORMAL_EPS_M + (d1 - d0_t)
        e2 = t2 * DEFORM_NORMAL_EPS_M + (d2 - d0_t)
        raw_n = np.cross(e1, e2)
        raw_n_sq = np.sum(raw_n * raw_n, axis=-1, keepdims=True)
        dot_un = np.sum(raw_n * un, axis=-1, keepdims=True)
        ok_n = np.all(np.isfinite(raw_n), axis=-1, keepdims=True) & (raw_n_sq > 1e-14) & (dot_un > 0.0)
        perturbed = np.where(ok_n, raw_n / np.sqrt(np.where(ok_n, raw_n_sq, 1.0)), un)
        out_normal[t_idx] = perturbed

    return out_pos, out_normal, disp_mag


def evaluate_deform_vertex_cpu(
    pos: Sequence[float],
    normal: Sequence[float],
    primitives: Sequence[DeformFieldPod],
) -> Tuple[Tuple[float, float, float], Tuple[float, float, float]]:
    """Single-vertex convenience wrapper matching Rust `evaluate_deform_vertex_cpu`."""
    p_arr = np.array([pos], dtype=np.float64)
    n_arr = np.array([normal], dtype=np.float64)
    op, on, _ = evaluate_deform_mesh_numpy(p_arr, n_arr, primitives)
    return (
        (float(op[0, 0]), float(op[0, 1]), float(op[0, 2])),
        (float(on[0, 0]), float(on[0, 1]), float(on[0, 2])),
    )


def verify_deform_evaluator_parity() -> Dict[str, Any]:
    """Self-verify 1:1 mathematical parity against the exact Rust unit tests in `deform_field.rs`."""
    assert abs(deform_falloff_c2(0.0, 2.0) - 1.0) < 1e-9
    assert abs(deform_falloff_c2(0.5, 2.0) - 0.1875) < 1e-9
    assert deform_falloff_c2(1.0, 2.0) == 0.0
    assert deform_falloff_c2(float("nan"), 2.0) == 0.0

    # 1. Indent with volume preserve
    indent = DeformFieldPod(
        center_world=(0.0, 0.0, 0.0),
        radius_m=0.10,
        axis_world=(0.0, 0.0, -1.0),
        strength_m=0.020,
        kind=DEFORM_KIND_INDENT,
        flags=DEFORM_FLAG_VOLUME_PRESERVE,
    )
    p_c, n_c = evaluate_deform_vertex_cpu((0.0, 0.0, 0.0), (0.0, 0.0, 1.0), [indent])
    assert abs(p_c[2] + 0.020) < 1e-6 and n_c[2] > 0.99
    p_s, n_s = evaluate_deform_vertex_cpu((0.03, 0.0, 0.0), (0.0, 0.0, 1.0), [indent])
    assert p_s[2] < 0.0 and p_s[0] > 0.03 and n_s[0] < -0.02

    # 2. CorridorBulge
    bulge = DeformFieldPod(
        center_world=(0.0, 0.0, 0.0),
        radius_m=0.12,
        axis_world=(0.0, 1.0, 0.0),
        strength_m=0.022,
        kind=DEFORM_KIND_CORRIDOR_BULGE,
    )
    p_b, n_b = evaluate_deform_vertex_cpu((0.04, 0.02, 0.0), (1.0, 0.0, 0.0), [bulge])
    assert p_b[0] > 0.045 and n_b[0] > 0.0 and n_b[1] > 0.01

    # 3. SurfaceDrag
    drag = DeformFieldPod(
        center_world=(0.0, 0.0, 0.0),
        radius_m=0.10,
        axis_world=(0.0, 1.0, 0.0),
        strength_m=0.015,
        aux_vec=(0.0, 1.0, 0.0),
        kind=DEFORM_KIND_SURFACE_DRAG,
    )
    p_d, _ = evaluate_deform_vertex_cpu((0.02, 0.0, 0.0), (1.0, 0.0, 0.0), [drag])
    assert p_d[1] > 0.008 and abs(p_d[0] - 0.02) < 1e-6

    # 4. SquashVolume
    squash = DeformFieldPod(
        center_world=(0.0, 0.0, 0.0),
        radius_m=0.12,
        axis_world=(0.0, 1.0, 0.0),
        strength_m=0.020,
        kind=DEFORM_KIND_SQUASH_VOLUME,
        flags=DEFORM_FLAG_VOLUME_PRESERVE,
    )
    p_q, _ = evaluate_deform_vertex_cpu((0.03, 0.04, 0.0), (1.0, 0.0, 0.0), [squash])
    assert p_q[0] > 0.03 and p_q[1] < 0.04

    # 5. RadialStretch with inner_radius plateau
    stretch = DeformFieldPod(
        center_world=(0.0, 0.0, 0.0),
        radius_m=0.10,
        axis_world=(0.0, 1.0, 0.0),
        strength_m=0.016,
        aux_vec=(0.025, 0.0, 0.0),
        kind=DEFORM_KIND_RADIAL_STRETCH,
    )
    p_l, _ = evaluate_deform_vertex_cpu((0.010, 0.0, 0.0), (1.0, 0.0, 0.0), [stretch])
    assert abs((p_l[0] - 0.010) - 0.016) < 1e-6

    # 6. Displacement clamp at 65 mm
    stack = [
        DeformFieldPod(
            center_world=(0.0, 0.0, 0.0),
            radius_m=0.20,
            axis_world=(0.0, 0.0, -1.0),
            strength_m=0.060,
            kind=DEFORM_KIND_INDENT,
        )
        for _ in range(6)
    ]
    p_clamp, n_clamp = evaluate_deform_vertex_cpu((0.0, 0.0, 0.0), (0.0, 0.0, 1.0), stack)
    clamp_len = math.sqrt(sum(c * c for c in p_clamp))
    assert abs(clamp_len - MAX_VERTEX_DISPLACEMENT_M) < 1e-5
    assert abs(math.sqrt(sum(c * c for c in n_clamp)) - 1.0) < 1e-5

    return {
        "passed": True,
        "wendland_c2_half": round(deform_falloff_c2(0.5, 2.0), 6),
        "clamp_verified_mm": round(clamp_len * 1000.0, 3),
        "kernels_verified": 5,
    }


# ---------------------------------------------------------------------------
# Bone Name / Role / u16 ID Resolution & Canonical Coordinate Frame Mapping
# ---------------------------------------------------------------------------
CANONICAL_ORAL_ENTRY_WORLD = (0.0, -0.105, 1.656)
CANONICAL_ORAL_INWARD_AXIS = _safe_normalize_vec3((0.0, 1.0, -0.06), (0.0, 1.0, 0.0))
CANONICAL_PELVIS_ENTRY_WORLD = (0.0, -0.072, 0.916)
CANONICAL_PELVIS_INWARD_AXIS = _safe_normalize_vec3((0.0, 0.915, 0.404), (0.0, 1.0, 0.0))

_BONE_ALIASES: Dict[str, str] = {
    "facial_upperlipcenter": "FACIAL_lipUpper",
    "facial_lowerlipcenter": "FACIAL_lipLower",
    "facial_l_lipcorner": "FACIAL_lipCornerL",
    "facial_r_lipcorner": "FACIAL_lipCornerR",
    "facial_l_cheek": "FACIAL_cheekL",
    "facial_r_cheek": "FACIAL_cheekR",
    "facial_throat": "FACIAL_throatBulge",
    "fb_jaw": "FACIAL_jaw",
    "@role:face.jaw": "FACIAL_jaw",
    "@role:face.lip_upper": "FACIAL_lipUpper",
    "@role:face.lip_lower": "FACIAL_lipLower",
    "@role:face.lip_corner_l": "FACIAL_lipCornerL",
    "@role:face.lip_corner_r": "FACIAL_lipCornerR",
    "@role:face.cheek_l": "FACIAL_cheekL",
    "@role:face.cheek_r": "FACIAL_cheekR",
    "@role:face.throat": "FACIAL_throatBulge",
    "@role:aux.chest_l": "AUX_chest_L",
    "@role:aux.chest_r": "AUX_chest_R",
    "@role:aux.belly": "AUX_belly_lower",
    "@role:aux.belly_upper": "AUX_belly_upper",
    "@role:aux.belly_lower": "AUX_belly_lower",
    "@role:aux.glute_l": "AUX_glute_L",
    "@role:aux.glute_r": "AUX_glute_R",
    "@role:aux.pelvis_anterior": "AUX_pelvis_anterior",
    "@role:aux.pelvis_orifice_upper": "AUX_pelvis_orifice_upper",
    "@role:aux.pelvis_orifice_lower": "AUX_pelvis_orifice_lower",
    "@role:aux.pelvis_orifice_l": "AUX_pelvis_orifice_L",
    "@role:aux.pelvis_orifice_r": "AUX_pelvis_orifice_R",
    "@role:aux.pelvis_canal_01": "AUX_pelvis_canal_01",
    "@role:aux.pelvis_canal_02": "AUX_pelvis_canal_02",
    "@role:aux.genital_01": "AUX_genital_01",
    "@role:aux.genital_02": "AUX_genital_02",
    "@role:aux.genital_03": "AUX_genital_03",
}


def _build_bone_lookup(bone_names: Iterable[str]) -> Tuple[Dict[str, str], Dict[int, str]]:
    """Build case-insensitive name/alias/role -> bone_name AND u16 bone_id -> bone_name maps."""
    available = set(bone_names)
    str_map: Dict[str, str] = {}
    id_map: Dict[int, str] = {}

    for bname in available:
        str_map[bname.lower()] = bname
        id_map[kit.resolve_bone_id(bname)] = bname

    for hb in kit.TIER1_HELPER_BONE_SPEC:
        if hb.name in available:
            role_low = hb.role.lower()
            # Keep lower belly as default for `@role:aux.belly` if both exist
            if role_low not in str_map or hb.name == "AUX_belly_lower":
                str_map[role_low] = hb.name
            id_map.setdefault(kit.resolve_bone_id(hb.role), hb.name)

    for alias_low, canonical in _BONE_ALIASES.items():
        if canonical in available:
            str_map[alias_low] = canonical
            id_map.setdefault(kit.resolve_bone_id(alias_low), canonical)
            # Also hash exact-cased common variants from physics_test_cli.rs
            for variant in (
                alias_low,
                "FACIAL_upperLipCenter" if canonical == "FACIAL_lipUpper" else "",
                "FACIAL_lowerLipCenter" if canonical == "FACIAL_lipLower" else "",
                "FACIAL_L_Cheek" if canonical == "FACIAL_cheekL" else "",
                "FACIAL_R_Cheek" if canonical == "FACIAL_cheekR" else "",
                "FB_Jaw" if canonical == "FACIAL_jaw" else "",
            ):
                if variant:
                    id_map.setdefault(kit.resolve_bone_id(variant), canonical)

    return str_map, id_map


@dataclass
class BoneDelta:
    bone: str
    translation: Optional[Tuple[float, float, float]] = None  # meters
    rotation_xyzw: Optional[Tuple[float, float, float, float]] = None  # xyzw quat
    scale: Optional[Tuple[float, float, float]] = None
    weight: float = 1.0


def _euler_deg_to_xyzw(rx_deg: float, ry_deg: float, rz_deg: float) -> Tuple[float, float, float, float]:
    """XYZ Euler degrees -> (x, y, z, w) quaternion matching glam::Quat::from_euler(XYZ)."""
    hx = math.radians(rx_deg) * 0.5
    hy = math.radians(ry_deg) * 0.5
    hz = math.radians(rz_deg) * 0.5
    cx, sx = math.cos(hx), math.sin(hx)
    cy, sy = math.cos(hy), math.sin(hy)
    cz, sz = math.cos(hz), math.sin(hz)
    # q = qx * qy * qz
    w = cx * cy * cz - sx * sy * sz
    x = sx * cy * cz + cx * sy * sz
    y = cx * sy * cz - sx * cy * sz
    z = cx * cy * sz + sx * sy * cz
    n = math.sqrt(x * x + y * y + z * z + w * w)
    if n <= 1e-10:
        return (0.0, 0.0, 0.0, 1.0)
    return (x / n, y / n, z / n, w / n)


def _parse_bone_delta_entry(
    raw_key: Optional[str],
    val: Dict[str, Any],
    str_map: Dict[str, str],
    id_map: Dict[int, str],
) -> Optional[BoneDelta]:
    if not isinstance(val, dict):
        return None

    bname: Optional[str] = None
    cand_name = raw_key or val.get("bone") or val.get("bone_name") or val.get("name")
    if isinstance(cand_name, str) and cand_name.strip():
        bname = str_map.get(cand_name.strip().lower())
    if bname is None and "bone_id" in val and val["bone_id"] is not None:
        try:
            bname = id_map.get(int(val["bone_id"]))
        except (TypeError, ValueError):
            bname = None
    if bname is None:
        return None

    weight = _f32_finite(val.get("weight", 1.0), 1.0)
    if weight <= 1e-6:
        return None

    trans: Optional[Tuple[float, float, float]] = None
    for tk in ("pos_local", "local_translation", "translation", "pos_m", "delta_pos_m", "offset_m"):
        if tk in val and val[tk] is not None:
            trans = _sanitize_vec3_clamped(val[tk], (0.0, 0.0, 0.0), 5.0)
            break
    if trans is None:
        for tk_mm in ("pos_mm", "translation_mm", "offset_mm"):
            if tk_mm in val and val[tk_mm] is not None:
                mm = _sanitize_vec3_clamped(val[tk_mm], (0.0, 0.0, 0.0), 5000.0)
                trans = (mm[0] * 0.001, mm[1] * 0.001, mm[2] * 0.001)
                break

    rot_xyzw: Optional[Tuple[float, float, float, float]] = None
    for rk in ("local_rotation", "rotation", "rot_xyzw", "quat_xyzw"):
        if rk in val and val[rk] is not None:
            rq = val[rk]
            if isinstance(rq, (list, tuple)) and len(rq) >= 4:
                qx = _f32_finite(rq[0], 0.0)
                qy = _f32_finite(rq[1], 0.0)
                qz = _f32_finite(rq[2], 0.0)
                qw = _f32_finite(rq[3], 1.0)
                n = math.sqrt(qx * qx + qy * qy + qz * qz + qw * qw)
                if n > 1e-8:
                    rot_xyzw = (qx / n, qy / n, qz / n, qw / n)
            break
    if rot_xyzw is None:
        for ek in ("rot_euler_deg", "rot_deg", "euler_deg", "local_euler_deg"):
            if ek in val and val[ek] is not None:
                ev = _sanitize_vec3_clamped(val[ek], (0.0, 0.0, 0.0), 360.0)
                rot_xyzw = _euler_deg_to_xyzw(ev[0], ev[1], ev[2])
                break

    scale: Optional[Tuple[float, float, float]] = None
    for sk in ("local_scale", "scale"):
        if sk in val and val[sk] is not None:
            sv = _sanitize_vec3_clamped(val[sk], (1.0, 1.0, 1.0), 4.0)
            scale = (max(0.25, sv[0]), max(0.25, sv[1]), max(0.25, sv[2]))
            break

    return BoneDelta(
        bone=bname,
        translation=trans,
        rotation_xyzw=rot_xyzw,
        scale=scale,
        weight=weight,
    )


def parse_bone_delta_collection(
    raw: Any,
    str_map: Dict[str, str],
    id_map: Dict[int, str],
) -> List[BoneDelta]:
    out: List[BoneDelta] = []
    if isinstance(raw, dict):
        for k, v in raw.items():
            d = _parse_bone_delta_entry(str(k), v, str_map, id_map)
            if d is not None:
                out.append(d)
    elif isinstance(raw, list):
        for item in raw:
            if isinstance(item, dict):
                d = _parse_bone_delta_entry(None, item, str_map, id_map)
                if d is not None:
                    out.append(d)
    return out


# ---------------------------------------------------------------------------
# Trace Schema Normalization (handles real Rust traces + synthetic smoke traces)
# ---------------------------------------------------------------------------
@dataclass
class NormalizedCorridorFrame:
    frame_index: int
    time_sec: float
    corridor_entry_world: Tuple[float, float, float]
    corridor_inward_axis: Tuple[float, float, float]
    probe_base_world: Tuple[float, float, float]
    probe_tip_world: Tuple[float, float, float]
    probe_radius_m: float
    probe_segment_radii_m: List[float]
    depth_m: float
    normalized_depth: float
    entry_contact: bool
    radial_strain: float
    impact_impulse: float
    deep_bulge_factor: float
    stroke_drag_m: float
    follow_through_m: float
    radial_offset_m: Tuple[float, float]
    selected_corridor: Optional[str]
    expected_corridor: Optional[str]
    corridor_selection_matched: Optional[bool]
    target_bone_deltas: Any
    initiator_bone_deltas: Any
    deform_fields: List[DeformFieldPod]
    initiator_root_pos: Optional[Tuple[float, float, float]] = None
    initiator_root_rot_xyzw: Optional[Tuple[float, float, float, float]] = None
    corridor_spline_tip_world: Optional[Tuple[float, float, float]] = None


@dataclass
class NormalizedCorridorTrace:
    scenario: str
    fps: float
    frames: List[NormalizedCorridorFrame]
    trace_alignment_offset_m: Tuple[float, float, float]
    source_path: str
    is_synthetic: bool = False


def _extract_pos_rot(val: Any) -> Tuple[Optional[Tuple[float, float, float]], Optional[Tuple[float, float, float, float]]]:
    if isinstance(val, dict):
        pos = _sanitize_vec3_clamped(val["position"], (0.0, 0.0, 0.0), 1e6) if "position" in val else None
        rot = None
        if "rotation" in val and isinstance(val["rotation"], (list, tuple)) and len(val["rotation"]) >= 4:
            rq = val["rotation"]
            qx, qy, qz, qw = (_f32_finite(rq[0], 0.0), _f32_finite(rq[1], 0.0), _f32_finite(rq[2], 0.0), _f32_finite(rq[3], 1.0))
            n = math.sqrt(qx * qx + qy * qy + qz * qz + qw * qw)
            if n > 1e-8:
                rot = (qx / n, qy / n, qz / n, qw / n)
        return pos, rot
    if isinstance(val, (list, tuple)) and len(val) >= 3:
        return _sanitize_vec3_clamped(val, (0.0, 0.0, 0.0), 1e6), None
    return None, None


def _quat_rotate_vec(q_xyzw: Tuple[float, float, float, float], v: Tuple[float, float, float]) -> Tuple[float, float, float]:
    qx, qy, qz, qw = q_xyzw
    vx, vy, vz = v
    tx = 2.0 * (qy * vz - qz * vy)
    ty = 2.0 * (qz * vx - qx * vz)
    tz = 2.0 * (qx * vy - qy * vx)
    return (
        vx + qw * tx + (qy * tz - qz * ty),
        vy + qw * ty + (qz * tx - qx * tz),
        vz + qw * tz + (qx * ty - qy * tx),
    )


def _v_add(a: Tuple[float, float, float], b: Tuple[float, float, float]) -> Tuple[float, float, float]:
    return (a[0] + b[0], a[1] + b[1], a[2] + b[2])


def _v_sub(a: Tuple[float, float, float], b: Tuple[float, float, float]) -> Tuple[float, float, float]:
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def _v_scale(a: Tuple[float, float, float], s: float) -> Tuple[float, float, float]:
    return (a[0] * s, a[1] * s, a[2] * s)


def _v_len(a: Tuple[float, float, float]) -> float:
    return math.sqrt(a[0] * a[0] + a[1] * a[1] + a[2] * a[2])


def _v_dot(a: Tuple[float, float, float], b: Tuple[float, float, float]) -> float:
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def load_and_normalize_trace(
    raw_data: Any,
    scenario: str,
    source_path: str,
    is_synthetic: bool = False,
) -> NormalizedCorridorTrace:
    """Normalize a Rust JSON corridor trace into `NormalizedCorridorTrace`."""
    if isinstance(raw_data, list):
        top: Dict[str, Any] = {"frames": raw_data}
    elif isinstance(raw_data, dict):
        top = raw_data
    else:
        raise ValueError(f"Unsupported trace JSON root type {type(raw_data)} in {source_path}")

    raw_frames = top.get("frames") or top.get("ticks") or []
    if not raw_frames:
        raise ValueError(f"Trace {source_path} contains zero frames")

    fps = _f32_finite(top.get("fps") or top.get("sample_rate_hz") or 30.0, 30.0)
    if fps <= 0.0:
        fps = 30.0

    default_entry = CANONICAL_ORAL_ENTRY_WORLD if scenario == "mouth" else CANONICAL_PELVIS_ENTRY_WORLD
    default_axis = CANONICAL_ORAL_INWARD_AXIS if scenario == "mouth" else CANONICAL_PELVIS_INWARD_AXIS

    top_entry, top_entry_rot = _extract_pos_rot(
        top.get("corridor_entry_world") or top.get("corridor_world")
    )
    top_axis_raw = top.get("corridor_inward_axis") or top.get("inward_axis_world")
    if top_axis_raw is not None:
        top_axis = _safe_normalize_vec3(_sanitize_vec3_clamped(top_axis_raw, default_axis, 1e6), default_axis)
    elif top_entry_rot is not None:
        top_axis = _safe_normalize_vec3(_quat_rotate_vec(top_entry_rot, (0.0, 1.0, 0.0)), default_axis)
    else:
        top_axis = default_axis

    top_init_pos, top_init_rot = _extract_pos_rot(
        top.get("initiator_root_world") or top.get("initiator_world")
    )
    if top_init_pos is None and isinstance(top.get("initiator_actor"), dict):
        ia = top["initiator_actor"]
        top_init_pos, _ = _extract_pos_rot(ia.get("root_world"))
        if top_init_rot is None and ia.get("facing_yaw_rad") is not None:
            yaw_deg = math.degrees(_f32_finite(ia["facing_yaw_rad"], math.pi))
            top_init_rot = _euler_deg_to_xyzw(0.0, 0.0, yaw_deg)

    # Detect if trace coordinates use an alternate world origin (e.g., (0, 0, 1.55) instead of
    # mannequin canonical socket) and compute a clean alignment offset only if > 40 mm away.
    first_corr = raw_frames[0].get("corridor") if isinstance(raw_frames[0], dict) else None
    first_entry = None
    if isinstance(first_corr, dict):
        first_entry, _ = _extract_pos_rot(
            first_corr.get("corridor_entry_world") or first_corr.get("corridor_world") or first_corr.get("entry_world")
        )
    if first_entry is None and isinstance(raw_frames[0], dict):
        first_entry, _ = _extract_pos_rot(
            raw_frames[0].get("corridor_entry_world") or raw_frames[0].get("corridor_world")
        )
    if first_entry is None:
        first_entry = top_entry

    align_offset = (0.0, 0.0, 0.0)
    if first_entry is not None:
        diff = _v_sub(default_entry, first_entry)
        if _v_len(diff) > 0.04:
            align_offset = diff

    frames: List[NormalizedCorridorFrame] = []
    for idx, rf in enumerate(raw_frames):
        if not isinstance(rf, dict):
            continue
        corr = rf.get("corridor") if isinstance(rf.get("corridor"), dict) else {}
        tel = (
            rf.get("telemetry")
            if isinstance(rf.get("telemetry"), dict)
            else (corr.get("telemetry") if isinstance(corr.get("telemetry"), dict) else {})
        )

        def _get_any(*keys: str, default: Any = None) -> Any:
            for k in keys:
                if k in tel and tel[k] is not None:
                    return tel[k]
                if k in corr and corr[k] is not None:
                    return corr[k]
                if k in rf and rf[k] is not None:
                    return rf[k]
                if k in top and top[k] is not None:
                    return top[k]
            return default

        c_entry, c_rot = _extract_pos_rot(
            corr.get("corridor_entry_world")
            or corr.get("corridor_world")
            or corr.get("entry_world")
            or rf.get("corridor_entry_world")
            or rf.get("corridor_world")
        )
        if c_entry is None:
            c_entry = top_entry if top_entry is not None else default_entry
        c_entry = _v_add(c_entry, align_offset)

        c_axis_raw = (
            corr.get("corridor_inward_axis")
            or corr.get("inward_axis_world")
            or rf.get("corridor_inward_axis")
            or rf.get("inward_axis_world")
        )
        if c_axis_raw is not None:
            c_axis = _safe_normalize_vec3(_sanitize_vec3_clamped(c_axis_raw, top_axis, 1e6), top_axis)
        elif c_rot is not None:
            c_axis = _safe_normalize_vec3(_quat_rotate_vec(c_rot, (0.0, 1.0, 0.0)), top_axis)
        else:
            c_axis = top_axis

        depth_m = _f32_finite(_get_any("depth_m", "clamped_depth_m", default=0.0), 0.0)
        norm_depth = _f32_finite(_get_any("normalized_depth", "depth_fraction", default=0.0), 0.0)
        entry_contact = bool(_get_any("entry_contact", "engaged", default=(depth_m > 0.002)))
        probe_radius_m = max(
            0.004,
            _f32_finite(_get_any("probe_radius_m", "effective_probe_radius_m", default=0.022), 0.022),
        )
        seg_radii_raw = _get_any("probe_segment_radii_m", "segment_radii_m", default=[])
        seg_radii = [
            max(0.004, _f32_finite(x, probe_radius_m))
            for x in (seg_radii_raw if isinstance(seg_radii_raw, (list, tuple)) else [])
        ]

        pb_pos, _ = _extract_pos_rot(corr.get("probe_base_world") or rf.get("probe_base_world"))
        pt_pos, _ = _extract_pos_rot(corr.get("probe_tip_world") or rf.get("probe_tip_world"))
        if pt_pos is not None:
            pt_pos = _v_add(pt_pos, align_offset)
        else:
            pt_pos = _v_add(c_entry, _v_scale(c_axis, depth_m))
        if pb_pos is not None:
            pb_pos = _v_add(pb_pos, align_offset)
        else:
            pb_pos = _v_sub(pt_pos, _v_scale(c_axis, 0.16))

        spline_tip, _ = _extract_pos_rot(
            corr.get("corridor_spline_tip_world") or rf.get("corridor_spline_tip_world")
        )
        if spline_tip is not None:
            spline_tip = _v_add(spline_tip, align_offset)

        ro_raw = _get_any("radial_offset_m", default=(0.0, 0.0))
        if isinstance(ro_raw, (list, tuple)) and len(ro_raw) >= 2:
            radial_offset = (_f32_finite(ro_raw[0], 0.0), _f32_finite(ro_raw[1], 0.0))
        else:
            radial_offset = (0.0, 0.0)

        init_pos, init_rot = _extract_pos_rot(
            rf.get("initiator_root_world") or rf.get("initiator_world")
        )
        if init_pos is None:
            init_pos = top_init_pos
        if init_rot is None:
            init_rot = top_init_rot
        if init_pos is not None:
            init_pos = _v_add(init_pos, align_offset)

        raw_fields = (
            rf.get("tier2_deform_fields")
            if rf.get("tier2_deform_fields") is not None
            else (
                rf.get("deform_fields")
                if rf.get("deform_fields") is not None
                else (rf.get("deform_primitives") or corr.get("deform_fields") or [])
            )
        )
        deform_pods = [
            DeformFieldPod.from_dict(p, world_offset=align_offset)
            for p in raw_fields
            if isinstance(p, dict)
        ]

        sel_corr = _get_any("selected_corridor", "selected_id", default=None)
        exp_corr = _get_any("expected_corridor", "expected_id", default=None)
        matched_val = _get_any("corridor_selection_matched", "selection_matched", default=None)
        matched_bool: Optional[bool] = None
        if matched_val is not None:
            matched_bool = bool(matched_val)
        elif sel_corr is not None and exp_corr is not None:
            matched_bool = str(sel_corr) == str(exp_corr)

        frames.append(
            NormalizedCorridorFrame(
                frame_index=int(rf.get("frame", rf.get("tick", idx))),
                time_sec=_f32_finite(rf.get("time_sec", idx / fps), idx / fps),
                corridor_entry_world=c_entry,
                corridor_inward_axis=c_axis,
                probe_base_world=pb_pos,
                probe_tip_world=pt_pos,
                probe_radius_m=probe_radius_m,
                probe_segment_radii_m=seg_radii,
                depth_m=depth_m,
                normalized_depth=norm_depth,
                entry_contact=entry_contact,
                radial_strain=_f32_finite(_get_any("radial_strain", default=0.0), 0.0),
                impact_impulse=_f32_finite(_get_any("impact_impulse", default=0.0), 0.0),
                deep_bulge_factor=_f32_finite(_get_any("deep_bulge_factor", default=0.0), 0.0),
                stroke_drag_m=_f32_finite(_get_any("stroke_drag_m", default=0.0), 0.0),
                follow_through_m=_f32_finite(_get_any("follow_through_m", default=0.0), 0.0),
                radial_offset_m=radial_offset,
                selected_corridor=str(sel_corr) if sel_corr is not None else None,
                expected_corridor=str(exp_corr) if exp_corr is not None else None,
                corridor_selection_matched=matched_bool,
                target_bone_deltas=(
                    rf.get("target_bone_deltas")
                    if rf.get("target_bone_deltas") is not None
                    else (rf.get("target_bones") or rf.get("target_overrides") or {})
                ),
                initiator_bone_deltas=(
                    rf.get("initiator_bone_deltas")
                    if rf.get("initiator_bone_deltas") is not None
                    else (rf.get("initiator_bones") or rf.get("initiator_overrides") or {})
                ),
                deform_fields=deform_pods,
                initiator_root_pos=init_pos,
                initiator_root_rot_xyzw=init_rot,
                corridor_spline_tip_world=spline_tip,
            )
        )

    return NormalizedCorridorTrace(
        scenario=scenario,
        fps=fps,
        frames=frames,
        trace_alignment_offset_m=align_offset,
        source_path=source_path,
        is_synthetic=is_synthetic,
    )


# ---------------------------------------------------------------------------
# Built-In Synthetic Trace Generator (mirrors `deform_field.rs` + `corridor.rs`
# for standalone `--synthetic-smoke` verification without pre-built trace JSONs)
# ---------------------------------------------------------------------------
def build_synthetic_mouth_trace(num_frames: int = 30, fps: float = 30.0) -> Dict[str, Any]:
    """Generate a physically grounded synthetic oral corridor trace matching Rust kernels."""
    entry = CANONICAL_ORAL_ENTRY_WORLD
    inward = CANONICAL_ORAL_INWARD_AXIS
    probe_len = 0.165
    probe_r = 0.025
    entry_r = 0.015
    max_depth = 0.115
    frames: List[Dict[str, Any]] = []

    for i in range(num_frames):
        u = i / max(1, num_frames - 1)
        # Smooth approach -> deep insertion -> reversal withdrawal cycle
        wave = math.sin(u * math.pi)
        depth_m = -0.045 + (max_depth + 0.045) * (wave ** 1.15)
        clamped_d = max(0.0, min(max_depth, depth_m))
        depth_frac = clamped_d / max_depth
        entry_contact = depth_m >= 0.0
        approach_w = max(0.0, min(1.0, (depth_m + 0.05) / 0.05))
        radial_strain = (probe_r / entry_r) * (0.4 + 0.6 * depth_frac) if entry_contact else 0.0
        anticipated = (probe_r / entry_r) * approach_w * (0.55 + 0.45 * depth_frac)
        vel = math.cos(u * math.pi) * 0.45
        stroke_drag = max(-0.012, min(0.012, vel * 0.022)) if entry_contact else 0.0
        follow_through = -0.004 * math.exp(-((u - 0.52) / 0.08) ** 2) if entry_contact else 0.0
        impact = 0.65 * math.exp(-((u - 0.50) / 0.06) ** 2)
        deep_bulge = max(0.0, (depth_frac - 0.25) / 0.75) ** 1.2 if entry_contact else 0.0

        tip = _v_add(entry, _v_scale(inward, depth_m))
        base = _v_sub(tip, _v_scale(inward, probe_len))

        open_f = (0.35 + 0.65 * depth_frac) if entry_contact else (0.45 * approach_w)
        jaw_deg = 28.0 * open_f
        lip_z = 0.011 * open_f
        lip_x = 0.008 * open_f
        cheek_x = 0.014 * (0.25 * open_f + 0.75 * deep_bulge)
        throat_y = -0.013 * deep_bulge
        head_pitch_deg = -4.5 * depth_frac

        target_deltas = {
            "SKEL_Head": {
                "local_rotation": list(_euler_deg_to_xyzw(head_pitch_deg, 0.0, 0.0)),
                "weight": 1.0,
            },
            "FACIAL_jaw": {
                "local_rotation": list(_euler_deg_to_xyzw(jaw_deg, 0.0, 0.0)),
                "weight": 1.0,
            },
            "FACIAL_lipUpper": {
                "local_translation": [0.0, stroke_drag * 0.6, lip_z],
                "weight": 1.0,
            },
            "FACIAL_lipLower": {
                "local_translation": [0.0, stroke_drag * 0.6, -lip_z],
                "weight": 1.0,
            },
            "FACIAL_lipCornerL": {
                "local_translation": [lip_x, stroke_drag * 0.5, 0.0],
                "weight": 1.0,
            },
            "FACIAL_lipCornerR": {
                "local_translation": [-lip_x, stroke_drag * 0.5, 0.0],
                "weight": 1.0,
            },
            "FACIAL_cheekL": {
                "local_translation": [cheek_x, -0.005 * deep_bulge, 0.0],
                "weight": 1.0,
            },
            "FACIAL_cheekR": {
                "local_translation": [-cheek_x, -0.005 * deep_bulge, 0.0],
                "weight": 1.0,
            },
            "FACIAL_throatBulge": {
                "local_translation": [0.0, throat_y, -0.003 * deep_bulge],
                "weight": 1.0,
            },
        }

        deform_fields: List[Dict[str, Any]] = []
        if entry_contact or anticipated > 0.05:
            dilation_m = min(MAX_VERTEX_DISPLACEMENT_M, ((probe_r - entry_r) + 0.006) * open_f)
            if dilation_m > 1e-4:
                deform_fields.append(
                    {
                        "center_world": list(entry),
                        "radius_m": 0.095,
                        "axis_world": list(inward),
                        "strength_m": dilation_m,
                        "aux_vec": [probe_r * 0.95, 0.0, 0.0],
                        "falloff_pow": 2.0,
                        "kind": DEFORM_KIND_RADIAL_STRETCH,
                        "actor_slot": 0,
                        "region_mask": DEFORM_REGION_HEAD_FACE,
                        "flags": 0,
                    }
                )
            if clamped_d > 0.005 or deep_bulge > 0.01:
                bulge_m = min(MAX_VERTEX_DISPLACEMENT_M, probe_r * 0.70 * (0.25 * depth_frac + 0.75 * deep_bulge))
                bulge_pos = _v_add(entry, _v_scale(inward, clamped_d * 0.78))
                deform_fields.append(
                    {
                        "center_world": list(bulge_pos),
                        "radius_m": 0.115,
                        "axis_world": list(inward),
                        "strength_m": bulge_m,
                        "aux_vec": [0.0, 0.0, 0.0],
                        "falloff_pow": 2.0,
                        "kind": DEFORM_KIND_CORRIDOR_BULGE,
                        "actor_slot": 0,
                        "region_mask": DEFORM_REGION_HEAD_FACE,
                        "flags": DEFORM_FLAG_VOLUME_PRESERVE,
                    }
                )
            if entry_contact and abs(stroke_drag + follow_through) > 1e-4:
                drag_pos = _v_add(entry, _v_scale(inward, min(0.03, clamped_d * 0.25)))
                deform_fields.append(
                    {
                        "center_world": list(drag_pos),
                        "radius_m": 0.095,
                        "axis_world": list(inward),
                        "strength_m": stroke_drag + follow_through,
                        "aux_vec": list(inward),
                        "falloff_pow": 2.0,
                        "kind": DEFORM_KIND_SURFACE_DRAG,
                        "actor_slot": 0,
                        "region_mask": DEFORM_REGION_HEAD_FACE,
                        "flags": 0,
                    }
                )
        if impact > 0.05:
            deform_fields.append(
                {
                    "center_world": list(entry),
                    "radius_m": 0.125,
                    "axis_world": list(inward),
                    "strength_m": 0.014 * impact,
                    "aux_vec": [0.0, 0.0, 0.0],
                    "falloff_pow": 1.8,
                    "kind": DEFORM_KIND_SQUASH_VOLUME,
                    "actor_slot": 0,
                    "region_mask": DEFORM_REGION_HEAD_FACE,
                    "flags": DEFORM_FLAG_VOLUME_PRESERVE,
                }
            )

        frames.append(
            {
                "frame": i,
                "time_sec": i / fps,
                "corridor": {
                    "corridor_entry_world": list(entry),
                    "corridor_inward_axis": list(inward),
                    "probe_base_world": list(base),
                    "probe_tip_world": list(tip),
                    "probe_radius_m": probe_r,
                    "probe_segment_radii_m": [0.028, 0.024, 0.019],
                    "depth_m": depth_m,
                    "normalized_depth": depth_frac,
                    "entry_contact": entry_contact,
                    "radial_strain": radial_strain,
                    "impact_impulse": impact,
                    "deep_bulge_factor": deep_bulge,
                    "stroke_drag_m": stroke_drag,
                    "follow_through_m": follow_through,
                    "radial_offset_m": [0.0, 0.0],
                },
                "target_bone_deltas": target_deltas,
                "deform_fields": deform_fields,
            }
        )

    return {
        "scenario": "mouth_corridor",
        "fps": fps,
        "corridor_entry_world": list(entry),
        "corridor_inward_axis": list(inward),
        "frames": frames,
    }


def build_synthetic_pelvis_trace(num_frames: int = 30, fps: float = 30.0) -> Dict[str, Any]:
    """Generate a physically grounded synthetic pelvic corridor + 3-segment probe chain trace."""
    entry = CANONICAL_PELVIS_ENTRY_WORLD
    inward = CANONICAL_PELVIS_INWARD_AXIS
    probe_len = 0.141  # sum of AUX_genital_01/02/03 lengths (0.048 + 0.047 + 0.046)
    probe_r = 0.022
    entry_r = 0.014
    max_depth = 0.125
    frames: List[Dict[str, Any]] = []

    for i in range(num_frames):
        u = i / max(1, num_frames - 1)
        wave = math.sin(u * math.pi)
        depth_m = -0.040 + (max_depth + 0.040) * (wave ** 1.1)
        clamped_d = max(0.0, min(max_depth, depth_m))
        depth_frac = clamped_d / max_depth
        entry_contact = depth_m >= 0.0
        approach_w = max(0.0, min(1.0, (depth_m + 0.045) / 0.045))
        radial_strain = (probe_r / entry_r) * (0.45 + 0.55 * depth_frac) if entry_contact else 0.0
        vel = math.cos(u * math.pi) * 0.55
        stroke_drag = max(-0.014, min(0.014, vel * 0.022)) if entry_contact else 0.0
        follow_through = -0.005 * math.exp(-((u - 0.52) / 0.08) ** 2) if entry_contact else 0.0
        impact = 0.85 * math.exp(-((u - 0.50) / 0.07) ** 2)
        deep_bulge = max(0.0, (depth_frac - 0.20) / 0.80) ** 1.15 if entry_contact else 0.0

        # Curved pelvic canal: climbs slightly +Z as depth increases
        curve_z = 0.024 * (depth_frac ** 1.6)
        tip = _v_add(_v_add(entry, _v_scale(inward, depth_m)), (0.0, 0.0, curve_z))
        # Initiator moves along world +Y into receiver while facing +Y (rotated 180 deg around Z)
        base = _v_add(entry, (0.0, depth_m - probe_len, -0.008))

        open_f = (0.35 + 0.65 * depth_frac) if entry_contact else (0.45 * approach_w)
        orif_d = 0.013 * open_f
        belly_y = -0.016 * deep_bulge
        pelv_ant_y = -0.015 * (0.4 * open_f + 0.6 * deep_bulge)
        glute_recoil_y = 0.017 * impact * math.cos((u - 0.50) * 18.0)
        glute_squash_sy = 1.0 - 0.10 * impact
        glute_squash_xz = 1.0 / math.sqrt(max(0.5, glute_squash_sy))

        # Progressive 3-segment probe bend along curved canal (corridor +X rotation pitches +Y -> +Z!)
        w1 = max(0.0, min(1.0, (depth_m - 0.040) / 0.040))
        w2 = max(0.0, min(1.0, (depth_m - 0.015) / 0.035))
        w3 = max(0.0, min(1.0, (depth_m + 0.015) / 0.030))
        b1_deg = 12.0 * w1
        b2_deg = 15.0 * w2
        b3_deg = 16.0 * w3

        target_deltas = {
            "SKEL_Pelvis": {
                "local_rotation": list(_euler_deg_to_xyzw(3.5 * depth_frac, 0.0, 0.0)),
                "weight": 1.0,
            },
            "AUX_pelvis_orifice_upper": {
                "local_translation": [0.0, stroke_drag * 0.5, orif_d],
                "weight": 1.0,
            },
            "AUX_pelvis_orifice_lower": {
                "local_translation": [0.0, stroke_drag * 0.5, -orif_d],
                "weight": 1.0,
            },
            "AUX_pelvis_orifice_L": {
                "local_translation": [orif_d, stroke_drag * 0.5, 0.0],
                "weight": 1.0,
            },
            "AUX_pelvis_orifice_R": {
                "local_translation": [-orif_d, stroke_drag * 0.5, 0.0],
                "weight": 1.0,
            },
            "AUX_pelvis_canal_01": {
                "local_scale": [1.0 + 0.30 * open_f, 1.0, 1.0 + 0.30 * open_f],
                "weight": 1.0,
            },
            "AUX_pelvis_canal_02": {
                "local_scale": [1.0 + 0.35 * deep_bulge, 1.0, 1.0 + 0.35 * deep_bulge],
                "weight": 1.0,
            },
            "AUX_pelvis_anterior": {
                "local_translation": [0.0, pelv_ant_y, 0.004 * deep_bulge],
                "weight": 1.0,
            },
            "AUX_belly_lower": {
                "local_translation": [0.0, belly_y, 0.005 * deep_bulge],
                "weight": 1.0,
            },
            "AUX_glute_L": {
                "local_translation": [0.005 * impact, glute_recoil_y, -0.004 * impact],
                "local_scale": [glute_squash_xz, glute_squash_sy, glute_squash_xz],
                "weight": 1.0,
            },
            "AUX_glute_R": {
                "local_translation": [-0.005 * impact, glute_recoil_y, -0.004 * impact],
                "local_scale": [glute_squash_xz, glute_squash_sy, glute_squash_xz],
                "weight": 1.0,
            },
        }

        initiator_deltas = {
            "AUX_genital_01": {
                "local_rotation": list(_euler_deg_to_xyzw(b1_deg, 0.0, 0.0)),
                "weight": w1 if w1 > 1e-4 else 1.0,
            },
            "AUX_genital_02": {
                "local_rotation": list(_euler_deg_to_xyzw(b2_deg, 0.0, 0.0)),
                "weight": w2 if w2 > 1e-4 else 1.0,
            },
            "AUX_genital_03": {
                "local_rotation": list(_euler_deg_to_xyzw(b3_deg, 0.0, 0.0)),
                "weight": w3 if w3 > 1e-4 else 1.0,
            },
        }

        deform_fields: List[Dict[str, Any]] = []
        if entry_contact or approach_w > 0.1:
            dilation_m = min(MAX_VERTEX_DISPLACEMENT_M, 0.015 * open_f)
            if dilation_m > 1e-4:
                deform_fields.append(
                    {
                        "center_world": list(entry),
                        "radius_m": 0.105,
                        "axis_world": list(inward),
                        "strength_m": dilation_m,
                        "aux_vec": [probe_r * 0.95, 0.0, 0.0],
                        "falloff_pow": 2.0,
                        "kind": DEFORM_KIND_RADIAL_STRETCH,
                        "actor_slot": 0,
                        "region_mask": DEFORM_REGION_PELVIS_LOWER,
                        "flags": 0,
                    }
                )
            if clamped_d > 0.005 or deep_bulge > 0.01:
                bulge_m = min(MAX_VERTEX_DISPLACEMENT_M, 0.018 * (0.25 * depth_frac + 0.75 * deep_bulge))
                # Traveling internal bulge along curved pelvic canal & lower anterior belly
                bulge_center = (0.0, -0.070 + clamped_d * 0.45, 0.955 + clamped_d * 1.15)
                deform_fields.append(
                    {
                        "center_world": list(bulge_center),
                        "radius_m": 0.145,
                        "axis_world": list(inward),
                        "strength_m": bulge_m,
                        "aux_vec": [0.0, 0.0, 0.0],
                        "falloff_pow": 2.0,
                        "kind": DEFORM_KIND_CORRIDOR_BULGE,
                        "actor_slot": 0,
                        "region_mask": DEFORM_REGION_PELVIS_LOWER | DEFORM_REGION_BELLY,
                        "flags": DEFORM_FLAG_VOLUME_PRESERVE,
                    }
                )
            if entry_contact and abs(stroke_drag + follow_through) > 1e-4:
                deform_fields.append(
                    {
                        "center_world": list(_v_add(entry, _v_scale(inward, min(0.03, clamped_d * 0.25)))),
                        "radius_m": 0.105,
                        "axis_world": list(inward),
                        "strength_m": stroke_drag + follow_through,
                        "aux_vec": list(inward),
                        "falloff_pow": 2.0,
                        "kind": DEFORM_KIND_SURFACE_DRAG,
                        "actor_slot": 0,
                        "region_mask": DEFORM_REGION_PELVIS_LOWER,
                        "flags": 0,
                    }
                )
        if impact > 0.05:
            deform_fields.append(
                {
                    "center_world": list(entry),
                    "radius_m": 0.175,
                    "axis_world": list(inward),
                    "strength_m": 0.018 * impact,
                    "aux_vec": [0.0, 0.0, 0.0],
                    "falloff_pow": 1.8,
                    "kind": DEFORM_KIND_SQUASH_VOLUME,
                    "actor_slot": 0,
                    "region_mask": DEFORM_REGION_PELVIS_LOWER,
                    "flags": DEFORM_FLAG_VOLUME_PRESERVE,
                }
            )

        frames.append(
            {
                "frame": i,
                "time_sec": i / fps,
                "selected_corridor": "pelvic_corridor",
                "expected_corridor": "pelvic_corridor",
                "corridor": {
                    "corridor_entry_world": list(entry),
                    "corridor_inward_axis": list(inward),
                    "probe_base_world": list(base),
                    "probe_tip_world": list(tip),
                    "probe_radius_m": probe_r,
                    "probe_segment_radii_m": [0.022, 0.020, 0.017],
                    "depth_m": depth_m,
                    "normalized_depth": depth_frac,
                    "entry_contact": entry_contact,
                    "radial_strain": radial_strain,
                    "impact_impulse": impact,
                    "deep_bulge_factor": deep_bulge,
                    "stroke_drag_m": stroke_drag,
                    "follow_through_m": follow_through,
                    "radial_offset_m": [0.0, 0.0],
                },
                "target_bone_deltas": target_deltas,
                "initiator_bone_deltas": initiator_deltas,
                "deform_fields": deform_fields,
            }
        )

    return {
        "scenario": "pelvis_corridor",
        "fps": fps,
        "corridor_entry_world": list(entry),
        "corridor_inward_axis": list(inward),
        "frames": frames,
    }


# ---------------------------------------------------------------------------
# Blender 5.3 Scene, Material, Rig, Lighting, Camera & Rendering Utilities
# ---------------------------------------------------------------------------
_ACTIVE_FRAME_HANDLERS: List[Tuple[str, Callable[..., None]]] = []


def _clear_active_handlers() -> None:
    if not HAS_BPY:
        return
    for kind, fn in list(_ACTIVE_FRAME_HANDLERS):
        handler_list = (
            bpy.app.handlers.frame_change_pre
            if kind == "pre"
            else bpy.app.handlers.frame_change_post
        )
        if fn in handler_list:
            handler_list.remove(fn)
    _ACTIVE_FRAME_HANDLERS.clear()


def _register_frame_handler(fn: Callable[..., None], *, pre: bool = False, post: bool = True) -> None:
    _clear_active_handlers()
    if pre:
        bpy.app.handlers.frame_change_pre.append(fn)
        _ACTIVE_FRAME_HANDLERS.append(("pre", fn))
    if post:
        bpy.app.handlers.frame_change_post.append(fn)
        _ACTIVE_FRAME_HANDLERS.append(("post", fn))


def reset_blender_scene() -> Any:
    """Cleanly wipe all objects, meshes, armatures, materials, cameras, lights, and handlers."""
    _clear_active_handlers()
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.unit_settings.system = "METRIC"
    scene.unit_settings.scale_length = 1.0
    scene.render.fps = 30
    scene.render.fps_base = 1.0
    return scene


def _make_material(
    name: str,
    base_color: Tuple[float, float, float, float],
    roughness: float = 0.48,
    metallic: float = 0.0,
    alpha: float = 1.0,
    emission_color: Optional[Tuple[float, float, float, float]] = None,
    emission_strength: float = 0.0,
    use_vertex_color_attr: Optional[str] = None,
) -> Any:
    mat = bpy.data.materials.new(name=name)
    if getattr(mat, "node_tree", None) is None:
        mat.use_nodes = True
    nt = mat.node_tree
    bsdf = nt.nodes.get("Principled BSDF")
    if bsdf is None:
        bsdf = nt.nodes.new("ShaderNodeBsdfPrincipled")
    bsdf.inputs["Base Color"].default_value = base_color
    bsdf.inputs["Roughness"].default_value = roughness
    bsdf.inputs["Metallic"].default_value = metallic
    bsdf.inputs["Alpha"].default_value = alpha
    if emission_color is not None and emission_strength > 0.0:
        if "Emission Color" in bsdf.inputs:
            bsdf.inputs["Emission Color"].default_value = emission_color
        if "Emission Strength" in bsdf.inputs:
            bsdf.inputs["Emission Strength"].default_value = emission_strength
    if use_vertex_color_attr is not None:
        attr_node = nt.nodes.new("ShaderNodeAttribute")
        attr_node.attribute_name = use_vertex_color_attr
        nt.links.new(attr_node.outputs["Color"], bsdf.inputs["Base Color"])
        if "Emission Color" in bsdf.inputs and "Emission Strength" in bsdf.inputs:
            nt.links.new(attr_node.outputs["Color"], bsdf.inputs["Emission Color"])
            bsdf.inputs["Emission Strength"].default_value = 0.18
    if alpha < 0.999:
        if hasattr(mat, "surface_render_method"):
            mat.surface_render_method = "BLENDED"
        if hasattr(mat, "use_transparency_overlap"):
            mat.use_transparency_overlap = False
        elif hasattr(mat, "blend_method"):
            mat.blend_method = "BLEND"
    mat.diffuse_color = (base_color[0], base_color[1], base_color[2], alpha)
    return mat


def _make_cavity_material(
    name: str,
    base_color: Tuple[float, float, float, float] = (0.12, 0.06, 0.06, 1.0),
    roughness: float = 0.88,
    alpha: float = 1.0,
    backface_culling: bool = True,
) -> Any:
    """Create dark matte interior shader for recessed oral cavity & pelvic canal walls (`slot 1`)."""
    mat = _make_material(name, base_color, roughness=roughness, alpha=alpha)
    nt = getattr(mat, "node_tree", None)
    bsdf = nt.nodes.get("Principled BSDF") if nt is not None else None
    if bsdf is not None:
        spec_inp = bsdf.inputs.get("Specular IOR Level") or bsdf.inputs.get("Specular")
        if spec_inp is not None:
            spec_inp.default_value = 0.12
    if hasattr(mat, "use_backface_culling"):
        mat.use_backface_culling = bool(backface_culling)
    return mat


def _set_mannequin_materials(
    mesh_data: Any,
    exterior_mat: Any,
    cavity_mat: Optional[Any] = None,
) -> None:
    """
    Replace exterior slot 0 (and optionally interior cavity slot 1) WITHOUT calling
    `materials.clear()`, preserving per-polygon `material_index` assignments (`0 = exterior`,
    `1 = dark recessed oral cavity & pelvic canal`).
    """
    mats = mesh_data.materials
    if len(mats) == 0:
        mats.append(exterior_mat)
    else:
        mats[0] = exterior_mat
    if cavity_mat is not None:
        if len(mats) < 2:
            mats.append(cavity_mat)
        else:
            mats[1] = cavity_mat


def setup_studio_environment(scene: Any, floor_z: float = 0.0) -> None:
    """Create sculpted 3-point studio lighting, dark-slate backdrop, and subtle metric floor."""
    # Balanced tone mapping so studio clay contours and coral/gold deformation heat never clip to white
    if hasattr(scene, "view_settings"):
        try:
            scene.view_settings.view_transform = "AgX"
        except Exception:
            pass
        scene.view_settings.exposure = -0.35

    # World background: deep neutral studio slate so clay & deformation heat tint pop crisply
    world = bpy.data.worlds.new("Backlot_Studio_World")
    scene.world = world
    if getattr(world, "node_tree", None) is None:
        world.use_nodes = True
    bg = world.node_tree.nodes.get("Background")
    if bg is not None:
        bg.inputs["Color"].default_value = (0.032, 0.038, 0.052, 1.0)
        bg.inputs["Strength"].default_value = 0.35

    # Clean matte studio floor plane
    floor_mesh = bpy.data.meshes.new("Studio_Floor_Mesh")
    s = 4.5
    floor_mesh.from_pydata(
        [(-s, -s, floor_z), (s, -s, floor_z), (s, s, floor_z), (-s, s, floor_z)],
        [],
        [(0, 1, 2, 3)],
    )
    floor_obj = bpy.data.objects.new("Studio_Floor", floor_mesh)
    scene.collection.objects.link(floor_obj)
    floor_obj.data.materials.append(
        _make_material("Studio_Floor_Mat", (0.06, 0.07, 0.09, 1.0), roughness=0.86)
    )

    # Sculpted 3-point area lights (angled raking key so cheek/lip/belly/glute bulges cast crisp relief)
    light_specs = [
        ("Studio_Key", "AREA", (1.85, -2.10, 2.55), (0.0, 0.0, 1.15), 78.0, (1.0, 0.94, 0.88), 1.1),
        ("Studio_Fill", "AREA", (-2.25, -1.75, 1.55), (0.0, 0.0, 1.10), 26.0, (0.76, 0.86, 1.0), 1.8),
        ("Studio_Rim", "AREA", (0.15, 2.35, 2.45), (0.0, 0.0, 1.15), 72.0, (0.86, 0.93, 1.0), 1.4),
        ("Studio_FrontLow", "AREA", (-0.30, -2.10, 0.78), (0.0, 0.0, 1.05), 14.0, (1.0, 0.95, 0.90), 1.3),
    ]
    for lname, ltype, loc, tgt, energy, color, size in light_specs:
        ldata = bpy.data.lights.new(name=lname, type=ltype)
        ldata.energy = energy
        ldata.color = color
        if hasattr(ldata, "size"):
            ldata.size = size
        lobj = bpy.data.objects.new(name=lname, object_data=ldata)
        scene.collection.objects.link(lobj)
        lobj.location = Vector(loc)
        direction = Vector(tgt) - Vector(loc)
        lobj.rotation_euler = direction.to_track_quat("-Z", "Y").to_euler()


def add_lane_label(
    scene: Any,
    text: str,
    location: Tuple[float, float, float],
    color: Tuple[float, float, float, float] = (0.95, 0.97, 1.0, 1.0),
    size: float = 0.055,
    yaw_rad: float = 0.0,
) -> Any:
    """Create a clean 3D floating studio label facing -Y (or rotated by `yaw_rad` around Z)."""
    curve = bpy.data.curves.new(name=f"Label_{text[:16]}", type="FONT")
    curve.body = text
    curve.align_x = "CENTER"
    curve.align_y = "CENTER"
    curve.size = size
    curve.extrude = 0.002
    obj = bpy.data.objects.new(name=f"LabelObj_{text[:16]}", object_data=curve)
    scene.collection.objects.link(obj)
    obj.location = Vector(location)
    obj.rotation_euler = Euler((math.pi * 0.5, 0.0, yaw_rad), "XYZ")
    obj.data.materials.append(
        _make_material(
            f"LabelMat_{text[:16]}",
            color,
            roughness=0.4,
            emission_color=color,
            emission_strength=0.65,
        )
    )
    return obj


def build_vanilla_22_rig(name: str = "Backlot_Vanilla_22_Rig") -> Any:
    """Create a strictly 22-bone canonical `rage9_biped_v1` armature (ZERO Tier 1 helper bones)."""
    scene = bpy.context.scene
    arm_data = bpy.data.armatures.new(name)
    arm_data.display_type = "OCTAHEDRAL"
    arm_obj = bpy.data.objects.new(name, arm_data)
    scene.collection.objects.link(arm_obj)
    bpy.context.view_layer.objects.active = arm_obj
    arm_obj.select_set(True)

    bpy.ops.object.mode_set(mode="EDIT")
    edit_bones = arm_data.edit_bones
    created: Dict[str, Any] = {}
    for bname, parent_name, head, tail, use_connect in kit.RAGE9_BIPED_V1_SPEC:
        eb = edit_bones.new(bname)
        eb.head = head
        eb.tail = tail
        eb.use_deform = bname != "SKEL_ROOT"
        if parent_name is not None and parent_name in created:
            eb.parent = created[parent_name]
            eb.use_connect = use_connect
        created[bname] = eb
    bpy.ops.object.mode_set(mode="OBJECT")

    for pb in arm_obj.pose.bones:
        pb.rotation_mode = "QUATERNION"
    bpy.context.view_layer.update()
    return arm_obj


def _build_bone_rest_frames(arm_obj: Any) -> Tuple[Dict[str, Any], Dict[str, Any]]:
    """
    Precompute per-bone coordinate conversion frames for applying Rust deltas cleanly in Blender:
    - `rest_mats[b]`: 3x3 rest orientation in armature space (`bone.matrix_local.to_3x3()`).
    - `chain_align_quats[b]`: roll-alignment quaternion mapping canonical corridor-chain frame
      (`+Y` along bone, `+Z` closest to armature `+Z`, `+X = Y x Z`) into Blender bone-local frame.
    """
    rest_mats: Dict[str, Any] = {}
    chain_align_quats: Dict[str, Any] = {}
    for b in arm_obj.data.bones:
        r_rest = b.matrix_local.to_3x3().normalized()
        rest_mats[b.name] = r_rest
        # Canonical probe-chain frame (+Y = head->tail, +Z = armature up orthogonalized, +X = Y x Z)
        y_ax = r_rest.col[1].normalized()
        up_ref = Vector((0.0, 0.0, 1.0)) if abs(y_ax.z) < 0.92 else Vector((1.0, 0.0, 0.0))
        x_ax = y_ax.cross(up_ref).normalized()
        z_ax = x_ax.cross(y_ax).normalized()
        r_canon = Matrix((
            (x_ax.x, y_ax.x, z_ax.x),
            (x_ax.y, y_ax.y, z_ax.y),
            (x_ax.z, y_ax.z, z_ax.z),
        ))
        r_align = r_rest.transposed() @ r_canon
        chain_align_quats[b.name] = r_align.to_quaternion().normalized()
    return rest_mats, chain_align_quats


def reset_armature_pose(arm_obj: Any) -> None:
    for pb in arm_obj.pose.bones:
        pb.location = (0.0, 0.0, 0.0)
        pb.rotation_mode = "QUATERNION"
        pb.rotation_quaternion = Quaternion((1.0, 0.0, 0.0, 0.0))
        pb.scale = (1.0, 1.0, 1.0)


def apply_bone_deltas_to_armature(
    arm_obj: Any,
    deltas: Sequence[BoneDelta],
    rest_mats: Dict[str, Any],
    chain_align_quats: Dict[str, Any],
    allowed_bones: Optional[set] = None,
    relax_arms: bool = False,
) -> None:
    """
    Apply parsed Rust `BoneDelta` overrides to a Blender armature cleanly in its exact
    character-aligned or probe-chain local coordinate frame.

    When `relax_arms=True`, lowers unposed T-pose arms gently to the sides (`~70 deg` A-pose)
    so side-by-side comparison lanes never have overlapping outstretched arms.
    """
    reset_armature_pose(arm_obj)
    posed_bones = set()
    for d in deltas:
        if allowed_bones is not None and d.bone not in allowed_bones:
            continue
        pb = arm_obj.pose.bones.get(d.bone)
        if pb is None:
            continue
        posed_bones.add(d.bone)
        r_rest = rest_mats[d.bone]
        q_rest = r_rest.to_quaternion().normalized()
        is_probe_chain = d.bone.startswith("AUX_genital_")

        if d.translation is not None:
            t_char = Vector(d.translation)
            pb.location = r_rest.transposed() @ t_char

        if d.rotation_xyzw is not None:
            qx, qy, qz, qw = d.rotation_xyzw
            q_in = Quaternion((qw, qx, qy, qz)).normalized()
            if is_probe_chain:
                q_align = chain_align_quats[d.bone]
                pb.rotation_quaternion = (q_align @ q_in @ q_align.conjugated()).normalized()
            else:
                # Conjugate character-space rotation into bone-rest-local frame
                pb.rotation_quaternion = (q_rest.conjugated() @ q_in @ q_rest).normalized()

        if d.scale is not None:
            sx, sy, sz = d.scale
            if is_probe_chain:
                pb.scale = (sx, sy, sz)
            else:
                # Map diagonal character scale smoothly onto bone-rest-local axes
                s_char = (sx, sy, sz)
                s_loc = []
                for col_i in range(3):
                    c = r_rest.col[col_i]
                    val = c.x * c.x * s_char[0] + c.y * c.y * s_char[1] + c.z * c.z * s_char[2]
                    s_loc.append(max(0.25, min(3.0, val)))
                pb.scale = (s_loc[0], s_loc[1], s_loc[2])

    if relax_arms:
        # Rotate outstretched T-pose arms down along the character's sides around world Y axis
        for bname, deg_y in (("SKEL_L_UpperArm", 70.0), ("SKEL_R_UpperArm", -70.0)):
            if bname in posed_bones:
                continue
            pb = arm_obj.pose.bones.get(bname)
            if pb is None:
                continue
            r_rest = rest_mats[bname]
            q_rest = r_rest.to_quaternion().normalized()
            qx, qy, qz, qw = _euler_deg_to_xyzw(0.0, deg_y, 0.0)
            q_char = Quaternion((qw, qx, qy, qz)).normalized()
            pb.rotation_quaternion = (q_rest.conjugated() @ q_char @ q_rest).normalized()


def _color_for_displacement_mm(disp_mm: np.ndarray) -> np.ndarray:
    """
    Map vertex displacement magnitude (`0 .. 15 mm`) to high-contrast linear RGBA heat tint:
    - `0 mm`: cool slate mannequin clay `(0.30, 0.34, 0.40, 1.0)`
    - `4 mm`: vivid coral-orange `(0.95, 0.28, 0.08, 1.0)`
    - `9 mm`: hot tangerine `(1.00, 0.48, 0.04, 1.0)`
    - `>= 15 mm`: bright gold highlight `(1.00, 0.85, 0.08, 1.0)`
    """
    t = np.clip(disp_mm / 15.0, 0.0, 1.0)
    c0 = np.array([0.30, 0.34, 0.40], dtype=np.float32)
    c1 = np.array([0.95, 0.24, 0.06], dtype=np.float32)
    c2 = np.array([1.00, 0.50, 0.04], dtype=np.float32)
    c3 = np.array([1.00, 0.86, 0.10], dtype=np.float32)

    rgb = np.empty((disp_mm.shape[0], 3), dtype=np.float32)
    s1 = t < 0.28
    s2 = (~s1) & (t < 0.65)
    s3 = ~(s1 | s2)

    if np.any(s1):
        u = (t[s1] / 0.28)[:, None]
        rgb[s1] = c0 * (1.0 - u) + c1 * u
    if np.any(s2):
        u = ((t[s2] - 0.28) / 0.37)[:, None]
        rgb[s2] = c1 * (1.0 - u) + c2 * u
    if np.any(s3):
        u = ((t[s3] - 0.65) / 0.35)[:, None]
        rgb[s3] = c2 * (1.0 - u) + c3 * u

    rgba = np.ones((disp_mm.shape[0], 4), dtype=np.float32)
    rgba[:, :3] = rgb
    return rgba


def _create_tapered_probe_mesh(
    name: str,
    length_m: float = 0.16,
    base_radius_m: float = 0.025,
    tip_radius_m: float = 0.018,
    color: Tuple[float, float, float, float] = (0.16, 0.78, 0.88, 1.0),
    alpha: float = 0.48,
    emission_strength: float = 0.18,
) -> Any:
    """Create a smooth tapered capsule/cylinder aligned along local `+Z` (`z in [0, length_m]`)."""
    verts: List[Tuple[float, float, float]] = []
    faces: List[Tuple[int, ...]] = []
    kit._add_capsule_limb(
        verts,
        faces,
        [
            ((0.0, 0.0, 0.0), base_radius_m),
            ((0.0, 0.0, length_m * 0.50), 0.5 * (base_radius_m + tip_radius_m)),
            ((0.0, 0.0, length_m), tip_radius_m),
        ],
        radial_segs=18,
        subdivs_per_seg=4,
    )
    mesh = bpy.data.meshes.new(f"{name}_Mesh")
    mesh.from_pydata(verts, [], faces)
    bm = bmesh.new()
    bm.from_mesh(mesh)
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    for f in bm.faces:
        f.smooth = True
    bm.to_mesh(mesh)
    bm.free()
    obj = bpy.data.objects.new(name, mesh)
    bpy.context.scene.collection.objects.link(obj)
    obj.data.materials.append(
        _make_material(
            f"{name}_Mat",
            color,
            roughness=0.25,
            alpha=alpha,
            emission_color=color,
            emission_strength=emission_strength,
        )
    )
    return obj


def _orient_probe_object(
    probe_obj: Any,
    base_world: Tuple[float, float, float],
    tip_world: Tuple[float, float, float],
    ref_length_m: float,
    radius_scale: float = 1.0,
) -> None:
    p0 = Vector(base_world)
    p1 = Vector(tip_world)
    delta = p1 - p0
    length = max(delta.length, 1e-4)
    direction = delta / length
    rot_q = Vector((0.0, 0.0, 1.0)).rotation_difference(direction)
    probe_obj.location = p0
    probe_obj.rotation_mode = "QUATERNION"
    probe_obj.rotation_quaternion = rot_q
    probe_obj.scale = (radius_scale, radius_scale, length / max(ref_length_m, 1e-4))


def _orient_ring_marker(
    ring_obj: Any,
    center: Tuple[float, float, float],
    normal_axis: Tuple[float, float, float],
) -> None:
    ring_obj.location = Vector(center)
    axis_v = Vector(normal_axis)
    if axis_v.length < 1e-6:
        axis_v = Vector((0.0, 1.0, 0.0))
    else:
        axis_v = axis_v.normalized()
    ring_obj.rotation_mode = "QUATERNION"
    ring_obj.rotation_quaternion = Vector((0.0, 0.0, 1.0)).rotation_difference(axis_v)


def _create_socket_ring_marker(
    name: str,
    center: Tuple[float, float, float],
    normal_axis: Tuple[float, float, float],
    radius_m: float,
    tube_r: float = 0.0022,
    color: Tuple[float, float, float, float] = (0.20, 0.95, 0.55, 1.0),
) -> Any:
    """Create a clean glowing corridor-entry ring torus for visual alignment QA."""
    n_major = 28
    n_minor = 8
    verts: List[Tuple[float, float, float]] = []
    faces: List[Tuple[int, ...]] = []
    for i in range(n_major):
        th = 2.0 * math.pi * i / n_major
        ct, st = math.cos(th), math.sin(th)
        for j in range(n_minor):
            ph = 2.0 * math.pi * j / n_minor
            cp, sp = math.cos(ph), math.sin(ph)
            r = radius_m + tube_r * cp
            verts.append((r * ct, r * st, tube_r * sp))
    for i in range(n_major):
        inext = (i + 1) % n_major
        for j in range(n_minor):
            jnext = (j + 1) % n_minor
            a = i * n_minor + j
            b = inext * n_minor + j
            c = inext * n_minor + jnext
            d = i * n_minor + jnext
            faces.append((a, b, c, d))

    mesh = bpy.data.meshes.new(f"{name}_Mesh")
    mesh.from_pydata(verts, [], faces)
    mesh.update()
    obj = bpy.data.objects.new(name, mesh)
    bpy.context.scene.collection.objects.link(obj)
    obj.location = Vector(center)
    axis_v = Vector(normal_axis).normalized()
    obj.rotation_mode = "QUATERNION"
    obj.rotation_quaternion = Vector((0.0, 0.0, 1.0)).rotation_difference(axis_v)
    obj.data.materials.append(
        _make_material(
            f"{name}_Mat",
            color,
            roughness=0.25,
            emission_color=color,
            emission_strength=0.85,
        )
    )
    return obj


def _create_bone_overlay_visuals(arm_obj: Any) -> List[Any]:
    """Create lightweight glowing bone sticks/dots parented to Tier 1 bones so they render cleanly."""
    scene = bpy.context.scene
    mat_core = _make_material("Overlay_CoreBone_Mat", (0.28, 0.58, 0.96, 1.0), roughness=0.35, alpha=0.55)
    mat_face = _make_material(
        "Overlay_FaceBone_Mat",
        (0.22, 0.95, 0.85, 1.0),
        roughness=0.25,
        emission_color=(0.22, 0.95, 0.85, 1.0),
        emission_strength=0.80,
    )
    mat_soft = _make_material(
        "Overlay_SoftBone_Mat",
        (0.98, 0.55, 0.25, 1.0),
        roughness=0.25,
        emission_color=(0.98, 0.55, 0.25, 1.0),
        emission_strength=0.70,
    )
    mat_corr = _make_material(
        "Overlay_CorrBone_Mat",
        (0.32, 0.96, 0.45, 1.0),
        roughness=0.25,
        emission_color=(0.32, 0.96, 0.45, 1.0),
        emission_strength=0.85,
    )
    mat_probe = _make_material(
        "Overlay_ProbeBone_Mat",
        (1.0, 0.82, 0.20, 1.0),
        roughness=0.20,
        emission_color=(1.0, 0.82, 0.20, 1.0),
        emission_strength=0.90,
    )

    objs: List[Any] = []
    for bone in arm_obj.data.bones:
        if bone.name == "SKEL_ROOT":
            continue
        hb = kit.TIER1_HELPER_BONE_MAP.get(bone.name)
        if hb is None:
            continue
        if hb.region == "facial_oral":
            mat = mat_face
            rad = 0.0055
        elif hb.region in ("torso_soft", "pelvis_soft"):
            mat = mat_soft
            rad = 0.009
        elif hb.region == "pelvis_corridor":
            mat = mat_corr
            rad = 0.0065
        elif hb.region == "probe_chain":
            mat = mat_probe
            rad = 0.0075
        else:
            mat = mat_core
            rad = 0.006

        # Place a small smooth marker bead at the helper bone tail (offset slightly outward so visible)
        bm = bmesh.new()
        bmesh.ops.create_icosphere(bm, subdivisions=2, radius=rad)
        me = bpy.data.meshes.new(f"Overlay_{bone.name}_Mesh")
        bm.to_mesh(me)
        bm.free()
        obj = bpy.data.objects.new(f"Overlay_{bone.name}", me)
        scene.collection.objects.link(obj)
        obj.parent = arm_obj
        obj.parent_type = "BONE"
        obj.parent_bone = bone.name
        # In BONE parenting, origin is at bone tail; push slightly along local +Y so bead sits on surface
        obj.location = Vector((0.0, 0.006, 0.0))
        obj.data.materials.append(mat)
        objs.append(obj)
    return objs


def _create_camera(name: str, pos: Tuple[float, float, float], target: Tuple[float, float, float], lens: float) -> Any:
    cam_data = bpy.data.cameras.new(name)
    cam_data.lens = lens
    cam_data.clip_start = 0.01
    cam_data.clip_end = 50.0
    cam_obj = bpy.data.objects.new(name, cam_data)
    bpy.context.scene.collection.objects.link(cam_obj)
    _aim_camera(cam_obj, pos, target, lens)
    return cam_obj


def _aim_camera(cam_obj: Any, pos: Tuple[float, float, float], target: Tuple[float, float, float], lens: Optional[float] = None) -> None:
    if lens is not None:
        cam_obj.data.lens = lens
    p = Vector(pos)
    t = Vector(target)
    cam_obj.location = p
    direction = t - p
    if direction.length < 1e-5:
        direction = Vector((0.0, 1.0, 0.0))
    cam_obj.rotation_euler = direction.to_track_quat("-Z", "Y").to_euler()


def configure_render_engine(
    scene: Any,
    engine: str = "eevee",
    res: Tuple[int, int] = (640, 480),
    fps: int = 15,
    eevee_samples: int = 8,
) -> str:
    """Configure Blender 5.3 headless rendering (BLENDER_EEVEE or BLENDER_WORKBENCH) cleanly."""
    r = scene.render
    r.resolution_x = int(res[0])
    r.resolution_y = int(res[1])
    r.resolution_percentage = 100
    r.fps = int(fps)
    r.fps_base = 1.0

    chosen = "BLENDER_WORKBENCH" if engine.lower().startswith("work") else "BLENDER_EEVEE"
    r.engine = chosen
    if chosen == "BLENDER_EEVEE":
        if hasattr(scene, "eevee"):
            if hasattr(scene.eevee, "taa_render_samples"):
                scene.eevee.taa_render_samples = max(4, int(eevee_samples))
            if hasattr(scene.eevee, "use_shadows"):
                scene.eevee.use_shadows = True
    else:
        if hasattr(scene, "display") and hasattr(scene.display, "shading"):
            scene.display.shading.light = "STUDIO"
            scene.display.shading.color_type = "VERTEX"
            scene.display.shading.show_specular_highlight = True
            scene.display.shading.show_cavity = True
    return chosen


def render_mp4_animation(
    scene: Any,
    cam_obj: Any,
    out_mp4: Path,
    frame_start: int,
    frame_end: int,
    frame_step: int,
    fps: int,
) -> Dict[str, Any]:
    """Render a headless H.264 MP4 animation clip in Blender 5.3."""
    out_mp4.parent.mkdir(parents=True, exist_ok=True)
    r = scene.render
    scene.camera = cam_obj
    scene.frame_start = int(frame_start)
    scene.frame_end = int(frame_end)
    scene.frame_step = max(1, int(frame_step))
    r.fps = int(fps)

    if hasattr(r.image_settings, "media_type"):
        r.image_settings.media_type = "VIDEO"
    else:
        r.image_settings.file_format = "FFMPEG"
    r.ffmpeg.format = "MPEG4"
    r.ffmpeg.codec = "H264"
    r.ffmpeg.constant_rate_factor = "MEDIUM"
    r.filepath = str(out_mp4)

    t0 = time.perf_counter()
    bpy.ops.render.render(animation=True)
    elapsed = time.perf_counter() - t0
    exists = out_mp4.is_file()
    size_bytes = out_mp4.stat().st_size if exists else 0
    return {
        "path": str(out_mp4),
        "exists": exists,
        "bytes": size_bytes,
        "elapsed_sec": round(elapsed, 3),
        "frame_range": [int(frame_start), int(frame_end)],
        "frame_step": int(frame_step),
        "fps": int(fps),
    }


def render_keyframe_contact_strip(
    scene: Any,
    cam_obj: Any,
    keyframe_indices: Sequence[int],
    out_png: Path,
    panel_res: Optional[Tuple[int, int]] = None,
) -> Dict[str, Any]:
    """
    Render 4 keyframe stills and stitch them horizontally into a crisp contact-sheet PNG
    using pure Python/NumPy + `bpy.data.images` (ZERO PIL dependency!).
    """
    out_png.parent.mkdir(parents=True, exist_ok=True)
    r = scene.render
    prev_res = (r.resolution_x, r.resolution_y)
    prev_cam = scene.camera
    prev_media = getattr(r.image_settings, "media_type", None)
    prev_fmt = r.image_settings.file_format

    t0 = time.perf_counter()
    panels: List[np.ndarray] = []
    try:
        scene.camera = cam_obj
        if panel_res is not None:
            r.resolution_x, r.resolution_y = int(panel_res[0]), int(panel_res[1])
        if hasattr(r.image_settings, "media_type"):
            r.image_settings.media_type = "IMAGE"
        r.image_settings.file_format = "PNG"

        with tempfile.TemporaryDirectory(prefix="backlot_kf_") as tmp_dir:
            for idx, kf in enumerate(keyframe_indices):
                scene.frame_set(int(kf))
                bpy.context.view_layer.update()
                tmp_png = os.path.join(tmp_dir, f"kf_{idx}.png")
                r.filepath = tmp_png
                bpy.ops.render.render(write_still=True)

                img = bpy.data.images.load(tmp_png)
                w, h = int(img.size[0]), int(img.size[1])
                buf = np.empty(w * h * 4, dtype=np.float32)
                img.pixels.foreach_get(buf)
                panels.append(buf.reshape((h, w, 4)).copy())
                bpy.data.images.remove(img)

        if not panels:
            raise RuntimeError("No panels rendered for contact strip")

        h, w, _ = panels[0].shape
        divider = np.full((h, 4, 4), (0.07, 0.08, 0.11, 1.0), dtype=np.float32)
        pieces: List[np.ndarray] = []
        for idx, p in enumerate(panels):
            if idx > 0:
                pieces.append(divider)
            pieces.append(p)
        stitched = np.concatenate(pieces, axis=1)
        out_h, out_w, _ = stitched.shape

        out_img = bpy.data.images.new(name=f"Strip_{out_png.stem}", width=out_w, height=out_h, alpha=True)
        out_img.pixels.foreach_set(stitched.ravel())
        out_img.filepath_raw = str(out_png)
        out_img.file_format = "PNG"
        out_img.save()
        bpy.data.images.remove(out_img)
    finally:
        scene.camera = prev_cam
        r.resolution_x, r.resolution_y = prev_res
        if prev_media is not None and hasattr(r.image_settings, "media_type"):
            r.image_settings.media_type = prev_media
        else:
            r.image_settings.file_format = prev_fmt

    elapsed = time.perf_counter() - t0
    exists = out_png.is_file()
    return {
        "path": str(out_png),
        "exists": exists,
        "bytes": out_png.stat().st_size if exists else 0,
        "keyframes": [int(k) for k in keyframe_indices],
        "dimensions": [int(out_w), int(out_h)],
        "elapsed_sec": round(elapsed, 3),
    }


def _eval_mesh_world_positions_and_normals(
    mesh_obj: Any,
    depsgraph: Any,
    subtract_offset: Tuple[float, float, float] = (0.0, 0.0, 0.0),
) -> Tuple[np.ndarray, np.ndarray]:
    """Evaluate a Blender mesh through depsgraph and return `(N, 3)` world positions & unit normals."""
    ev_obj = mesh_obj.evaluated_get(depsgraph)
    ev_mesh = ev_obj.to_mesh()
    try:
        n_verts = len(ev_mesh.vertices)
        co = np.empty(n_verts * 3, dtype=np.float64)
        no = np.empty(n_verts * 3, dtype=np.float64)
        ev_mesh.vertices.foreach_get("co", co)
        ev_mesh.vertices.foreach_get("normal", no)
        co = co.reshape((n_verts, 3))
        no = no.reshape((n_verts, 3))

        mat = np.array(ev_obj.matrix_world, dtype=np.float64)
        rot = mat[:3, :3]
        trans = mat[:3, 3]
        world_pos = co @ rot.T + trans - np.array(subtract_offset, dtype=np.float64)
        world_nrm = no @ rot.T
        lens = np.linalg.norm(world_nrm, axis=-1, keepdims=True)
        world_nrm = np.where(lens > 1e-8, world_nrm / np.maximum(lens, 1e-12), np.array([0.0, 0.0, 1.0]))
        return world_pos, world_nrm
    finally:
        ev_obj.to_mesh_clear()


def _extract_vertex_group_indices(mesh_obj: Any, group_names: Sequence[str], min_weight: float = 0.15) -> np.ndarray:
    """Return sorted vertex indices where the sum of weights in `group_names` is >= `min_weight`."""
    g_indices = {
        vg.index for vg in mesh_obj.vertex_groups if vg.name in group_names
    }
    if not g_indices:
        return np.array([], dtype=np.int64)
    hits: List[int] = []
    for v in mesh_obj.data.vertices:
        w = sum(g.weight for g in v.groups if g.group in g_indices)
        if w >= min_weight:
            hits.append(v.index)
    return np.array(hits, dtype=np.int64)


def _point_to_ray_perp_dist_mm(
    point: Tuple[float, float, float],
    origin: Tuple[float, float, float],
    unit_axis: Tuple[float, float, float],
) -> float:
    rel = _v_sub(point, origin)
    proj = _v_dot(rel, unit_axis)
    perp = _v_sub(rel, _v_scale(unit_axis, proj))
    return _v_len(perp) * 1000.0


def _iter_action_fcurves(act: Any) -> List[Any]:
    """Return all F-Curves in a Blender 4.x legacy Action or Blender 5.x layered/slotted Action."""
    if act is None:
        return []
    if hasattr(act, "fcurves"):
        return list(act.fcurves)
    out: List[Any] = []
    for layer in getattr(act, "layers", ()):
        for strip in getattr(layer, "strips", ()):
            if hasattr(strip, "channelbags"):
                for cb in strip.channelbags:
                    out.extend(cb.fcurves)
            elif hasattr(strip, "channelbag"):
                for slot in getattr(act, "slots", ()):
                    cb = strip.channelbag(slot)
                    if cb is not None:
                        out.extend(cb.fcurves)
    return out


def _set_all_actions_interpolation(interpolation: str = "LINEAR") -> int:
    """Set keyframe interpolation (e.g. `LINEAR`) on every F-Curve of every Action in `bpy.data.actions`."""
    total_fcurves = 0
    for act in bpy.data.actions:
        for fc in _iter_action_fcurves(act):
            total_fcurves += 1
            for kp in fc.keyframe_points:
                kp.interpolation = interpolation
            fc.update()
    return total_fcurves


def _ensure_quat_continuity(
    q: Any,
    prev_quats: Dict[Any, Any],
    key: Any,
) -> Any:
    qn = q.normalized()
    prev = prev_quats.get(key)
    if prev is not None and qn.dot(prev) < 0.0:
        qn = -qn
    prev_quats[key] = qn.copy()
    return qn


def _keyframe_armature_pose(
    arm_obj: Any,
    frame: int,
    bone_names: Sequence[str],
    prev_quats: Dict[Any, Any],
) -> None:
    """Insert `location`, sign-continuous `rotation_quaternion`, and `scale` keyframes on pose bones."""
    arm_name = arm_obj.name
    pbones = arm_obj.pose.bones
    for bname in bone_names:
        pb = pbones.get(bname)
        if pb is None:
            continue
        pb.rotation_mode = "QUATERNION"
        pb.rotation_quaternion = _ensure_quat_continuity(
            pb.rotation_quaternion, prev_quats, (arm_name, bname)
        )
        pb.keyframe_insert(data_path="location", frame=frame)
        pb.keyframe_insert(data_path="rotation_quaternion", frame=frame)
        pb.keyframe_insert(data_path="scale", frame=frame)


def _keyframe_object_xform(
    obj: Any,
    frame: int,
    prev_quats: Dict[Any, Any],
    include_scale: bool = True,
) -> None:
    """Insert object-level `location`, sign-continuous `rotation_quaternion`, and optional `scale` keyframes."""
    if obj.rotation_mode != "QUATERNION":
        q = obj.rotation_euler.to_quaternion()
        obj.rotation_mode = "QUATERNION"
        obj.rotation_quaternion = q
    obj.rotation_quaternion = _ensure_quat_continuity(
        obj.rotation_quaternion, prev_quats, ("OBJ", obj.name)
    )
    obj.keyframe_insert(data_path="location", frame=frame)
    obj.keyframe_insert(data_path="rotation_quaternion", frame=frame)
    if include_scale:
        obj.keyframe_insert(data_path="scale", frame=frame)


def _bake_mesh_shape_keys(
    mesh_obj: Any,
    rest_world_coords: np.ndarray,
    frame_coords_list: Sequence[np.ndarray],
) -> int:
    """
    Bake a clean `Basis` shape key plus per-frame relative Shape Keys (`f_001 .. f_NNN`)
    with `LINEAR` hat-function (`0 -> 1 -> 0`) value keyframes so opening the `.blend` file
    and pressing Spacebar plays full Tier 2 vertex deformation live with ZERO Python scripts.
    """
    mesh_data = mesh_obj.data
    mesh_data.vertices.foreach_set("co", rest_world_coords.astype(np.float32).ravel())
    mesh_data.update()

    basis = mesh_obj.shape_key_add(name="Basis", from_mix=False)
    basis.value = 0.0
    skeys = mesh_data.shape_keys
    skeys.use_relative = True
    mesh_obj.show_only_shape_key = False

    n_frames = len(frame_coords_list)
    for fi, coords in enumerate(frame_coords_list):
        f = fi + 1
        sk = mesh_obj.shape_key_add(name=f"f_{f:03d}", from_mix=False)
        sk.slider_min = 0.0
        sk.slider_max = 1.0
        sk.data.foreach_set("co", coords.astype(np.float32).ravel())
        if f > 1:
            sk.value = 0.0
            sk.keyframe_insert(data_path="value", frame=f - 1)
        sk.value = 1.0
        sk.keyframe_insert(data_path="value", frame=f)
        if f < n_frames:
            sk.value = 0.0
            sk.keyframe_insert(data_path="value", frame=f + 1)
        sk.value = 0.0

    return len(skeys.key_blocks)


def _apply_t2_heat_and_normals(
    mesh_data: Any,
    heat_rgba: np.ndarray,
    normals_f32: Optional[np.ndarray] = None,
) -> None:
    if "deform_heat" in mesh_data.color_attributes:
        mesh_data.color_attributes["deform_heat"].data.foreach_set(
            "color", heat_rgba.astype(np.float32, copy=False).ravel()
        )
    if normals_f32 is not None and hasattr(mesh_data, "normals_split_custom_set_from_vertices"):
        try:
            mesh_data.normals_split_custom_set_from_vertices(normals_f32.astype(np.float32, copy=False))
        except Exception:
            pass
    mesh_data.update()


def _remove_custom_normals(mesh_data: Any) -> None:
    if "custom_normal" in mesh_data.attributes:
        try:
            mesh_data.attributes.remove(mesh_data.attributes["custom_normal"])
        except Exception:
            pass
    mesh_data.update()


def _make_t2_heat_handler(
    mesh_data: Any,
    heat_frames: Sequence[np.ndarray],
    nrm_frames: Sequence[np.ndarray],
) -> Callable[..., None]:
    """Lightweight render-time handler updating `deform_heat` colors & split normals per frame."""
    n_frames = len(heat_frames)
    state = [-1]

    def _handler(scn: Any, depsgraph: Any = None) -> None:
        fi = max(0, min(n_frames - 1, int(scn.frame_current) - 1))
        if state[0] == fi:
            return
        state[0] = fi
        _apply_t2_heat_and_normals(mesh_data, heat_frames[fi], nrm_frames[fi])

    return _handler


# ---------------------------------------------------------------------------
# PART 1: Tier 1 Body Rig & Pack Audit (`stage_body_rig_audit`)
# ---------------------------------------------------------------------------
def stage_body_rig_audit(
    out_dir: Path,
    res: Tuple[int, int] = (640, 480),
    frame_step: int = 2,
    fps: int = 15,
    engine: str = "eevee",
    eevee_samples: int = 8,
    skip_render: bool = False,
    save_blend: bool = False,
) -> Dict[str, Any]:
    """Build & audit 46-bone Tier 1 rig, run 30-frame stress dance, export body pack, and render turntable."""
    t_stage = time.perf_counter()
    scene = reset_blender_scene()
    setup_studio_environment(scene, floor_z=0.0)
    chosen_engine = configure_render_engine(scene, engine=engine, res=res, fps=fps, eevee_samples=eevee_samples)

    # 1. Build 46-bone Tier 1 rig + dual mannequin with geodesic 4-bone weights
    arm_obj = kit.build_tier1_rig(name="Backlot_Tier1_Audit_Rig", include_probe_chain=True, clear_scene=False)
    mesh_obj, weight_audit = kit.build_tier1_test_mannequin(
        name="Backlot_Tier1_Dual_Mannequin",
        variant="dual",
        arm_obj=arm_obj,
        bind_weights=True,
    )
    assert weight_audit is not None

    # Rich studio clay exterior (`slot 0`) + dark matte recessed cavity interior (`slot 1`)
    _set_mannequin_materials(
        mesh_obj.data,
        _make_material("Audit_Mannequin_Clay", (0.48, 0.36, 0.29, 1.0), roughness=0.46),
        _make_cavity_material("Audit_Mannequin_CavityInterior"),
    )

    # Visible bone markers + corridor socket rings
    _create_bone_overlay_visuals(arm_obj)
    _create_socket_ring_marker("Audit_Oral_Ring", CANONICAL_ORAL_ENTRY_WORLD, CANONICAL_ORAL_INWARD_AXIS, 0.025, color=(0.15, 0.92, 0.95, 1.0))
    _create_socket_ring_marker("Audit_Pelvis_Ring", CANONICAL_PELVIS_ENTRY_WORLD, CANONICAL_PELVIS_INWARD_AXIS, 0.024, color=(0.25, 0.95, 0.48, 1.0))
    audit_title_obj = add_lane_label(scene, "BACKLOT TIER 1 RIG AUDIT (46 BONES)", (0.0, 0.0, 1.94), size=0.052)

    # 2. Verify all 46 bones exist (22 canonical + 24 helpers)
    arm_bones = {b.name for b in arm_obj.data.bones}
    canonical_names = set(kit.RAGE9_BIPED_V1_BONE_IDS.keys())
    helper_names = {hb.name for hb in kit.TIER1_HELPER_BONE_SPEC}
    missing_canonical = sorted(canonical_names - arm_bones)
    missing_helpers = sorted(helper_names - arm_bones)
    missing_active_helpers = sorted(helper_names - set(weight_audit["populated_aux_bones"]))

    rig_checks_passed = (
        len(arm_bones) == 46
        and not missing_canonical
        and not missing_helpers
        and weight_audit["unweighted_vertices"] == 0
        and weight_audit["max_influences_used"] <= 4
        and weight_audit["max_norm_error"] < 1e-5
        and not missing_active_helpers
    )

    # 3. Export drop-in Tier 1 Body Pack cleanly from rest pose before baking stress-dance Actions
    reset_armature_pose(arm_obj)
    bpy.context.view_layer.update()
    deps = bpy.context.evaluated_depsgraph_get()
    rest_pos, _ = _eval_mesh_world_positions_and_normals(mesh_obj, deps)
    rest_min_foot_z_mm = float(np.min(rest_pos[:, 2])) * 1000.0

    pack_dir = out_dir / "exported_body_pack"
    export_report = kit.export_body_pack(
        out_dir=pack_dir,
        mesh_obj=mesh_obj,
        arm_obj=arm_obj,
        body_id="backlot.tier1-qa-mannequin",
        name="Backlot Tier 1 QA Mannequin",
        variant="dual",
    )
    profile_path = pack_dir / "body_profile.toml"
    oral_bsdf_path = pack_dir / "sdfs" / "head_oral.bsdf"
    pelvis_bsdf_path = pack_dir / "sdfs" / "pelvis_corridor.bsdf"

    parsed_toml = tomllib.loads(profile_path.read_text(encoding="utf-8"))
    oral_dec = kit.decode_bsdf_bytes(oral_bsdf_path.read_bytes())
    pelvis_dec = kit.decode_bsdf_bytes(pelvis_bsdf_path.read_bytes())
    pack_valid = (
        parsed_toml.get("schema_version") == 1
        and oral_dec["parent_bone_id"] == kit.RAGE9_BIPED_V1_BONE_IDS["SKEL_Head"]
        and pelvis_dec["parent_bone_id"] == kit.RAGE9_BIPED_V1_BONE_IDS["SKEL_Pelvis"]
        and min(oral_dec["voxels"]) < 0 < max(oral_dec["voxels"])
        and min(pelvis_dec["voxels"]) < 0 < max(pelvis_dec["voxels"])
    )

    # 4. Bake 30-Frame Rig Calibration Stress Dance + 360-deg Turntable into REAL Blender Actions
    rest_mats, chain_align_quats = _build_bone_rest_frames(arm_obj)

    edges = np.array([(e.vertices[0], e.vertices[1]) for e in mesh_obj.data.edges], dtype=np.int64)
    rest_edge_lens = np.linalg.norm(rest_pos[edges[:, 1]] - rest_pos[edges[:, 0]], axis=-1)
    valid_edges = rest_edge_lens > 1e-4

    zone_groups = {
        "jaw_and_lips": ["FACIAL_jaw", "FACIAL_lipUpper", "FACIAL_lipLower", "FACIAL_lipCornerL", "FACIAL_lipCornerR"],
        "cheek_and_throat": ["FACIAL_cheekL", "FACIAL_cheekR", "FACIAL_throatBulge"],
        "chest_and_belly": ["AUX_chest_L", "AUX_chest_R", "AUX_belly_upper", "AUX_belly_lower"],
        "glute_and_pelvis_corridor": [
            "AUX_glute_L", "AUX_glute_R", "AUX_pelvis_anterior",
            "AUX_pelvis_orifice_upper", "AUX_pelvis_orifice_lower",
            "AUX_pelvis_orifice_L", "AUX_pelvis_orifice_R",
            "AUX_pelvis_canal_01", "AUX_pelvis_canal_02",
        ],
        "probe_chain": ["AUX_genital_01", "AUX_genital_02", "AUX_genital_03"],
    }
    zone_vert_indices = {
        zname: _extract_vertex_group_indices(mesh_obj, bnames, min_weight=0.15)
        for zname, bnames in zone_groups.items()
    }

    def _bell(frame: int, f0: int, f1: int) -> float:
        if frame < f0 or frame > f1:
            return 0.0
        u = (frame - f0) / max(1.0, float(f1 - f0))
        return math.sin(u * math.pi)

    def _stress_deltas_for_frame(f: int) -> List[BoneDelta]:
        deltas: List[BoneDelta] = []
        # 1..6: Jaw open/close + lip ring stretch (calibrated for fine 2.3 mm sculpted lip slit)
        w_jaw = _bell(f, 1, 6)
        if w_jaw > 1e-4:
            deltas.extend([
                BoneDelta("FACIAL_jaw", rotation_xyzw=_euler_deg_to_xyzw(20.0 * w_jaw, 0.0, 0.0)),
                BoneDelta("FACIAL_lipUpper", translation=(0.0, -0.0025 * w_jaw, 0.0065 * w_jaw)),
                BoneDelta("FACIAL_lipLower", translation=(0.0, -0.0025 * w_jaw, -0.0065 * w_jaw)),
                BoneDelta("FACIAL_lipCornerL", translation=(0.006 * w_jaw, 0.0, 0.0)),
                BoneDelta("FACIAL_lipCornerR", translation=(-0.006 * w_jaw, 0.0, 0.0)),
            ])
        # 7..12: Cheek & throat bulge
        w_chk = _bell(f, 7, 12)
        if w_chk > 1e-4:
            deltas.extend([
                BoneDelta("FACIAL_cheekL", translation=(0.013 * w_chk, -0.006 * w_chk, 0.0)),
                BoneDelta("FACIAL_cheekR", translation=(-0.013 * w_chk, -0.006 * w_chk, 0.0)),
                BoneDelta("FACIAL_throatBulge", translation=(0.0, -0.012 * w_chk, -0.003 * w_chk)),
            ])
        # 13..18: Chest & belly soft-tissue squash/stretch
        w_tr = _bell(f, 13, 18)
        if w_tr > 1e-4:
            sy = 1.0 - 0.12 * w_tr
            sxz = 1.0 / math.sqrt(sy)
            deltas.extend([
                BoneDelta("AUX_chest_L", translation=(0.005 * w_tr, -0.014 * w_tr, 0.010 * w_tr), scale=(sxz, sy, sxz)),
                BoneDelta("AUX_chest_R", translation=(-0.005 * w_tr, -0.014 * w_tr, 0.010 * w_tr), scale=(sxz, sy, sxz)),
                BoneDelta("AUX_belly_upper", translation=(0.0, -0.013 * w_tr, 0.004 * w_tr), scale=(1.0 + 0.08 * w_tr, 1.0, 1.0 + 0.08 * w_tr)),
                BoneDelta("AUX_belly_lower", translation=(0.0, -0.014 * w_tr, -0.004 * w_tr), scale=(1.0 + 0.08 * w_tr, 1.0, 1.0 + 0.08 * w_tr)),
            ])
        # 19..24: Glute wave + pelvic orifice dilation + pelvic canal expansion
        w_pel = _bell(f, 19, 24)
        if w_pel > 1e-4:
            phase = (f - 19) / 5.0
            gl_l = math.sin(phase * math.pi)
            gl_r = math.sin(max(0.0, (phase - 0.15) / 0.85) * math.pi)
            deltas.extend([
                BoneDelta("AUX_glute_L", translation=(0.006 * gl_l, 0.016 * gl_l, -0.005 * gl_l), scale=(1.06, 0.90, 1.06)),
                BoneDelta("AUX_glute_R", translation=(-0.006 * gl_r, 0.016 * gl_r, -0.005 * gl_r), scale=(1.06, 0.90, 1.06)),
                BoneDelta("AUX_pelvis_anterior", translation=(0.0, -0.013 * w_pel, 0.004 * w_pel)),
                BoneDelta("AUX_pelvis_orifice_upper", translation=(0.0, 0.0, 0.010 * w_pel)),
                BoneDelta("AUX_pelvis_orifice_lower", translation=(0.0, 0.0, -0.010 * w_pel)),
                BoneDelta("AUX_pelvis_orifice_L", translation=(0.010 * w_pel, 0.0, 0.0)),
                BoneDelta("AUX_pelvis_orifice_R", translation=(-0.010 * w_pel, 0.0, 0.0)),
                BoneDelta("AUX_pelvis_canal_01", scale=(1.0 + 0.24 * w_pel, 1.0, 1.0 + 0.24 * w_pel)),
                BoneDelta("AUX_pelvis_canal_02", scale=(1.0 + 0.26 * w_pel, 1.0, 1.0 + 0.26 * w_pel)),
            ])
        # 25..30: 3-segment probe chain S-bend
        w_pr = _bell(f, 25, 30)
        if w_pr > 1e-4:
            deltas.extend([
                BoneDelta("AUX_genital_01", rotation_xyzw=_euler_deg_to_xyzw(18.0 * w_pr, 0.0, 8.0 * w_pr)),
                BoneDelta("AUX_genital_02", rotation_xyzw=_euler_deg_to_xyzw(-14.0 * w_pr, 0.0, -10.0 * w_pr)),
                BoneDelta("AUX_genital_03", rotation_xyzw=_euler_deg_to_xyzw(16.0 * w_pr, 0.0, 8.0 * w_pr)),
            ])
        return deltas

    cam_obj = _create_camera("Audit_Turntable_Cam", (0.0, -2.95, 1.12), (0.0, 0.0, 1.00), 35.0)
    cam_obj.rotation_mode = "QUATERNION"
    audit_title_obj.rotation_mode = "QUATERNION"

    # Bake native keyframes across frames 1..30 (ZERO frame handlers required!)
    baked_helper_bones = sorted(helper_names)
    prev_quats: Dict[Any, Any] = {}
    for f in range(1, 31):
        apply_bone_deltas_to_armature(arm_obj, _stress_deltas_for_frame(f), rest_mats, chain_align_quats)
        _keyframe_armature_pose(arm_obj, f, baked_helper_bones, prev_quats)

        ang = ((f - 1) / 29.0) * 2.0 * math.pi - 0.15
        radius = 2.95
        cx = radius * math.sin(ang)
        cy = -radius * math.cos(ang)
        cam_pos = Vector((cx, cy, 1.12))
        cam_dir = Vector((0.0, 0.0, 1.00)) - cam_pos
        cam_obj.location = cam_pos
        cam_obj.rotation_quaternion = cam_dir.to_track_quat("-Z", "Y").normalized()
        _keyframe_object_xform(cam_obj, f, prev_quats, include_scale=False)

        audit_title_obj.rotation_quaternion = Euler((math.pi * 0.5, 0.0, ang), "XYZ").to_quaternion()
        _keyframe_object_xform(audit_title_obj, f, prev_quats, include_scale=False)

    baked_fcurve_count = _set_all_actions_interpolation("LINEAR")
    baked_actions_count = len(bpy.data.actions)
    assert baked_actions_count > 0, "stage_body_rig_audit failed to bake Blender Actions"

    # Evaluate baked Actions across all 30 frames (proves native playback drives every helper zone!)
    nan_or_inf_verts = 0
    max_edge_stretch_ratio = 1.0
    zone_max_disp_mm: Dict[str, float] = {z: 0.0 for z in zone_groups}

    for f in range(1, 31):
        scene.frame_set(f)
        bpy.context.view_layer.update()
        deps = bpy.context.evaluated_depsgraph_get()
        cur_pos, _ = _eval_mesh_world_positions_and_normals(mesh_obj, deps)
        if not np.all(np.isfinite(cur_pos)):
            nan_or_inf_verts += int(np.sum(~np.all(np.isfinite(cur_pos), axis=-1)))
            continue
        cur_edge_lens = np.linalg.norm(cur_pos[edges[:, 1]] - cur_pos[edges[:, 0]], axis=-1)
        ratios = cur_edge_lens[valid_edges] / rest_edge_lens[valid_edges]
        frame_max_ratio = float(np.max(ratios)) if ratios.size > 0 else 1.0
        if frame_max_ratio > max_edge_stretch_ratio:
            max_edge_stretch_ratio = frame_max_ratio

        disp_mm = np.linalg.norm(cur_pos - rest_pos, axis=-1) * 1000.0
        for zname, vidx in zone_vert_indices.items():
            if vidx.size > 0:
                zone_max_disp_mm[zname] = max(zone_max_disp_mm[zname], float(np.max(disp_mm[vidx])))

    stress_dance_passed = (
        nan_or_inf_verts == 0
        and max_edge_stretch_ratio < 3.0
        and all(v > 0.5 for v in zone_max_disp_mm.values())
    )

    renders: Dict[str, Any] = {}
    if not skip_render:
        renders["rig_audit_turntable_mp4"] = render_mp4_animation(
            scene,
            cam_obj,
            out_dir / "rig_audit_turntable.mp4",
            frame_start=1,
            frame_end=30,
            frame_step=frame_step,
            fps=fps,
        )
        renders["rig_audit_keyframes_png"] = render_keyframe_contact_strip(
            scene,
            cam_obj,
            [3, 15, 21, 27],
            out_dir / "rig_audit_keyframes.png",
            panel_res=(max(240, res[0] // 2), max(180, res[1] // 2)),
        )

    _clear_active_handlers()
    if save_blend:
        assert len(bpy.data.actions) > 0, "Expected baked Actions before saving stage_rig_audit.blend"
        scene.camera = cam_obj
        scene.frame_start = 1
        scene.frame_end = 30
        scene.frame_step = 1
        scene.render.fps = 30
        scene.frame_set(1)
        bpy.ops.wm.save_as_mainfile(filepath=str(out_dir / "stage_rig_audit.blend"))

    return {
        "passed": bool(rig_checks_passed and stress_dance_passed and pack_valid and baked_actions_count > 0),
        "engine": chosen_engine,
        "bone_count": len(arm_bones),
        "canonical_bone_count": len(canonical_names) - len(missing_canonical),
        "helper_bone_count": len(helper_names) - len(missing_helpers),
        "missing_canonical_bones": missing_canonical,
        "missing_helper_bones": missing_helpers,
        "missing_active_helper_bones": missing_active_helpers,
        "rest_min_foot_z_mm": round(rest_min_foot_z_mm, 3),
        "baked_actions_count": baked_actions_count,
        "baked_fcurve_count": baked_fcurve_count,
        "weight_audit": {
            "vertex_count": weight_audit["vertex_count"],
            "unweighted_vertices": weight_audit["unweighted_vertices"],
            "max_influences_used": weight_audit["max_influences_used"],
            "max_norm_error": round(float(weight_audit["max_norm_error"]), 8),
            "populated_aux_count": weight_audit["populated_aux_count"],
            "passed": weight_audit["passed"],
        },
        "stress_dance": {
            "frames": 30,
            "nan_or_inf_vertices": nan_or_inf_verts,
            "max_edge_stretch_ratio": round(max_edge_stretch_ratio, 4),
            "zone_max_displacement_mm": {k: round(v, 3) for k, v in zone_max_disp_mm.items()},
            "passed": stress_dance_passed,
        },
        "exported_body_pack": {
            "dir": str(pack_dir),
            "valid": pack_valid,
            "body_id": parsed_toml.get("body", {}).get("id"),
            "oral_bsdf_bytes": oral_bsdf_path.stat().st_size,
            "oral_bsdf_checksum": export_report["bsdfs"]["head_oral"]["checksum_hex"],
            "pelvis_bsdf_bytes": pelvis_bsdf_path.stat().st_size,
            "pelvis_bsdf_checksum": export_report["bsdfs"]["pelvis_corridor"]["checksum_hex"],
            "metrics_mm": export_report["metrics_mm"],
        },
        "renders": renders,
        "elapsed_sec": round(time.perf_counter() - t_stage, 3),
    }


# ---------------------------------------------------------------------------
# PART 2: Mouth / Oral Corridor Penetration Physics QA (`stage_mouth_corridor`)
# ---------------------------------------------------------------------------
def stage_mouth_corridor(
    trace: NormalizedCorridorTrace,
    out_dir: Path,
    res: Tuple[int, int] = (640, 480),
    frame_step: int = 2,
    fps: int = 15,
    engine: str = "eevee",
    eevee_samples: int = 8,
    skip_render: bool = False,
    save_blend: bool = False,
) -> Dict[str, Any]:
    """Side-by-side Tier 1 (46-bone rig) vs Tier 2 (22-bone vanilla + GPU deform mirror) oral QA."""
    t_stage = time.perf_counter()
    scene = reset_blender_scene()
    setup_studio_environment(scene, floor_z=0.0)
    chosen_engine = configure_render_engine(scene, engine=engine, res=res, fps=fps, eevee_samples=eevee_samples)

    lane_x = 0.45
    left_offset = (-lane_x, 0.0, 0.0)
    right_offset = (lane_x, 0.0, 0.0)

    # --- Left Lane (-0.45 m): Tier 1 46-Bone Rigged Receiver ---
    arm_t1 = kit.build_tier1_rig(name="Mouth_Tier1_Arm", include_probe_chain=False, clear_scene=False)
    mesh_t1, _ = kit.build_tier1_test_mannequin(
        name="Mouth_Tier1_Mesh", variant="receiver", arm_obj=arm_t1, bind_weights=True
    )
    mat_cavity_opaque = _make_cavity_material("Mouth_CavityInterior")
    _set_mannequin_materials(
        mesh_t1.data,
        _make_material("Mouth_Tier1_Clay", (0.50, 0.38, 0.31, 1.0), roughness=0.45),
        mat_cavity_opaque,
    )
    arm_t1.location = Vector(left_offset)

    # --- Right Lane (+0.45 m): Tier 2 22-Bone Vanilla Rig (ZERO helper bones) ---
    arm_t2 = build_vanilla_22_rig(name="Mouth_Tier2_Vanilla_Arm")
    mesh_t2_base, _ = kit.build_tier1_test_mannequin(
        name="Mouth_Tier2_Base_Mesh", variant="receiver", arm_obj=arm_t2, bind_weights=True
    )
    arm_t2.location = Vector(right_offset)
    mesh_t2_base.hide_render = True
    mesh_t2_base.hide_viewport = False

    # Visible Tier 2 Deformed Mesh (post-skinning GPU deform field mirror + Shape Keys + heat vertex colors)
    mesh_t2_deform_data = mesh_t2_base.data.copy()
    mesh_t2_deform_data.name = "Mouth_Tier2_Deformed_MeshData"
    mesh_t2_deform = bpy.data.objects.new("Mouth_Tier2_Deformed_Mesh", mesh_t2_deform_data)
    scene.collection.objects.link(mesh_t2_deform)
    mesh_t2_deform.location = Vector((0.0, 0.0, 0.0))
    mesh_t2_deform_data.color_attributes.new(name="deform_heat", type="FLOAT_COLOR", domain="POINT")
    _set_mannequin_materials(
        mesh_t2_deform_data,
        _make_material(
            "Mouth_Tier2_HeatMat",
            (0.32, 0.36, 0.42, 1.0),
            roughness=0.45,
            use_vertex_color_attr="deform_heat",
        ),
        mat_cavity_opaque,
    )

    # Probe cylinders + corridor entry rings on both lanes
    f0 = trace.frames[0]
    ref_probe_len = max(0.08, _v_len(_v_sub(f0.probe_tip_world, f0.probe_base_world)))
    ref_base_r = f0.probe_segment_radii_m[0] if f0.probe_segment_radii_m else f0.probe_radius_m
    ref_tip_r = f0.probe_segment_radii_m[-1] if f0.probe_segment_radii_m else f0.probe_radius_m * 0.85

    probe_left = _create_tapered_probe_mesh(
        "Mouth_Probe_Left", length_m=ref_probe_len, base_radius_m=ref_base_r, tip_radius_m=ref_tip_r,
        color=(0.14, 0.80, 0.92, 1.0), alpha=0.46, emission_strength=0.22
    )
    probe_right = _create_tapered_probe_mesh(
        "Mouth_Probe_Right", length_m=ref_probe_len, base_radius_m=ref_base_r, tip_radius_m=ref_tip_r,
        color=(0.14, 0.80, 0.92, 1.0), alpha=0.46, emission_strength=0.22
    )
    ring_left = _create_socket_ring_marker(
        "Mouth_Ring_Left", _v_add(f0.corridor_entry_world, left_offset), f0.corridor_inward_axis, 0.024,
        color=(0.20, 0.94, 0.54, 1.0)
    )
    ring_right = _create_socket_ring_marker(
        "Mouth_Ring_Right", _v_add(f0.corridor_entry_world, right_offset), f0.corridor_inward_axis, 0.024,
        color=(0.20, 0.94, 0.54, 1.0)
    )

    # Sized cleanly so both labels stay 100% unclipped inside Mouth_Wide_Cam & Mouth_Closeup_Cam
    add_lane_label(scene, "TIER 1: 46-BONE RIG", (-lane_x, -0.05, 1.87), color=(0.95, 0.88, 0.78, 1.0), size=0.029)
    add_lane_label(scene, "TIER 2: VANILLA + DEFORM", (lane_x, -0.05, 1.87), color=(0.98, 0.65, 0.32, 1.0), size=0.029)

    # Precompute bone lookups, rest frames, and anatomical vertex masks
    str_map_t1, id_map_t1 = _build_bone_lookup([b.name for b in arm_t1.data.bones])
    canonical_bone_set = set(kit.RAGE9_BIPED_V1_BONE_IDS.keys())
    rest_t1, align_t1 = _build_bone_rest_frames(arm_t1)
    rest_t2, align_t2 = _build_bone_rest_frames(arm_t2)

    parsed_target_deltas = [
        parse_bone_delta_collection(fr.target_bone_deltas, str_map_t1, id_map_t1)
        for fr in trace.frames
    ]
    trace_poses_arms = any(
        d.bone in ("SKEL_L_UpperArm", "SKEL_R_UpperArm")
        for frame_deltas in parsed_target_deltas
        for d in frame_deltas
    )
    use_relax_arms = not trace_poses_arms

    # Vertex masks for exact anatomical & spillover measurements
    lip_vidx = _extract_vertex_group_indices(
        mesh_t1, ["FACIAL_lipUpper", "FACIAL_lipLower", "FACIAL_lipCornerL", "FACIAL_lipCornerR"], min_weight=0.15
    )
    cheek_vidx = _extract_vertex_group_indices(mesh_t1, ["FACIAL_cheekL", "FACIAL_cheekR"], min_weight=0.15)
    throat_vidx = _extract_vertex_group_indices(mesh_t1, ["FACIAL_throatBulge"], min_weight=0.15)

    bpy.context.view_layer.update()
    deps_rest = bpy.context.evaluated_depsgraph_get()
    rest_t1_pos, _ = _eval_mesh_world_positions_and_normals(mesh_t1, deps_rest, subtract_offset=left_offset)
    rest_t2_world_pos, _ = _eval_mesh_world_positions_and_normals(mesh_t2_base, deps_rest)
    pelvis_mask = (rest_t1_pos[:, 2] >= 0.78) & (rest_t1_pos[:, 2] <= 1.15)
    pelvis_vidx = np.flatnonzero(pelvis_mask)

    n_frames = len(trace.frames)
    right_off_np = np.array(right_offset, dtype=np.float64)

    # Determine full set of animated bones on Tier 1 and Tier 2 rigs for crisp Action baking
    t1_anim_bones = sorted(
        {d.bone for fd in parsed_target_deltas for d in fd if d.bone in arm_t1.pose.bones}
        | ({"SKEL_L_UpperArm", "SKEL_R_UpperArm"} if use_relax_arms else set())
    )
    t2_anim_bones = [b for b in t1_anim_bones if b in canonical_bone_set and b in arm_t2.pose.bones]

    # Full-resolution metric sweep + REAL Action & Shape Key baking across every frame 1..N
    tier1_max_lip_mm = 0.0
    tier1_max_cheek_mm = 0.0
    tier1_max_throat_mm = 0.0
    tier1_pelvis_spill_mm = 0.0
    tier2_max_disp_mm = 0.0
    tier2_peak_deformed_verts = 0
    tier2_unique_deformed = np.zeros((rest_t1_pos.shape[0],), dtype=bool)
    tier2_pelvis_spill_mm = 0.0
    probe_align_err_mm = 0.0
    engaged_frames = 0
    target_min_foot_z_mm = float("inf")
    target_max_foot_z_mm = float("-inf")
    peak_depth_fi = 0
    peak_depth_val = float("-inf")
    peak_t2_disp_fi = 0
    peak_t2_disp_val = -1.0

    t2_frame_coords: List[np.ndarray] = []
    t2_heat_frames: List[np.ndarray] = []
    t2_nrm_frames: List[np.ndarray] = []
    prev_quats: Dict[Any, Any] = {}

    for fi in range(n_frames):
        f = fi + 1
        fr = trace.frames[fi]
        deltas = parsed_target_deltas[fi]

        # 1. Exact pure Tier 1 helper-bone isolation on the SAME mesh (`mesh_t1`):
        #    (a) Pose ONLY canonical 22 bones -> evaluate `t1_canonical_pos`
        apply_bone_deltas_to_armature(
            arm_t1, deltas, rest_t1, align_t1, allowed_bones=canonical_bone_set, relax_arms=use_relax_arms
        )
        bpy.context.view_layer.update()
        view_dg = bpy.context.evaluated_depsgraph_get()
        view_dg.update()
        t1_canonical_pos, _ = _eval_mesh_world_positions_and_normals(mesh_t1, view_dg, subtract_offset=left_offset)

        #    (b) Pose ALL 46 bones (canonical + helpers) -> evaluate `t1_full_pos`
        apply_bone_deltas_to_armature(arm_t1, deltas, rest_t1, align_t1, relax_arms=use_relax_arms)
        apply_bone_deltas_to_armature(
            arm_t2, deltas, rest_t2, align_t2, allowed_bones=canonical_bone_set, relax_arms=use_relax_arms
        )

        # 2. Orient left/right probes + corridor entry rings per frame
        r_scale = fr.probe_radius_m / max(ref_base_r, 1e-4)
        _orient_probe_object(
            probe_left,
            _v_add(fr.probe_base_world, left_offset),
            _v_add(fr.probe_tip_world, left_offset),
            ref_probe_len,
            radius_scale=r_scale,
        )
        _orient_probe_object(
            probe_right,
            _v_add(fr.probe_base_world, right_offset),
            _v_add(fr.probe_tip_world, right_offset),
            ref_probe_len,
            radius_scale=r_scale,
        )
        _orient_ring_marker(ring_left, _v_add(fr.corridor_entry_world, left_offset), fr.corridor_inward_axis)
        _orient_ring_marker(ring_right, _v_add(fr.corridor_entry_world, right_offset), fr.corridor_inward_axis)

        # 3. Bake native Blender Action keyframes on posed bones & moving objects
        _keyframe_armature_pose(arm_t1, f, t1_anim_bones, prev_quats)
        _keyframe_armature_pose(arm_t2, f, t2_anim_bones, prev_quats)
        _keyframe_object_xform(probe_left, f, prev_quats, include_scale=True)
        _keyframe_object_xform(probe_right, f, prev_quats, include_scale=True)
        _keyframe_object_xform(ring_left, f, prev_quats, include_scale=False)
        _keyframe_object_xform(ring_right, f, prev_quats, include_scale=False)

        # 4. Evaluate full Tier 1 mesh & Tier 2 vanilla base mesh -> GPU deform mirror
        bpy.context.view_layer.update()
        view_dg = bpy.context.evaluated_depsgraph_get()
        view_dg.update()
        t1_full_pos, _ = _eval_mesh_world_positions_and_normals(mesh_t1, view_dg, subtract_offset=left_offset)
        base_pos, base_nrm = _eval_mesh_world_positions_and_normals(mesh_t2_base, view_dg, subtract_offset=right_offset)
        def_pos, def_nrm, disp_m = evaluate_deform_mesh_numpy(base_pos, base_nrm, fr.deform_fields)

        t2_frame_coords.append((def_pos + right_off_np).astype(np.float32))
        t2_disp_mm = disp_m * 1000.0
        t2_heat_frames.append(_color_for_displacement_mm(t2_disp_mm))
        t2_nrm_frames.append(def_nrm.astype(np.float32))

        # 5. Pure helper-bone displacement & grounded-foot metrics
        t1_helper_disp_mm = np.linalg.norm(t1_full_pos - t1_canonical_pos, axis=-1) * 1000.0
        frame_foot_z_mm = float(np.min(t1_full_pos[:, 2])) * 1000.0
        target_min_foot_z_mm = min(target_min_foot_z_mm, frame_foot_z_mm)
        target_max_foot_z_mm = max(target_max_foot_z_mm, frame_foot_z_mm)

        if lip_vidx.size > 0:
            tier1_max_lip_mm = max(tier1_max_lip_mm, float(np.max(t1_helper_disp_mm[lip_vidx])))
        if cheek_vidx.size > 0:
            tier1_max_cheek_mm = max(tier1_max_cheek_mm, float(np.max(t1_helper_disp_mm[cheek_vidx])))
        if throat_vidx.size > 0:
            tier1_max_throat_mm = max(tier1_max_throat_mm, float(np.max(t1_helper_disp_mm[throat_vidx])))
        if pelvis_vidx.size > 0:
            tier1_pelvis_spill_mm = max(tier1_pelvis_spill_mm, float(np.max(t1_helper_disp_mm[pelvis_vidx])))
            tier2_pelvis_spill_mm = max(tier2_pelvis_spill_mm, float(np.max(t2_disp_mm[pelvis_vidx])))

        frame_t2_max_mm = float(np.max(t2_disp_mm))
        if frame_t2_max_mm > peak_t2_disp_val:
            peak_t2_disp_val = frame_t2_max_mm
            peak_t2_disp_fi = fi
        tier2_max_disp_mm = max(tier2_max_disp_mm, frame_t2_max_mm)
        deformed_now = t2_disp_mm > 0.1
        tier2_peak_deformed_verts = max(tier2_peak_deformed_verts, int(np.sum(deformed_now)))
        tier2_unique_deformed |= deformed_now

        if fr.depth_m > peak_depth_val:
            peak_depth_val = fr.depth_m
            peak_depth_fi = fi

        if fr.entry_contact or fr.depth_m > 0.002:
            engaged_frames += 1
            if fr.corridor_spline_tip_world is not None:
                err_mm = _v_len(_v_sub(fr.probe_tip_world, fr.corridor_spline_tip_world)) * 1000.0
            else:
                err_mm = _point_to_ray_perp_dist_mm(fr.probe_tip_world, fr.corridor_entry_world, fr.corridor_inward_axis)
            probe_align_err_mm = max(probe_align_err_mm, err_mm)

    # Bake Tier 2 per-frame Shape Keys (`Basis` + `f_001..f_NNN`) so playback works natively in Blender!
    tier2_shape_key_count = _bake_mesh_shape_keys(mesh_t2_deform, rest_t2_world_pos, t2_frame_coords)
    # Hide base vanilla mesh from viewport too so there is zero double-mesh Z-fighting in Blender UI
    mesh_t2_base.hide_viewport = True
    mesh_t2_base.hide_render = True

    baked_fcurve_count = _set_all_actions_interpolation("LINEAR")
    baked_actions_count = len(bpy.data.actions)
    assert baked_actions_count > 0, "stage_mouth_corridor failed to bake Blender Actions"
    assert tier2_shape_key_count == n_frames + 1

    # Register lightweight `frame_change_pre` (+ `post` fallback) ONLY for `deform_heat` during headless render
    heat_handler = _make_t2_heat_handler(mesh_t2_deform_data, t2_heat_frames, t2_nrm_frames)
    _register_frame_handler(heat_handler, pre=True, post=True)

    # Unobstructed Pass-3 cameras framing BOTH Left (Tier 1) & Right (Tier 2) heads/mouths/labels cleanly
    cam_wide = _create_camera("Mouth_Wide_Cam", (0.0, -2.10, 1.66), (0.0, -0.05, 1.54), 38.0)
    cam_side = _create_camera("Mouth_Side_Cam", (1.25, -0.78, 1.68), (0.0, -0.08, 1.65), 44.0)
    cam_close = _create_camera("Mouth_Closeup_Cam", (0.0, -1.56, 1.69), (0.0, -0.08, 1.67), 39.0)

    renders: Dict[str, Any] = {}
    if not skip_render:
        renders["mouth_wide_comparison_mp4"] = render_mp4_animation(
            scene, cam_wide, out_dir / "mouth_wide_comparison.mp4", 1, n_frames, frame_step, fps
        )
        renders["mouth_side_profile_mp4"] = render_mp4_animation(
            scene, cam_side, out_dir / "mouth_side_profile.mp4", 1, n_frames, frame_step, fps
        )
        renders["mouth_closeup_mp4"] = render_mp4_animation(
            scene, cam_close, out_dir / "mouth_closeup.mp4", 1, n_frames, frame_step, fps
        )
        kfs = sorted({
            1,
            max(1, int(round(1 + (n_frames - 1) * 0.25))),
            max(1, min(n_frames, peak_depth_fi + 1)),
            max(1, int(round(1 + (n_frames - 1) * 0.78))),
        })
        while len(kfs) < 4:
            cand = min(n_frames, kfs[-1] + 1)
            if cand not in kfs:
                kfs.append(cand)
            else:
                break
        renders["mouth_keyframes_png"] = render_keyframe_contact_strip(
            scene,
            cam_close,
            kfs[:4],
            out_dir / "mouth_keyframes.png",
            panel_res=(max(240, res[0] // 2), max(180, res[1] // 2)),
        )

    # Clear render-time handlers, remove static custom split normals so Shape Keys recompute live
    # smooth normals on playback, and bake peak-frame `deform_heat` statically into the saved `.blend`.
    _clear_active_handlers()
    _remove_custom_normals(mesh_t2_deform_data)
    _apply_t2_heat_and_normals(mesh_t2_deform_data, t2_heat_frames[peak_t2_disp_fi], None)

    if save_blend:
        assert len(bpy.data.actions) > 0, "Expected baked Actions before saving stage_mouth_corridor.blend"
        scene.camera = cam_wide
        scene.frame_start = 1
        scene.frame_end = n_frames
        scene.frame_step = 1
        scene.render.fps = int(round(trace.fps))
        scene.frame_set(1)
        bpy.ops.wm.save_as_mainfile(filepath=str(out_dir / "stage_mouth_corridor.blend"))

    passed = (
        tier1_max_lip_mm > 0.5
        and tier2_max_disp_mm > 0.5
        and tier2_peak_deformed_verts > 0
        and tier1_pelvis_spill_mm < 0.25
        and tier2_pelvis_spill_mm < 0.25
        and baked_actions_count > 0
        and tier2_shape_key_count == n_frames + 1
    )

    return {
        "passed": passed,
        "engine": chosen_engine,
        "trace_source": trace.source_path,
        "is_synthetic_trace": trace.is_synthetic,
        "trace_alignment_offset_m": [round(c, 4) for c in trace.trace_alignment_offset_m],
        "frame_count": n_frames,
        "engaged_frames": engaged_frames,
        "baked_actions_count": baked_actions_count,
        "baked_fcurve_count": baked_fcurve_count,
        "tier2_shape_key_count": tier2_shape_key_count,
        "target_min_foot_z_mm": round(target_min_foot_z_mm, 3),
        "target_max_foot_z_mm": round(target_max_foot_z_mm, 3),
        "tier1_max_lip_dilation_mm": round(tier1_max_lip_mm, 3),
        "tier1_max_cheek_bulge_mm": round(tier1_max_cheek_mm, 3),
        "tier1_max_throat_bulge_mm": round(tier1_max_throat_mm, 3),
        "tier1_pelvis_spillover_mm": round(tier1_pelvis_spill_mm, 4),
        "tier2_max_vertex_displacement_mm": round(tier2_max_disp_mm, 3),
        "tier2_deformed_vertex_count": int(tier2_peak_deformed_verts),
        "tier2_unique_deformed_vertex_count": int(np.sum(tier2_unique_deformed)),
        "tier2_pelvis_spillover_mm": round(tier2_pelvis_spill_mm, 4),
        "probe_to_corridor_alignment_mm": round(probe_align_err_mm, 3),
        "renders": renders,
        "elapsed_sec": round(time.perf_counter() - t_stage, 3),
    }


# ---------------------------------------------------------------------------
# PART 3: Pelvis / Genital Corridor Penetration Physics QA (`stage_pelvis_corridor`)
# ---------------------------------------------------------------------------
def stage_pelvis_corridor(
    trace: NormalizedCorridorTrace,
    out_dir: Path,
    res: Tuple[int, int] = (640, 480),
    frame_step: int = 2,
    fps: int = 15,
    engine: str = "eevee",
    eevee_samples: int = 8,
    skip_render: bool = False,
    save_blend: bool = False,
) -> Dict[str, Any]:
    """Side-by-side Tier 1 rigged pair + 3-segment probe chain vs Tier 2 vanilla mesh + GPU deform mirror."""
    t_stage = time.perf_counter()
    scene = reset_blender_scene()
    setup_studio_environment(scene, floor_z=0.0)
    chosen_engine = configure_render_engine(scene, engine=engine, res=res, fps=fps, eevee_samples=eevee_samples)

    lane_x = 0.55
    left_offset = (-lane_x, 0.0, 0.0)
    right_offset = (lane_x, 0.0, 0.0)

    # --- Left Lane (-0.55 m): Tier 1 Target Receiver + Translucent Initiator Pair ---
    arm_t1 = kit.build_tier1_rig(name="Pelvis_Tier1_Target_Arm", include_probe_chain=False, clear_scene=False)
    mesh_t1, _ = kit.build_tier1_test_mannequin(
        name="Pelvis_Tier1_Target_Mesh", variant="receiver", arm_obj=arm_t1, bind_weights=True
    )
    mat_cavity_opaque = _make_cavity_material("Pelvis_CavityInterior", alpha=1.0, backface_culling=True)
    mat_t1_opaque = _make_material("Pelvis_Tier1_Clay", (0.50, 0.38, 0.31, 1.0), roughness=0.45)
    mat_t1_cutaway = _make_material("Pelvis_Tier1_Cutaway", (0.52, 0.40, 0.33, 1.0), roughness=0.42, alpha=0.45)
    _set_mannequin_materials(mesh_t1.data, mat_t1_opaque, mat_cavity_opaque)
    arm_t1.location = Vector(left_offset)

    # Initiator mannequin (translucent cool blue-gray silhouette on both slots so pelvic corridor stays legible)
    arm_init = kit.build_tier1_rig(name="Pelvis_Tier1_Initiator_Arm", include_probe_chain=True, clear_scene=False)
    mesh_init, _ = kit.build_tier1_test_mannequin(
        name="Pelvis_Tier1_Initiator_Mesh", variant="initiator", arm_obj=arm_init, bind_weights=True
    )
    mat_init_sil = _make_material("Pelvis_Initiator_Silhouette", (0.28, 0.46, 0.72, 1.0), roughness=0.50, alpha=0.22)
    _set_mannequin_materials(mesh_init.data, mat_init_sil, mat_init_sil)

    # Vivid opaque articulated 3-segment probe-chain capsules (crisp depth-sorted visibility inside cutaway)
    chain_names = ("AUX_genital_01", "AUX_genital_02", "AUX_genital_03")
    chain_radii = (0.022, 0.020, 0.017)
    chain_lengths = (0.048, 0.047, 0.046)
    probe_left_segs: List[Any] = []
    probe_right_segs: List[Any] = []
    for idx, (cname, crad, clen) in enumerate(zip(chain_names, chain_radii, chain_lengths)):
        seg_l = _create_tapered_probe_mesh(
            f"Pelvis_ProbeLeft_Seg{idx + 1}",
            length_m=clen,
            base_radius_m=crad,
            tip_radius_m=crad * 0.90,
            color=(0.98, 0.72, 0.16, 1.0),
            alpha=1.0,
            emission_strength=0.35,
        )
        probe_left_segs.append(seg_l)

        seg_r = _create_tapered_probe_mesh(
            f"Pelvis_ProbeRight_Seg{idx + 1}",
            length_m=clen,
            base_radius_m=crad,
            tip_radius_m=crad * 0.90,
            color=(0.98, 0.72, 0.16, 1.0),
            alpha=1.0,
            emission_strength=0.32,
        )
        probe_right_segs.append(seg_r)

    # --- Right Lane (+0.55 m): Tier 2 22-Bone Vanilla Target (ZERO helper bones) ---
    arm_t2 = build_vanilla_22_rig(name="Pelvis_Tier2_Vanilla_Arm")
    mesh_t2_base, _ = kit.build_tier1_test_mannequin(
        name="Pelvis_Tier2_Base_Mesh", variant="receiver", arm_obj=arm_t2, bind_weights=True
    )
    arm_t2.location = Vector(right_offset)
    mesh_t2_base.hide_render = True
    mesh_t2_base.hide_viewport = False

    mesh_t2_deform_data = mesh_t2_base.data.copy()
    mesh_t2_deform_data.name = "Pelvis_Tier2_Deformed_MeshData"
    mesh_t2_deform = bpy.data.objects.new("Pelvis_Tier2_Deformed_Mesh", mesh_t2_deform_data)
    scene.collection.objects.link(mesh_t2_deform)
    mesh_t2_deform_data.color_attributes.new(name="deform_heat", type="FLOAT_COLOR", domain="POINT")
    mat_t2_opaque = _make_material(
        "Pelvis_Tier2_HeatMat",
        (0.32, 0.36, 0.42, 1.0),
        roughness=0.45,
        use_vertex_color_attr="deform_heat",
    )
    mat_t2_cutaway = _make_material(
        "Pelvis_Tier2_HeatCutaway",
        (0.32, 0.36, 0.42, 1.0),
        roughness=0.42,
        alpha=0.45,
        use_vertex_color_attr="deform_heat",
    )
    _set_mannequin_materials(mesh_t2_deform_data, mat_t2_opaque, mat_cavity_opaque)

    f0 = trace.frames[0]
    ring_left = _create_socket_ring_marker(
        "Pelvis_Ring_Left", _v_add(f0.corridor_entry_world, left_offset), f0.corridor_inward_axis, 0.025,
        color=(0.24, 0.95, 0.50, 1.0)
    )
    ring_right = _create_socket_ring_marker(
        "Pelvis_Ring_Right", _v_add(f0.corridor_entry_world, right_offset), f0.corridor_inward_axis, 0.025,
        color=(0.24, 0.95, 0.50, 1.0)
    )

    # Gently yaw labels toward front-right 3/4 wide camera so text reads crisply with zero clipping
    add_lane_label(
        scene, "TIER 1: 46-BONE RIG + PROBE", (-lane_x, -0.05, 1.87),
        color=(0.95, 0.88, 0.78, 1.0), size=0.034, yaw_rad=0.32,
    )
    add_lane_label(
        scene, "TIER 2: VANILLA + DEFORM", (lane_x, -0.05, 1.87),
        color=(0.98, 0.65, 0.32, 1.0), size=0.034, yaw_rad=0.32,
    )

    # Precompute bone lookups & rest frames
    str_map_t1, id_map_t1 = _build_bone_lookup([b.name for b in arm_t1.data.bones])
    str_map_init, id_map_init = _build_bone_lookup([b.name for b in arm_init.data.bones])
    canonical_bone_set = set(kit.RAGE9_BIPED_V1_BONE_IDS.keys())
    rest_t1, align_t1 = _build_bone_rest_frames(arm_t1)
    rest_t2, align_t2 = _build_bone_rest_frames(arm_t2)
    rest_init, align_init = _build_bone_rest_frames(arm_init)

    parsed_target_deltas = [
        parse_bone_delta_collection(fr.target_bone_deltas, str_map_t1, id_map_t1)
        for fr in trace.frames
    ]
    parsed_init_deltas = [
        parse_bone_delta_collection(fr.initiator_bone_deltas, str_map_init, id_map_init)
        for fr in trace.frames
    ]
    t_poses_arms = any(
        d.bone in ("SKEL_L_UpperArm", "SKEL_R_UpperArm")
        for fd in parsed_target_deltas
        for d in fd
    )
    i_poses_arms = any(
        d.bone in ("SKEL_L_UpperArm", "SKEL_R_UpperArm")
        for fd in parsed_init_deltas
        for d in fd
    )
    use_t_relax_arms = not t_poses_arms
    use_i_relax_arms = not i_poses_arms

    # Rest head of `AUX_genital_01` in initiator armature space (for fallback root alignment)
    gen01_rest_head = arm_init.data.bones["AUX_genital_01"].head_local.copy()

    # Anatomical vertex groups & spillover masks
    orifice_vidx = _extract_vertex_group_indices(
        mesh_t1,
        [
            "AUX_pelvis_orifice_upper",
            "AUX_pelvis_orifice_lower",
            "AUX_pelvis_orifice_L",
            "AUX_pelvis_orifice_R",
            "AUX_pelvis_canal_01",
            "AUX_pelvis_canal_02",
        ],
        min_weight=0.15,
    )
    belly_vidx = _extract_vertex_group_indices(
        mesh_t1, ["AUX_belly_lower", "AUX_belly_upper", "AUX_pelvis_anterior"], min_weight=0.15
    )
    glute_vidx = _extract_vertex_group_indices(mesh_t1, ["AUX_glute_L", "AUX_glute_R"], min_weight=0.15)

    bpy.context.view_layer.update()
    deps_rest = bpy.context.evaluated_depsgraph_get()
    rest_t1_pos, _ = _eval_mesh_world_positions_and_normals(mesh_t1, deps_rest, subtract_offset=left_offset)
    rest_t2_world_pos, _ = _eval_mesh_world_positions_and_normals(mesh_t2_base, deps_rest)
    facial_vidx = np.flatnonzero(rest_t1_pos[:, 2] >= 1.50)

    n_frames = len(trace.frames)
    right_off_np = np.array(right_offset, dtype=np.float64)
    lane_shift_vec = Vector((2.0 * lane_x, 0.0, 0.0))

    t1_anim_bones = sorted(
        {d.bone for fd in parsed_target_deltas for d in fd if d.bone in arm_t1.pose.bones}
        | ({"SKEL_L_UpperArm", "SKEL_R_UpperArm"} if use_t_relax_arms else set())
    )
    t2_anim_bones = [b for b in t1_anim_bones if b in canonical_bone_set and b in arm_t2.pose.bones]
    init_anim_bones = sorted(
        {d.bone for fd in parsed_init_deltas for d in fd if d.bone in arm_init.pose.bones}
        | set(chain_names)
        | ({"SKEL_L_UpperArm", "SKEL_R_UpperArm"} if use_i_relax_arms else set())
    )

    # Full-resolution metric sweep + REAL Action & Shape Key baking across every frame 1..N
    tier1_max_orifice_mm = 0.0
    tier1_max_belly_mm = 0.0
    tier1_max_glute_mm = 0.0
    tier1_facial_spill_mm = 0.0
    tier2_max_disp_mm = 0.0
    tier2_peak_deformed_verts = 0
    tier2_unique_deformed = np.zeros((rest_t1_pos.shape[0],), dtype=bool)
    tier2_facial_spill_mm = 0.0
    probe_chain_max_bend_deg = 0.0
    selection_total = 0
    selection_matches = 0
    target_min_foot_z_mm = float("inf")
    target_max_foot_z_mm = float("-inf")
    initiator_min_foot_z_mm = float("inf")
    initiator_max_foot_z_mm = float("-inf")
    min_chest_air_gap_mm = float("inf")
    peak_depth_fi = 0
    peak_depth_val = float("-inf")
    peak_t2_disp_fi = 0
    peak_t2_disp_val = -1.0

    t2_frame_coords: List[np.ndarray] = []
    t2_heat_frames: List[np.ndarray] = []
    t2_nrm_frames: List[np.ndarray] = []
    prev_quats: Dict[Any, Any] = {}

    for fi in range(n_frames):
        f = fi + 1
        fr = trace.frames[fi]
        t_deltas = parsed_target_deltas[fi]
        i_deltas = parsed_init_deltas[fi]

        # 1. Exact pure Tier 1 helper-bone isolation on the SAME mesh (`mesh_t1`):
        #    (a) Pose ONLY canonical 22 bones -> evaluate `t1_canonical_pos`
        apply_bone_deltas_to_armature(
            arm_t1, t_deltas, rest_t1, align_t1, allowed_bones=canonical_bone_set, relax_arms=use_t_relax_arms
        )
        bpy.context.view_layer.update()
        view_dg = bpy.context.evaluated_depsgraph_get()
        view_dg.update()
        t1_canonical_pos, _ = _eval_mesh_world_positions_and_normals(mesh_t1, view_dg, subtract_offset=left_offset)

        #    (b) Pose ALL 46 bones (canonical + helpers) on Target, and 22 canonical bones on Tier 2
        apply_bone_deltas_to_armature(arm_t1, t_deltas, rest_t1, align_t1, relax_arms=use_t_relax_arms)
        apply_bone_deltas_to_armature(
            arm_t2, t_deltas, rest_t2, align_t2, allowed_bones=canonical_bone_set, relax_arms=use_t_relax_arms
        )

        # 2. Place & pose Initiator
        if fr.initiator_root_pos is not None:
            init_rot_q = (
                Quaternion((
                    fr.initiator_root_rot_xyzw[3],
                    fr.initiator_root_rot_xyzw[0],
                    fr.initiator_root_rot_xyzw[1],
                    fr.initiator_root_rot_xyzw[2],
                )).normalized()
                if fr.initiator_root_rot_xyzw is not None
                else Euler((0.0, 0.0, math.pi), "XYZ").to_quaternion()
            )
            arm_init.rotation_mode = "QUATERNION"
            arm_init.rotation_quaternion = init_rot_q
            arm_init.location = Vector(_v_add(fr.initiator_root_pos, left_offset))
        else:
            facing_q = Euler((0.0, 0.0, math.pi), "XYZ").to_quaternion()
            arm_init.rotation_mode = "QUATERNION"
            arm_init.rotation_quaternion = facing_q
            rotated_gen01 = facing_q @ gen01_rest_head
            arm_init.location = Vector(_v_add(fr.probe_base_world, left_offset)) - rotated_gen01

        apply_bone_deltas_to_armature(arm_init, i_deltas, rest_init, align_init, relax_arms=use_i_relax_arms)

        # Measure cumulative 3-segment probe chain bend in degrees
        total_chain_bend_deg = 0.0
        for cname in chain_names:
            pb = arm_init.pose.bones.get(cname)
            if pb is not None:
                total_chain_bend_deg += math.degrees(pb.rotation_quaternion.normalized().angle)

        # Evaluate depsgraph to orient 3-segment probe capsules & extract evaluated meshes
        bpy.context.view_layer.update()
        view_dg = bpy.context.evaluated_depsgraph_get()
        view_dg.update()

        am_init = arm_init.matrix_world
        for idx, (cname, clen) in enumerate(zip(chain_names, chain_lengths)):
            pb = arm_init.pose.bones[cname]
            h_w = am_init @ pb.head
            t_w = am_init @ pb.tail
            _orient_probe_object(probe_left_segs[idx], tuple(h_w), tuple(t_w), clen, radius_scale=1.0)
            _orient_probe_object(
                probe_right_segs[idx],
                tuple(h_w + lane_shift_vec),
                tuple(t_w + lane_shift_vec),
                clen,
                radius_scale=1.0,
            )

        _orient_ring_marker(ring_left, _v_add(fr.corridor_entry_world, left_offset), fr.corridor_inward_axis)
        _orient_ring_marker(ring_right, _v_add(fr.corridor_entry_world, right_offset), fr.corridor_inward_axis)

        # 3. Bake native Blender Action keyframes on posed bones & moving objects
        _keyframe_armature_pose(arm_t1, f, t1_anim_bones, prev_quats)
        _keyframe_armature_pose(arm_t2, f, t2_anim_bones, prev_quats)
        _keyframe_object_xform(arm_init, f, prev_quats, include_scale=False)
        _keyframe_armature_pose(arm_init, f, init_anim_bones, prev_quats)
        for seg_l, seg_r in zip(probe_left_segs, probe_right_segs):
            _keyframe_object_xform(seg_l, f, prev_quats, include_scale=True)
            _keyframe_object_xform(seg_r, f, prev_quats, include_scale=True)
        _keyframe_object_xform(ring_left, f, prev_quats, include_scale=False)
        _keyframe_object_xform(ring_right, f, prev_quats, include_scale=False)

        # 4. Evaluate Tier 1 Target, Initiator, and Tier 2 vanilla base mesh -> GPU deform mirror
        t1_full_pos, _ = _eval_mesh_world_positions_and_normals(mesh_t1, view_dg, subtract_offset=left_offset)
        init_pos, _ = _eval_mesh_world_positions_and_normals(mesh_init, view_dg, subtract_offset=left_offset)
        base_pos, base_nrm = _eval_mesh_world_positions_and_normals(mesh_t2_base, view_dg, subtract_offset=right_offset)
        def_pos, def_nrm, disp_m = evaluate_deform_mesh_numpy(base_pos, base_nrm, fr.deform_fields)

        t2_frame_coords.append((def_pos + right_off_np).astype(np.float32))
        t2_disp_mm = disp_m * 1000.0
        t2_heat_frames.append(_color_for_displacement_mm(t2_disp_mm))
        t2_nrm_frames.append(def_nrm.astype(np.float32))

        # 5. Pure helper-bone displacement, grounded-foot Z, and chest-to-chest air gap
        t1_helper_disp_mm = np.linalg.norm(t1_full_pos - t1_canonical_pos, axis=-1) * 1000.0

        t_foot_z_mm = float(np.min(t1_full_pos[:, 2])) * 1000.0
        i_foot_z_mm = float(np.min(init_pos[:, 2])) * 1000.0
        target_min_foot_z_mm = min(target_min_foot_z_mm, t_foot_z_mm)
        target_max_foot_z_mm = max(target_max_foot_z_mm, t_foot_z_mm)
        initiator_min_foot_z_mm = min(initiator_min_foot_z_mm, i_foot_z_mm)
        initiator_max_foot_z_mm = max(initiator_max_foot_z_mm, i_foot_z_mm)

        t_chest_mask = (t1_full_pos[:, 2] >= 1.25) & (t1_full_pos[:, 2] <= 1.48) & (np.abs(t1_full_pos[:, 0]) <= 0.16)
        i_chest_mask = (init_pos[:, 2] >= 1.25) & (init_pos[:, 2] <= 1.48) & (np.abs(init_pos[:, 0]) <= 0.16)
        if np.any(t_chest_mask) and np.any(i_chest_mask):
            # Target faces -Y (front chest is min Y); Initiator faces +Y (front chest is max Y)
            gap_mm = (float(np.min(t1_full_pos[t_chest_mask, 1])) - float(np.max(init_pos[i_chest_mask, 1]))) * 1000.0
            min_chest_air_gap_mm = min(min_chest_air_gap_mm, gap_mm)

        if orifice_vidx.size > 0:
            tier1_max_orifice_mm = max(tier1_max_orifice_mm, float(np.max(t1_helper_disp_mm[orifice_vidx])))
        if belly_vidx.size > 0:
            tier1_max_belly_mm = max(tier1_max_belly_mm, float(np.max(t1_helper_disp_mm[belly_vidx])))
        if glute_vidx.size > 0:
            tier1_max_glute_mm = max(tier1_max_glute_mm, float(np.max(t1_helper_disp_mm[glute_vidx])))
        if facial_vidx.size > 0:
            tier1_facial_spill_mm = max(tier1_facial_spill_mm, float(np.max(t1_helper_disp_mm[facial_vidx])))
            tier2_facial_spill_mm = max(tier2_facial_spill_mm, float(np.max(t2_disp_mm[facial_vidx])))

        frame_t2_max_mm = float(np.max(t2_disp_mm))
        if frame_t2_max_mm > peak_t2_disp_val:
            peak_t2_disp_val = frame_t2_max_mm
            peak_t2_disp_fi = fi
        tier2_max_disp_mm = max(tier2_max_disp_mm, frame_t2_max_mm)
        deformed_now = t2_disp_mm > 0.1
        tier2_peak_deformed_verts = max(tier2_peak_deformed_verts, int(np.sum(deformed_now)))
        tier2_unique_deformed |= deformed_now
        probe_chain_max_bend_deg = max(probe_chain_max_bend_deg, total_chain_bend_deg)

        if fr.depth_m > peak_depth_val:
            peak_depth_val = fr.depth_m
            peak_depth_fi = fi

        if fr.corridor_selection_matched is not None:
            selection_total += 1
            if fr.corridor_selection_matched:
                selection_matches += 1
        elif fr.selected_corridor is not None:
            selection_total += 1
            if "pelv" in fr.selected_corridor.lower() or "genit" in fr.selected_corridor.lower() or "corridor" in fr.selected_corridor.lower():
                selection_matches += 1

    corridor_selection_match_rate = (selection_matches / selection_total) if selection_total > 0 else 1.0

    # Bake Tier 2 per-frame Shape Keys (`Basis` + `f_001..f_NNN`) so playback works natively in Blender!
    tier2_shape_key_count = _bake_mesh_shape_keys(mesh_t2_deform, rest_t2_world_pos, t2_frame_coords)
    mesh_t2_base.hide_viewport = True
    mesh_t2_base.hide_render = True

    baked_fcurve_count = _set_all_actions_interpolation("LINEAR")
    baked_actions_count = len(bpy.data.actions)
    assert baked_actions_count > 0, "stage_pelvis_corridor failed to bake Blender Actions"
    assert tier2_shape_key_count == n_frames + 1

    # Register lightweight `frame_change_pre` (+ `post` fallback) ONLY for `deform_heat` during headless render
    heat_handler = _make_t2_heat_handler(mesh_t2_deform_data, t2_heat_frames, t2_nrm_frames)
    _register_frame_handler(heat_handler, pre=True, post=True)

    # Unobstructed Pass-3 cameras (NEVER behind Initiator; ZERO clipped feet or labels!)
    cam_wide = _create_camera("Pelvis_Wide_Cam", (1.85, -2.30, 1.18), (0.0, -0.18, 0.93), 30.0)
    cam_side = _create_camera("Pelvis_Side_Cam", (2.78, -0.24, 0.94), (0.0, -0.20, 0.90), 29.0)
    cam_close = _create_camera("Pelvis_Closeup_Cam", (1.55, -0.95, 0.98), (0.08, -0.14, 0.94), 36.0)

    renders: Dict[str, Any] = {}
    if not skip_render:
        # Wide & Side renders use opaque Target clay (`slot 0`) + dark recessed cavity (`slot 1`)
        renders["pelvis_wide_comparison_mp4"] = render_mp4_animation(
            scene, cam_wide, out_dir / "pelvis_wide_comparison.mp4", 1, n_frames, frame_step, fps
        )
        renders["pelvis_side_profile_mp4"] = render_mp4_animation(
            scene, cam_side, out_dir / "pelvis_side_profile.mp4", 1, n_frames, frame_step, fps
        )

        # Close-up & Keyframes swap ONLY slot 0 to clean translucent cutaway (`alpha = 0.45`) while
        # preserving slot 1 (dark recessed pelvic canal) so the curved golden 3-seg probe AND
        # anterior belly bulge / glute recoil are simultaneously crystal clear!
        _set_mannequin_materials(mesh_t1.data, mat_t1_cutaway)
        _set_mannequin_materials(mesh_t2_deform_data, mat_t2_cutaway)
        renders["pelvis_closeup_mp4"] = render_mp4_animation(
            scene, cam_close, out_dir / "pelvis_closeup.mp4", 1, n_frames, frame_step, fps
        )
        kfs = sorted({
            1,
            max(1, int(round(1 + (n_frames - 1) * 0.25))),
            max(1, min(n_frames, peak_depth_fi + 1)),
            max(1, int(round(1 + (n_frames - 1) * 0.78))),
        })
        while len(kfs) < 4:
            cand = min(n_frames, kfs[-1] + 1)
            if cand not in kfs:
                kfs.append(cand)
            else:
                break
        renders["pelvis_keyframes_png"] = render_keyframe_contact_strip(
            scene,
            cam_close,
            kfs[:4],
            out_dir / "pelvis_keyframes.png",
            panel_res=(max(240, res[0] // 2), max(180, res[1] // 2)),
        )
        _set_mannequin_materials(mesh_t1.data, mat_t1_opaque)
        _set_mannequin_materials(mesh_t2_deform_data, mat_t2_opaque)

    # Clear render-time handlers, remove static custom split normals, bake peak-frame `deform_heat`
    _clear_active_handlers()
    _remove_custom_normals(mesh_t2_deform_data)
    _apply_t2_heat_and_normals(mesh_t2_deform_data, t2_heat_frames[peak_t2_disp_fi], None)

    if save_blend:
        assert len(bpy.data.actions) > 0, "Expected baked Actions before saving stage_pelvis_corridor.blend"
        scene.camera = cam_wide
        scene.frame_start = 1
        scene.frame_end = n_frames
        scene.frame_step = 1
        scene.render.fps = int(round(trace.fps))
        scene.frame_set(1)
        bpy.ops.wm.save_as_mainfile(filepath=str(out_dir / "stage_pelvis_corridor.blend"))

    chest_gap_ok = True if trace.is_synthetic else (min_chest_air_gap_mm > 50.0)
    passed = (
        tier1_max_orifice_mm > 0.5
        and tier2_max_disp_mm > 0.5
        and tier2_peak_deformed_verts > 0
        and tier1_facial_spill_mm < 0.25
        and tier2_facial_spill_mm < 0.25
        and corridor_selection_match_rate >= 0.90
        and chest_gap_ok
        and baked_actions_count > 0
        and tier2_shape_key_count == n_frames + 1
    )

    return {
        "passed": passed,
        "engine": chosen_engine,
        "trace_source": trace.source_path,
        "is_synthetic_trace": trace.is_synthetic,
        "trace_alignment_offset_m": [round(c, 4) for c in trace.trace_alignment_offset_m],
        "frame_count": n_frames,
        "baked_actions_count": baked_actions_count,
        "baked_fcurve_count": baked_fcurve_count,
        "tier2_shape_key_count": tier2_shape_key_count,
        "target_min_foot_z_mm": round(target_min_foot_z_mm, 3),
        "target_max_foot_z_mm": round(target_max_foot_z_mm, 3),
        "initiator_min_foot_z_mm": round(initiator_min_foot_z_mm, 3),
        "initiator_max_foot_z_mm": round(initiator_max_foot_z_mm, 3),
        "min_chest_air_gap_mm": round(min_chest_air_gap_mm, 3) if math.isfinite(min_chest_air_gap_mm) else None,
        "tier1_max_orifice_dilation_mm": round(tier1_max_orifice_mm, 3),
        "tier1_max_belly_bulge_mm": round(tier1_max_belly_mm, 3),
        "tier1_max_glute_recoil_mm": round(tier1_max_glute_mm, 3),
        "tier1_facial_spillover_mm": round(tier1_facial_spill_mm, 4),
        "tier2_max_vertex_displacement_mm": round(tier2_max_disp_mm, 3),
        "tier2_deformed_vertex_count": int(tier2_peak_deformed_verts),
        "tier2_unique_deformed_vertex_count": int(np.sum(tier2_unique_deformed)),
        "tier2_facial_spillover_mm": round(tier2_facial_spill_mm, 4),
        "probe_chain_max_bend_deg": round(probe_chain_max_bend_deg, 2),
        "corridor_selection_match_rate": round(corridor_selection_match_rate, 4),
        "renders": renders,
        "elapsed_sec": round(time.perf_counter() - t_stage, 3),
    }


# ---------------------------------------------------------------------------
# CLI Entrypoint
# ---------------------------------------------------------------------------
def _parse_res(raw: str) -> Tuple[int, int]:
    parts = raw.lower().split("x")
    if len(parts) != 2:
        raise argparse.ArgumentTypeError(f"Invalid --res '{raw}', expected WxH (e.g. 640x480)")
    w, h = int(parts[0]), int(parts[1])
    if w < 64 or h < 64:
        raise argparse.ArgumentTypeError(f"Resolution {w}x{h} too small (min 64x64)")
    return (w, h)


def _extract_cli_args(argv: Sequence[str]) -> List[str]:
    if "--" in argv:
        return list(argv[argv.index("--") + 1 :])
    return list(argv[1:])


def main(argv: Optional[Sequence[str]] = None) -> int:
    args_list = _extract_cli_args(sys.argv if argv is None else argv)
    parser = argparse.ArgumentParser(
        description="Backlot Blender 5.3 Body Rig & Corridor Penetration Visual QA Runner"
    )
    parser.add_argument(
        "--traces-dir",
        type=Path,
        default=None,
        help="Directory containing mouth_corridor_trace.json and pelvis_corridor_trace.json",
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        required=True,
        help="Output directory for MP4 clips, PNG contact strips, exported body pack, and blender_qa_report.json",
    )
    parser.add_argument("--res", type=_parse_res, default=(640, 480), help="Render resolution WxH (default 640x480)")
    parser.add_argument("--frame-step", type=int, default=2, help="Animation render frame step (default 2)")
    parser.add_argument("--fps", type=int, default=15, help="Output MP4 framerate (default 15)")
    parser.add_argument(
        "--engine",
        choices=("eevee", "workbench"),
        default="eevee",
        help="Blender 5.3 headless render engine (default eevee)",
    )
    parser.add_argument("--eevee-samples", type=int, default=8, help="EEVEE TAA render samples (default 8)")
    parser.add_argument("--skip-render", action="store_true", help="Skip MP4/PNG rendering for fast logic/metric audit")
    parser.add_argument(
        "--stages",
        type=str,
        default="rig,mouth,pelvis",
        help="Comma-separated stages to run: rig,mouth,pelvis (default all)",
    )
    parser.add_argument(
        "--synthetic-smoke",
        action="store_true",
        help="Use built-in synthetic corridor traces if trace files are omitted or for fast standalone smoke testing",
    )
    parser.add_argument(
        "--smoke-frames",
        type=int,
        default=15,
        help="Frame count per synthetic trace when --synthetic-smoke is active (default 15)",
    )
    parser.add_argument("--save-blends", action="store_true", help="Save stage .blend files into --out-dir")

    args = parser.parse_args(args_list)
    if not HAS_BPY:
        raise RuntimeError(
            "verify_body_rig_and_corridors.py must be invoked via Blender "
            '("C:\\Program Files\\Blender Foundation\\Blender 5.3\\blender.exe" --background --python ...)'
        )

    out_dir = args.out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    stages = [s.strip().lower() for s in args.stages.split(",") if s.strip()]

    t_all = time.perf_counter()
    parity = verify_deform_evaluator_parity()

    report: Dict[str, Any] = {
        "blender_version": bpy.app.version_string,
        "engine_requested": args.engine,
        "resolution": list(args.res),
        "frame_step": int(args.frame_step),
        "fps": int(args.fps),
        "skip_render": bool(args.skip_render),
        "deform_evaluator_parity": parity,
        "stages": {},
    }

    overall_ok = bool(parity["passed"])

    if "rig" in stages:
        rig_res = stage_body_rig_audit(
            out_dir=out_dir,
            res=args.res,
            frame_step=args.frame_step,
            fps=args.fps,
            engine=args.engine,
            eevee_samples=args.eevee_samples,
            skip_render=args.skip_render,
            save_blend=args.save_blends,
        )
        report["stages"]["body_rig_audit"] = rig_res
        overall_ok = overall_ok and bool(rig_res["passed"])

    if "mouth" in stages:
        mouth_path = (args.traces_dir / "mouth_corridor_trace.json") if args.traces_dir is not None else None
        if mouth_path is not None and mouth_path.is_file():
            raw_mouth = json.loads(mouth_path.read_text(encoding="utf-8"))
            mouth_trace = load_and_normalize_trace(raw_mouth, "mouth", str(mouth_path), is_synthetic=False)
        elif args.synthetic_smoke:
            raw_mouth = build_synthetic_mouth_trace(num_frames=max(5, int(args.smoke_frames)), fps=30.0)
            mouth_trace = load_and_normalize_trace(raw_mouth, "mouth", "<synthetic:mouth>", is_synthetic=True)
        else:
            raise FileNotFoundError(
                f"Missing mouth corridor trace: {mouth_path} "
                "(pass --traces-dir with real Rust traces or --synthetic-smoke for standalone verification)"
            )
        mouth_res = stage_mouth_corridor(
            trace=mouth_trace,
            out_dir=out_dir,
            res=args.res,
            frame_step=args.frame_step,
            fps=args.fps,
            engine=args.engine,
            eevee_samples=args.eevee_samples,
            skip_render=args.skip_render,
            save_blend=args.save_blends,
        )
        report["stages"]["mouth_corridor"] = mouth_res
        overall_ok = overall_ok and bool(mouth_res["passed"])

    if "pelvis" in stages:
        pelvis_path = (args.traces_dir / "pelvis_corridor_trace.json") if args.traces_dir is not None else None
        if pelvis_path is not None and pelvis_path.is_file():
            raw_pelvis = json.loads(pelvis_path.read_text(encoding="utf-8"))
            pelvis_trace = load_and_normalize_trace(raw_pelvis, "pelvis", str(pelvis_path), is_synthetic=False)
        elif args.synthetic_smoke:
            raw_pelvis = build_synthetic_pelvis_trace(num_frames=max(5, int(args.smoke_frames)), fps=30.0)
            pelvis_trace = load_and_normalize_trace(raw_pelvis, "pelvis", "<synthetic:pelvis>", is_synthetic=True)
        else:
            raise FileNotFoundError(
                f"Missing pelvis corridor trace: {pelvis_path} "
                "(pass --traces-dir with real Rust traces or --synthetic-smoke for standalone verification)"
            )
        pelvis_res = stage_pelvis_corridor(
            trace=pelvis_trace,
            out_dir=out_dir,
            res=args.res,
            frame_step=args.frame_step,
            fps=args.fps,
            engine=args.engine,
            eevee_samples=args.eevee_samples,
            skip_render=args.skip_render,
            save_blend=args.save_blends,
        )
        report["stages"]["pelvis_corridor"] = pelvis_res
        overall_ok = overall_ok and bool(pelvis_res["passed"])

    report["overall_passed"] = overall_ok
    report["total_elapsed_sec"] = round(time.perf_counter() - t_all, 3)

    report_path = out_dir / "blender_qa_report.json"
    report_path.write_text(json.dumps(report, indent=2), encoding="utf-8")
    print(f"[BACKLOT_BLENDER_QA] report={report_path} overall_passed={overall_ok} elapsed={report['total_elapsed_sec']}s")
    return 0 if overall_ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
