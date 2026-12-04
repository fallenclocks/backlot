#!/usr/bin/env python3
"""Headless Python 3.12 unit tests for `tools/blender/backlot_export.py` and `create_starter_rig.py`.

Runs with pure Python stdlib (no `bpy` required):
    python -m unittest discover -s tools/blender -p "test_*.py" -v
"""

from __future__ import annotations

import math
import struct
import sys
import tempfile
import unittest
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

TOOLS_BLENDER_DIR = Path(__file__).resolve().parent
if str(TOOLS_BLENDER_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_BLENDER_DIR))

import backlot_export as be
import create_starter_rig as csr


def _quat_angle_between_deg(
    a: Tuple[float, float, float, float], b: Tuple[float, float, float, float]
) -> float:
    an = be._quat_normalize(a)
    bn = be._quat_normalize(b)
    dot = abs(be._quat_dot(an, bn))
    dot = max(-1.0, min(1.0, dot))
    return math.degrees(2.0 * math.acos(dot))


def _decode_bsdf_trilinear_m(
    bsdf_bytes: bytes, pos_local: Tuple[float, float, float]
) -> Optional[float]:
    """Pure-Python mirror of `LocalSdfGrid::sample_local` / `trilinear_m` in `local_sdf.rs`."""
    info = be.verify_bsdf_bytes(bsdf_bytes)
    dx, dy, dz = info["dims"]
    voxel_m = info["voxel_size_mm"] * 0.001
    ox, oy, oz = info["origin_local"]
    voxels = struct.unpack_from(f"<{dx * dy * dz}b", bsdf_bytes, 32)

    max_x = ox + (dx - 1) * voxel_m
    max_y = oy + (dy - 1) * voxel_m
    max_z = oz + (dz - 1) * voxel_m
    px, py, pz = pos_local
    if px < ox or px > max_x or py < oy or py > max_y or pz < oz or pz > max_z:
        return None

    gx = max(0.0, min(float(dx - 1), (px - ox) / voxel_m))
    gy = max(0.0, min(float(dy - 1), (py - oy) / voxel_m))
    gz = max(0.0, min(float(dz - 1), (pz - oz) / voxel_m))

    ix = min(int(math.floor(gx)), dx - 2)
    iy = min(int(math.floor(gy)), dy - 2)
    iz = min(int(math.floor(gz)), dz - 2)

    fx = max(0.0, min(1.0, gx - ix))
    fy = max(0.0, min(1.0, gy - iy))
    fz = max(0.0, min(1.0, gz - iz))

    def idx(x: int, y: int, z: int) -> float:
        return float(voxels[(z * dy + y) * dx + x])

    c000 = idx(ix, iy, iz)
    c100 = idx(ix + 1, iy, iz)
    c010 = idx(ix, iy + 1, iz)
    c110 = idx(ix + 1, iy + 1, iz)
    c001 = idx(ix, iy, iz + 1)
    c101 = idx(ix + 1, iy, iz + 1)
    c011 = idx(ix, iy + 1, iz + 1)
    c111 = idx(ix + 1, iy + 1, iz + 1)

    c00 = c000 + (c100 - c000) * fx
    c10 = c010 + (c110 - c010) * fx
    c01 = c001 + (c101 - c001) * fx
    c11 = c011 + (c111 - c011) * fx

    c0 = c00 + (c10 - c00) * fy
    c1 = c01 + (c11 - c01) * fy
    return (c0 + (c1 - c0) * fz) * voxel_m


# ---------------------------------------------------------------------------
# Lightweight pure-Python mocks for Blender mathutils / Armature / Scene
# ---------------------------------------------------------------------------


class MockVec3:
    def __init__(self, x: float, y: float, z: float) -> None:
        self.x = float(x)
        self.y = float(y)
        self.z = float(z)

    def __sub__(self, other: MockVec3) -> MockVec3:
        return MockVec3(self.x - other.x, self.y - other.y, self.z - other.z)

    def __add__(self, other: MockVec3) -> MockVec3:
        return MockVec3(self.x + other.x, self.y + other.y, self.z + other.z)


class MockQuat:
    def __init__(self, q_xyzw: Tuple[float, float, float, float]) -> None:
        qx, qy, qz, qw = be._quat_normalize(q_xyzw)
        self.x = qx
        self.y = qy
        self.z = qz
        self.w = qw

    def normalized(self) -> MockQuat:
        return MockQuat((self.x, self.y, self.z, self.w))

    def inverted(self) -> MockQuat:
        return MockQuat((-self.x, -self.y, -self.z, self.w))

    def identity(self) -> MockQuat:
        return MockQuat((0.0, 0.0, 0.0, 1.0))

    def __matmul__(self, other: Any) -> Any:
        if isinstance(other, MockQuat):
            return MockQuat(
                be._quat_mul((self.x, self.y, self.z, self.w), (other.x, other.y, other.z, other.w))
            )
        if isinstance(other, MockVec3):
            rx, ry, rz = be._quat_rotate_vec((self.x, self.y, self.z, self.w), (other.x, other.y, other.z))
            return MockVec3(rx, ry, rz)
        raise TypeError(f"Unsupported matmul with {type(other)}")


class MockMat4:
    """TRS affine 4x4 transform matrix mock supporting `@`, `inverted`, `decompose`, `to_translation`, `to_quaternion`."""

    def __init__(
        self,
        loc: Tuple[float, float, float] = (0.0, 0.0, 0.0),
        rot_xyzw: Tuple[float, float, float, float] = (0.0, 0.0, 0.0, 1.0),
        scale: Tuple[float, float, float] = (1.0, 1.0, 1.0),
    ) -> None:
        self._loc = (float(loc[0]), float(loc[1]), float(loc[2]))
        self._rot = be._quat_normalize(rot_xyzw)
        self._scale = (float(scale[0]), float(scale[1]), float(scale[2]))

    def to_translation(self) -> MockVec3:
        return MockVec3(*self._loc)

    def to_quaternion(self) -> MockQuat:
        return MockQuat(self._rot)

    def decompose(self) -> Tuple[MockVec3, MockQuat, MockVec3]:
        return MockVec3(*self._loc), MockQuat(self._rot), MockVec3(*self._scale)

    def inverted(self) -> MockMat4:
        # Exact inverse for uniform-scale TRS (used by all bone/armature test fixtures).
        inv_s = (1.0 / self._scale[0], 1.0 / self._scale[1], 1.0 / self._scale[2])
        inv_r = be._quat_conj(self._rot)
        neg_t = (-self._loc[0], -self._loc[1], -self._loc[2])
        rot_neg_t = be._quat_rotate_vec(inv_r, neg_t)
        inv_t = (rot_neg_t[0] * inv_s[0], rot_neg_t[1] * inv_s[1], rot_neg_t[2] * inv_s[2])
        return MockMat4(inv_t, inv_r, inv_s)

    def __matmul__(self, other: MockMat4) -> MockMat4:
        # Compose (T1 R1 S1) @ (T2 R2 S2) assuming uniform S1.
        scaled_t2 = (
            other._loc[0] * self._scale[0],
            other._loc[1] * self._scale[1],
            other._loc[2] * self._scale[2],
        )
        rt2 = be._quat_rotate_vec(self._rot, scaled_t2)
        loc = (self._loc[0] + rt2[0], self._loc[1] + rt2[1], self._loc[2] + rt2[2])
        rot = be._quat_normalize(be._quat_mul(self._rot, other._rot))
        scale = (
            self._scale[0] * other._scale[0],
            self._scale[1] * other._scale[1],
            self._scale[2] * other._scale[2],
        )
        return MockMat4(loc, rot, scale)


class MockBoneCollection:
    def __init__(self, items: List[Any]) -> None:
        self._items = list(items)
        self._by_name = {item.name: item for item in items}

    def get(self, name: str, default: Any = None) -> Any:
        return self._by_name.get(name, default)

    def __contains__(self, name: str) -> bool:
        return name in self._by_name

    def __iter__(self):
        return iter(self._items)

    def __len__(self) -> int:
        return len(self._items)


class MockDataBone:
    def __init__(self, name: str, matrix_local: MockMat4) -> None:
        self.name = name
        self.matrix_local = matrix_local

    def get(self, _k: str, default: Any = None) -> Any:
        return default


class MockPoseBone:
    def __init__(
        self,
        name: str,
        bone: MockDataBone,
        matrix_fn: Any,
        parent: Optional[MockPoseBone] = None,
    ) -> None:
        self.name = name
        self.bone = bone
        self._matrix_fn = matrix_fn
        self.parent = parent
        self._frame = 1

    @property
    def matrix(self) -> MockMat4:
        return self._matrix_fn(self._frame)

    def get(self, _k: str, default: Any = None) -> Any:
        return default


class MockArmature:
    def __init__(
        self,
        name: str,
        matrix_world: MockMat4,
        data_bones: List[MockDataBone],
        pose_bones: List[MockPoseBone],
    ) -> None:
        self.name = name
        self.type = "ARMATURE"
        self.matrix_world = matrix_world
        self.data = type("ArmData", (), {"bones": MockBoneCollection(data_bones)})()
        self.pose = type("ArmPose", (), {"bones": MockBoneCollection(pose_bones)})()
        self.animation_data = None
        self._props: Dict[str, Any] = {}

    def get(self, key: str, default: Any = None) -> Any:
        return self._props.get(key, default)

    def __contains__(self, key: str) -> bool:
        return key in self._props

    def __getitem__(self, key: str) -> Any:
        return self._props[key]

    def __setitem__(self, key: str, value: Any) -> None:
        self._props[key] = value

    def evaluated_get(self, _depsgraph: Any) -> MockArmature:
        return self


class MockScene:
    def __init__(self, armatures: List[MockArmature]) -> None:
        self.frame_current = 1
        self._armatures = armatures

    def frame_set(self, frame: int) -> None:
        self.frame_current = frame
        for arm in self._armatures:
            for pb in arm.pose.bones:
                pb._frame = frame


# ---------------------------------------------------------------------------
# Test Suites
# ---------------------------------------------------------------------------


class TestBsdfWireParity(unittest.TestCase):
    def test_bsdf_header_checksum_and_parent_bone_id(self) -> None:
        head_id = be.resolve_bclip_bone_id("SKEL_Head")
        self.assertEqual(head_id, 31086)
        self.assertEqual(be.resolve_bclip_bone_id("SKEL_Spine3"), 24818)
        self.assertEqual(be.resolve_bclip_bone_id("SKEL_Pelvis"), 11816)
        self.assertEqual(be.resolve_bclip_bone_id("SKEL_ROOT"), 0)

        # Non-canonical custom bone matches Rust XOR-folded FNV-1a-64 (never 0 or canonical).
        custom_id = be.resolve_bclip_bone_id("PROP_Chair_Seat")
        self.assertNotEqual(custom_id, 0)
        self.assertNotIn(custom_id, set(be.RAGE9_BIPED_V1_BONE_IDS.values()))

        raw = be.bake_sdf_from_sampler(
            dims=(16, 16, 16),
            voxel_size_mm=1.0,
            origin_local=(-0.008, -0.008, -0.008),
            parent_bone_id=head_id,
            sampler_fn=lambda p: math.sqrt(p[0] ** 2 + p[1] ** 2 + p[2] ** 2) - 0.005,
        )
        # Exact wire size: 32 header + 4096 payload + 8 FNV-1a-64 trailer = 4136 bytes.
        self.assertEqual(len(raw), 4136)
        self.assertEqual(raw[0:4], b"BSDF")

        info = be.verify_bsdf_bytes(raw)
        self.assertEqual(info["magic"], "BSDF")
        self.assertEqual(info["version"], 1)
        self.assertEqual(info["dims"], (16, 16, 16))
        self.assertEqual(info["parent_bone_id"], 31086)
        self.assertAlmostEqual(info["voxel_size_mm"], 1.0, places=6)
        self.assertEqual(info["byte_size"], 4136)

        # Verify FNV-1a-64 trailer matches Rust `local_sdf.rs::fnv1a_64`.
        expected_crc = be._fnv1a_64(raw[:-8])
        (stored_crc,) = struct.unpack_from("<Q", raw, len(raw) - 8)
        self.assertEqual(stored_crc, expected_crc)

        # Corrupt a payload byte -> checksum mismatch must raise ValueError.
        corrupted = bytearray(raw)
        corrupted[40] ^= 0x01
        with self.assertRaises(ValueError):
            be.verify_bsdf_bytes(bytes(corrupted))

    def test_bsdf_vertex_aligned_coordinates_no_half_voxel_shift(self) -> None:
        # Linear ramp f(x, y, z) = x - 0.020 m on a 10mm voxel grid starting at x = 0.0.
        # At vertex x=2 -> pos = 0.020 m -> exact signed distance 0 (q = 0).
        # With the old (x + 0.5) bug, x=2 sampled 0.025 m -> q != 0!
        raw = be.bake_sdf_from_sampler(
            dims=(8, 8, 8),
            voxel_size_mm=10.0,
            origin_local=(0.0, 0.0, 0.0),
            parent_bone_id=be.resolve_bclip_bone_id("SKEL_Spine3"),
            sampler_fn=lambda p: p[0] - 0.020,
        )
        voxels = struct.unpack_from(f"<{8 * 8 * 8}b", raw, 32)
        for x in range(8):
            self.assertEqual(voxels[x], x - 2, f"vertex x={x} should quantize cleanly to {x - 2}")

        # Trilinear decode at exact plane x = 0.020 m must be 0.000 m.
        d_plane = _decode_bsdf_trilinear_m(raw, (0.020, 0.030, 0.030))
        self.assertIsNotNone(d_plane)
        self.assertAlmostEqual(d_plane, 0.0, places=6)

        # Trilinear decode at x = 0.055 m must be +0.035 m (35 mm exact!).
        d_out = _decode_bsdf_trilinear_m(raw, (0.055, 0.030, 0.030))
        self.assertIsNotNone(d_out)
        self.assertAlmostEqual(d_out, 0.035, places=6)

    def test_bsdf_sphere_voxel_unit_quantization_12mm_roundtrip(self) -> None:
        # Sphere of radius 0.08 m at voxel_size_mm = 12.0 mm (dim = 25 -> exact vertex at (0, 0, 0)).
        # Vertex range: [-12 * 0.012, +12 * 0.012] = [-0.144, +0.144] m.
        radius_m = 0.08
        voxel_mm = 12.0
        dim = 25
        half_m = 0.5 * (dim - 1) * (voxel_mm * 0.001)
        raw = be.bake_sdf_from_sampler(
            dims=(dim, dim, dim),
            voxel_size_mm=voxel_mm,
            origin_local=(-half_m, -half_m, -half_m),
            parent_bone_id=be.resolve_bclip_bone_id("SKEL_Pelvis"),
            sampler_fn=lambda p: math.sqrt(p[0] ** 2 + p[1] ** 2 + p[2] ** 2) - radius_m,
        )
        info = be.verify_bsdf_bytes(raw)
        self.assertEqual(info["parent_bone_id"], 11816)

        # Center (0, 0, 0): true distance = -80 mm -> quantizes to round(-80 / 12) = -7 -> -84 mm
        # (error = 4 mm <= 0.5 voxel = 6 mm, eliminating the old 12x error that decoded to -1524 mm!).
        d_center_mm = _decode_bsdf_trilinear_m(raw, (0.0, 0.0, 0.0)) * 1000.0
        self.assertAlmostEqual(d_center_mm, -84.0, places=4)
        self.assertLess(abs(d_center_mm - (-80.0)), 6.0)

        # Interior vertex (0.036, 0, 0): true distance = -44 mm -> round(-44 / 12) = -4 -> -48 mm.
        d_int_mm = _decode_bsdf_trilinear_m(raw, (0.036, 0.0, 0.0)) * 1000.0
        self.assertAlmostEqual(d_int_mm, -48.0, places=4)

        # Surface point (0.08, 0, 0): true distance = 0 mm; decoded within <= 6 mm (0.5 voxel).
        d_surf_mm = _decode_bsdf_trilinear_m(raw, (0.08, 0.0, 0.0)) * 1000.0
        self.assertLess(abs(d_surf_mm - 0.0), 6.0, f"surface decoded to {d_surf_mm} mm")

        # Exterior vertex (0.120, 0, 0): true distance = +40 mm -> round(40 / 12) = 3 -> +36 mm.
        d_ext_mm = _decode_bsdf_trilinear_m(raw, (0.120, 0.0, 0.0)) * 1000.0
        self.assertAlmostEqual(d_ext_mm, 36.0, places=4)
        self.assertLess(abs(d_ext_mm - 40.0), 6.0)

        # Fine 1.0 mm grid parity check mirroring `local_sdf.rs::analytical_sphere_sdf_accuracy`.
        fine_raw = be.bake_sdf_from_sampler(
            dims=(24, 24, 24),
            voxel_size_mm=1.0,
            origin_local=(-0.0115, -0.0115, -0.0115),
            parent_bone_id=31086,
            sampler_fn=lambda p: math.sqrt(p[0] ** 2 + p[1] ** 2 + p[2] ** 2) - 0.008,
        )
        for pt in [(0.004, 0.003, 0.002), (0.008, 0.0, 0.0), (0.009, 0.003, 0.002)]:
            exact_mm = (math.sqrt(pt[0] ** 2 + pt[1] ** 2 + pt[2] ** 2) - 0.008) * 1000.0
            decoded_mm = _decode_bsdf_trilinear_m(fine_raw, pt) * 1000.0
            self.assertLess(abs(decoded_mm - exact_mm), 1.5)

    def test_bsdf_bounds_and_nonfinite_parity(self) -> None:
        # Reject out-of-range dims (< 4 or > 32) matching `local_sdf.rs:14-15`.
        with self.assertRaises(ValueError):
            be.serialize_bsdf((3, 16, 16), 1.0, (0.0, 0.0, 0.0), 0, [0] * (3 * 16 * 16))
        with self.assertRaises(ValueError):
            be.serialize_bsdf((33, 16, 16), 1.0, (0.0, 0.0, 0.0), 0, [0] * (33 * 16 * 16))

        # Reject out-of-range voxel_size_mm (< 0.25 or > 50.0) matching `local_sdf.rs:18-19`.
        with self.assertRaises(ValueError):
            be.serialize_bsdf((4, 4, 4), 0.1, (0.0, 0.0, 0.0), 0, [0] * 64)
        with self.assertRaises(ValueError):
            be.serialize_bsdf((4, 4, 4), 50.5, (0.0, 0.0, 0.0), 0, [0] * 64)

        # Boundary values 4, 32, 0.25, 50.0 succeed.
        raw_min = be.serialize_bsdf((4, 4, 4), 0.25, (0.0, 0.0, 0.0), 0, [0] * 64)
        self.assertEqual(be.verify_bsdf_bytes(raw_min)["voxel_size_mm"], 0.25)
        raw_max = be.serialize_bsdf((32, 4, 4), 50.0, (0.0, 0.0, 0.0), 0, [0] * (32 * 16))
        self.assertEqual(be.verify_bsdf_bytes(raw_max)["voxel_size_mm"], 50.0)

        # NaN -> 0, +inf -> 127, -inf -> -127 matching `local_sdf.rs:230-237`.
        values = [float("nan"), float("inf"), float("-inf")]
        idx_box = [0]

        def _nonfinite_sampler(_p: Tuple[float, float, float]) -> float:
            i = idx_box[0]
            idx_box[0] += 1
            return values[i] if i < 3 else 0.0

        nf_raw = be.bake_sdf_from_sampler((4, 4, 4), 1.0, (0.0, 0.0, 0.0), 0, _nonfinite_sampler)
        voxels = struct.unpack_from("<64b", nf_raw, 32)
        self.assertEqual(voxels[0], 0)
        self.assertEqual(voxels[1], 127)
        self.assertEqual(voxels[2], -127)

        # Demo helper still produces verified 4,136-byte 16x16x16 `.bsdf`.
        demo = be._build_demo_bsdf_bytes()
        self.assertEqual(len(demo), 4136)
        self.assertEqual(be.verify_bsdf_bytes(demo)["byte_size"], 4136)


class TestBclipWireParity(unittest.TestCase):
    def test_bclip_header_quantization_root_motion_and_checksum(self) -> None:
        q0 = (0.0, 0.0, 0.0, 1.0)
        q1 = be._axis_angle_quat("Z", 90.0)
        clip = be.BclipData(
            clip_name="test_clip",
            fps=30,
            frame_count=2,
            duration_ms=1000,
            looping=False,
            additive=False,
            tracks=[
                be.BclipBoneTrack(
                    bone_id=be.RAGE9_BIPED_V1_BONE_IDS["SKEL_R_Hand"],
                    translations=[(0.0, 0.0, 0.0), (1.0, -0.25, 0.125)],
                    rotations=[q0, q1],
                )
            ],
            root_motion=[(0.0, 0.0, 0.0, 0.0), (0.0, 0.5, 0.0, 15.0)],
            markers=[be.BclipMarker(time_ms=500, kind=4, name="prop_cup")],
        )
        raw = be.serialize_bclip(clip)
        self.assertEqual(raw[0:4], b"BCLP")

        info = be.verify_bclip_bytes(raw)
        self.assertEqual(info["magic"], "BCLP")
        self.assertEqual(info["version"], 1)
        self.assertTrue(info["has_root_motion"])
        self.assertFalse(info["looping"])
        self.assertEqual(info["fps"], 30)
        self.assertEqual(info["bone_count"], 1)
        self.assertEqual(info["frame_count"], 2)
        self.assertEqual(info["marker_count"], 1)
        self.assertEqual(info["clip_id_hash"], be._fnv1a_64(b"test_clip"))

        # Check exact quantized bytes after 32B header + 4B track descriptor:
        # Frame 0 trans (0,0,0), Frame 1 trans (2000, -500, 250) in half-mm i16.
        t0 = struct.unpack_from("<hhh", raw, 36)
        t1 = struct.unpack_from("<hhh", raw, 42)
        self.assertEqual(t0, (0, 0, 0))
        self.assertEqual(t1, (2000, -500, 250))

        # Frame 0 quat (0,0,0,32767), Frame 1 quat ~ (0, 0, 23170, 23170).
        r0 = struct.unpack_from("<hhhh", raw, 48)
        r1 = struct.unpack_from("<hhhh", raw, 56)
        self.assertEqual(r0, (0, 0, 0, 32767))
        self.assertAlmostEqual(r1[2] / 32767.0, math.sin(math.pi / 4.0), places=4)
        self.assertAlmostEqual(r1[3] / 32767.0, math.cos(math.pi / 4.0), places=4)

        # Root motion frame 1 at offset 64 + 8 = 72: (0, 1000, 0, 1500).
        rm1 = struct.unpack_from("<hhhh", raw, 72)
        self.assertEqual(rm1, (0, 1000, 0, 1500))

        # Corrupt byte -> checksum error.
        bad = bytearray(raw)
        bad[10] ^= 0xFF
        with self.assertRaises(ValueError):
            be.verify_bclip_bytes(bytes(bad))


class TestMixamoAndArmatureMath(unittest.TestCase):
    def test_mixamo_unapplied_scale_001_and_rot_x_90_to_canonical(self) -> None:
        mixamo_arm_q = be._axis_angle_quat("X", 90.0)
        mixamo_scale = (0.01, 0.01, 0.01)

        # Armature local delta: +10 cm along +Y (Mixamo up), +25 cm along +Z (Mixamo forward).
        # Yaw rotation in Mixamo local space: +30 deg around +Y.
        loc_arm = (5.0, 10.0, 25.0)
        rot_arm = be._axis_angle_quat("Y", 30.0)

        loc_canon, rot_canon = be.armature_bone_delta_to_canonical(
            loc_arm, rot_arm, mixamo_arm_q, mixamo_scale
        )
        # Canonical z_up_rh: +X -> +X (0.05 m), +Y -> +Z (+0.10 m), +Z -> -Y (-0.25 m).
        self.assertAlmostEqual(loc_canon[0], 0.05, places=6)
        self.assertAlmostEqual(loc_canon[1], -0.25, places=6)
        self.assertAlmostEqual(loc_canon[2], 0.10, places=6)

        # RotY(+30°) in Y-up becomes RotZ(+30°) in Z-up!
        expected_rot = be._axis_angle_quat("Z", 30.0)
        self.assertLess(_quat_angle_between_deg(rot_canon, expected_rot), 1e-4)

        # Actor B Mixamo rig staged rotated 180° around world Z (facing Actor A) keeps exact
        # character-local canonical deltas (Z heading yaw is stripped from basis!).
        mixamo_actor_b_q = be._quat_mul(be._axis_angle_quat("Z", 180.0), mixamo_arm_q)
        loc_b, rot_b = be.armature_bone_delta_to_canonical(
            loc_arm, rot_arm, mixamo_actor_b_q, mixamo_scale
        )
        self.assertAlmostEqual(loc_b[0], 0.05, places=6)
        self.assertAlmostEqual(loc_b[1], -0.25, places=6)
        self.assertAlmostEqual(loc_b[2], 0.10, places=6)
        self.assertLess(_quat_angle_between_deg(rot_b, expected_rot), 1e-4)

    def test_vertical_z_root_yaw_no_gimbal_lock(self) -> None:
        # Vertical +Z root bone (Rigify / Mixamo style) has rest orientation RotX(+90°).
        # Also test horizontal +X root bone (rest orientation RotY(+90°)) which hits classic XYZ gimbal lock.
        for rest_q in (be._axis_angle_quat("X", 90.0), be._axis_angle_quat("Y", 90.0)):
            for yaw_deg in (-170.0, -135.0, -90.0, -45.0, 0.0, 30.0, 90.0, 145.0):
                yaw_q = be._axis_angle_quat("Z", yaw_deg)
                pose_q = be._quat_mul(yaw_q, rest_q)
                extracted_deg = math.degrees(
                    be.extract_root_yaw_rad((0.0, 0.0, 0.0, 1.0), pose_q, rest_q)
                )
                diff = math.degrees(
                    math.atan2(
                        math.sin(math.radians(extracted_deg - yaw_deg)),
                        math.cos(math.radians(extracted_deg - yaw_deg)),
                    )
                )
                self.assertLess(
                    abs(diff),
                    1e-4,
                    f"gimbal lock / yaw error for rest={rest_q}, expected={yaw_deg}, got={extracted_deg}",
                )

        # Mixamo FBX armature (`rot_x=+90°`) whose vertical root bone turns +60° around Mixamo +Y:
        mixamo_arm_q = be._axis_angle_quat("X", 90.0)
        rest_q = be._axis_angle_quat("X", 45.0)
        pose_q = be._quat_mul(be._axis_angle_quat("Y", 60.0), rest_q)
        extracted_mixamo_deg = math.degrees(
            be.extract_root_yaw_rad(mixamo_arm_q, pose_q, rest_q)
        )
        self.assertAlmostEqual(extracted_mixamo_deg, 60.0, places=4)

    def test_retarget_delta_across_different_bone_rolls_and_armature_scales(self) -> None:
        # Source: Mixamo Y-up cm armature (`scale=0.01`, `rot_x=+90°`), arm raises forward by -45° around X.
        src_arm_q = be._axis_angle_quat("X", 90.0)
        src_scale = (0.01, 0.01, 0.01)
        loc_canon, rot_canon = be.armature_bone_delta_to_canonical(
            (0.0, 5.0, 10.0), be._axis_angle_quat("Y", 35.0), src_arm_q, src_scale
        )

        # Target: Canonical Z-up meter rig whose bone has an arbitrary 90° X + 37° Y roll in Edit Mode.
        dst_rest_q = be._quat_mul(be._axis_angle_quat("X", 90.0), be._axis_angle_quat("Y", 37.0))
        dst_loc_basis, dst_rot_basis = be.retarget_canonical_delta_to_bone_basis(
            loc_canon, rot_canon, dst_rest_q
        )

        # Verify forward kinematics round-trip on target rig recovers the exact canonical delta:
        # q_delta_dst_arm = q_dst_rest * q_basis * q_dst_rest^-1
        recovered_rot = be._quat_normalize(
            be._quat_mul(be._quat_mul(dst_rest_q, dst_rot_basis), be._quat_conj(dst_rest_q))
        )
        recovered_loc = be._quat_rotate_vec(dst_rest_q, dst_loc_basis)
        self.assertLess(_quat_angle_between_deg(recovered_rot, rot_canon), 1e-4)
        for i in range(3):
            self.assertAlmostEqual(recovered_loc[i], loc_canon[i], places=6)

    def test_mixamo_3_spine_tolerance_and_missing_root_validation(self) -> None:
        self.assertEqual(be.MIXAMO_TO_RAGE9_BONE_MAP["mixamorig:Spine2"], "SKEL_Spine3")

        mixamo_3_spine_bones = [
            "mixamorig:Hips",
            "mixamorig:Spine",
            "mixamorig:Spine1",
            "mixamorig:Spine2",
            "mixamorig:Neck",
            "mixamorig:Head",
            "mixamorig:LeftShoulder",
            "mixamorig:LeftArm",
            "mixamorig:LeftForeArm",
            "mixamorig:LeftHand",
            "mixamorig:RightShoulder",
            "mixamorig:RightArm",
            "mixamorig:RightForeArm",
            "mixamorig:RightHand",
            "mixamorig:LeftUpLeg",
            "mixamorig:LeftLeg",
            "mixamorig:LeftFoot",
            "mixamorig:RightUpLeg",
            "mixamorig:RightLeg",
            "mixamorig:RightFoot",
        ]
        # 3-spine Mixamo maps Spine2 -> SKEL_Spine3.
        self.assertEqual(be._remap_bone_name("mixamorig:Spine2", mixamo_3_spine_bones), "SKEL_Spine3")
        # 4-spine rig with Spine3 keeps Spine2 -> SKEL_Spine2 and Spine3 -> SKEL_Spine3.
        mixamo_4_spine_bones = mixamo_3_spine_bones + ["mixamorig:Spine3"]
        self.assertEqual(be._remap_bone_name("mixamorig:Spine2", mixamo_4_spine_bones), "SKEL_Spine2")
        self.assertEqual(be._remap_bone_name("mixamorig:Spine3", mixamo_4_spine_bones), "SKEL_Spine3")

        # Raw 3-spine Mixamo rig (no Root, no Spine3) passes `validate_scene_export` cleanly!
        scene_data = be.SceneExportData(
            pack_id="test.mixamo",
            pack_name="Mixamo Test",
            pack_version="0.1.0",
            scene_id="mixamo_scene",
            display_name="Mixamo Scene",
            fps=30,
            unit_scale=1.0,
            roles=[
                be.RoleData(
                    slot="initiator",
                    anim_dict="test@mixamo",
                    bones=mixamo_3_spine_bones,
                )
            ],
            nodes=[be.NodeData(id="idle", start_frame=1, end_frame=31, duration_sec=1.0)],
        )
        self.assertEqual(be.validate_scene_export(scene_data), [])

        # Removing a truly required bone (Head) still triggers validation error.
        broken_bones = [b for b in mixamo_3_spine_bones if b != "mixamorig:Head"]
        scene_data.roles[0].bones = broken_bones
        errs = be.validate_scene_export(scene_data)
        self.assertTrue(any("SKEL_Head" in e for e in errs))

    def test_extract_bclips_and_root_motion_with_mock_mixamo_armature(self) -> None:
        # Simulate a raw Mixamo FBX armature with unapplied scale=(0.01,0.01,0.01) & rot_x=+90°,
        # vertical root bone, and 3-spine hierarchy.
        arm_world = MockMat4(
            loc=(0.0, 0.0, 0.0),
            rot_xyzw=be._axis_angle_quat("X", 90.0),
            scale=(0.01, 0.01, 0.01),
        )
        root_rest = MockMat4((0.0, 0.0, 0.0), be._axis_angle_quat("X", 90.0))
        hips_rest = MockMat4((0.0, 95.0, 0.0), (0.0, 0.0, 0.0, 1.0))
        spine2_rest = MockMat4((0.0, 140.0, 0.0), (0.0, 0.0, 0.0, 1.0))

        db_root = MockDataBone("SKEL_ROOT", root_rest)
        db_hips = MockDataBone("mixamorig:Hips", hips_rest)
        db_spine2 = MockDataBone("mixamorig:Spine2", spine2_rest)

        # Frame 1: rest pose; Frame 2: root turns +45° around Mixamo +Y & moves +50cm forward (+Z),
        # Hips lifts +10cm (+Y), Spine2 turns +20° around Mixamo +Y.
        def root_mat_fn(frame: int) -> MockMat4:
            if frame == 1:
                return root_rest
            q_pose = be._quat_mul(be._axis_angle_quat("Y", 45.0), be._axis_angle_quat("X", 90.0))
            return MockMat4((0.0, 0.0, 50.0), q_pose)

        pb_root = MockPoseBone("SKEL_ROOT", db_root, root_mat_fn, parent=None)

        def hips_mat_fn(frame: int) -> MockMat4:
            if frame == 1:
                return hips_rest
            # Move relative to root so local pelvis delta is +10cm along Mixamo +Y.
            local_rest = root_rest.inverted() @ hips_rest
            delta_in_root = be._quat_rotate_vec(be._quat_conj(root_rest._rot), (0.0, 10.0, 0.0))
            local_posed = MockMat4(
                (
                    local_rest._loc[0] + delta_in_root[0],
                    local_rest._loc[1] + delta_in_root[1],
                    local_rest._loc[2] + delta_in_root[2],
                ),
                local_rest._rot,
            )
            return pb_root.matrix @ local_posed

        pb_hips = MockPoseBone("mixamorig:Hips", db_hips, hips_mat_fn, parent=pb_root)

        def spine2_mat_fn(frame: int) -> MockMat4:
            local_rest = hips_rest.inverted() @ spine2_rest
            if frame == 1:
                return pb_hips.matrix @ local_rest
            local_posed = MockMat4(local_rest._loc, be._axis_angle_quat("Y", 20.0))
            return pb_hips.matrix @ local_posed

        pb_spine2 = MockPoseBone("mixamorig:Spine2", db_spine2, spine2_mat_fn, parent=pb_hips)

        arm = MockArmature("MixamoArm", arm_world, [db_root, db_hips, db_spine2], [pb_root, pb_hips, pb_spine2])
        scene = MockScene([arm])
        node = be.NodeData(id="step", start_frame=1, end_frame=2, duration_sec=1.0 / 30.0)

        rm = be._extract_root_motion_for_node(scene, {"initiator": arm}, node, fps=30)
        self.assertAlmostEqual(rm["initiator"].displacement_m[0], 0.0, places=5)
        self.assertAlmostEqual(rm["initiator"].displacement_m[1], -0.50, places=5)
        self.assertAlmostEqual(rm["initiator"].displacement_m[2], 0.0, places=5)
        self.assertAlmostEqual(rm["initiator"].yaw_delta_deg, 45.0, places=3)

        clips = be._extract_bclips_for_node(scene, {"initiator": arm}, node, fps=30)
        clip = clips["initiator"]
        tracks_by_id = {t.bone_id: t for t in clip.tracks}
        self.assertIn(11816, tracks_by_id)  # mixamorig:Hips -> SKEL_Pelvis
        self.assertIn(24818, tracks_by_id)  # mixamorig:Spine2 -> SKEL_Spine3

        # SKEL_Pelvis translation at frame 2 must be +0.10 m along canonical +Z (NOT 10.0 along +Y!).
        pelvis_t1 = tracks_by_id[11816].translations[1]
        self.assertAlmostEqual(pelvis_t1[0], 0.0, places=5)
        self.assertAlmostEqual(pelvis_t1[1], 0.0, places=5)
        self.assertAlmostEqual(pelvis_t1[2], 0.10, places=5)

        # SKEL_Spine3 rotation at frame 2 must be RotZ(+20°).
        spine3_r1 = tracks_by_id[24818].rotations[1]
        self.assertLess(_quat_angle_between_deg(spine3_r1, be._axis_angle_quat("Z", 20.0)), 1e-3)

        # Root motion frame 1: (0, -0.50, 0, +45.0°).
        self.assertIsNotNone(clip.root_motion)
        dx, dy, dz, dyaw = clip.root_motion[1]
        self.assertAlmostEqual(dx, 0.0, places=5)
        self.assertAlmostEqual(dy, -0.50, places=5)
        self.assertAlmostEqual(dz, 0.0, places=5)
        self.assertAlmostEqual(dyaw, 45.0, places=3)

    def test_assign_action_with_slot_blender4_and_blender5(self) -> None:
        # Blender 4.x mock: animation_data has NO `action_slot` attribute.
        class AnimData4:
            action = None

        class Obj4:
            name = "Arm4"
            animation_data = AnimData4()

            def animation_data_create(self):
                return self.animation_data

        act4 = object()
        obj4 = Obj4()
        be._assign_action_with_slot(obj4, act4)
        self.assertIs(obj4.animation_data.action, act4)

        # Blender 5.x mock: animation_data HAS `action_slot`, action has `slots.new(...)`.
        class Slot5:
            def __init__(self, target_id_type: str, name: str) -> None:
                self.target_id_type = target_id_type
                self.name = name

        class SlotCollection5(list):
            def new(self, id_type: str, name: str) -> Slot5:
                s = Slot5(id_type, name)
                self.append(s)
                return s

        class Action5:
            def __init__(self) -> None:
                self.slots = SlotCollection5()

        class AnimData5:
            action = None
            action_slot = None
            action_suitable_slots: List[Any] = []

        class Obj5:
            name = "Arm5"
            animation_data = AnimData5()

            def animation_data_create(self):
                return self.animation_data

        act5 = Action5()
        obj5 = Obj5()
        be._assign_action_with_slot(obj5, act5)
        self.assertIs(obj5.animation_data.action, act5)
        self.assertIsNotNone(obj5.animation_data.action_slot)
        self.assertEqual(obj5.animation_data.action_slot.target_id_type, "OBJECT")
        self.assertEqual(obj5.animation_data.action_slot.name, "Arm5")

    def test_sketchfab_gltf_biped_2_spine_and_joint_suffix_remapping(self) -> None:
        # Exact bone list from Sketchfab `dance_male_flossing_40_frames_loop.glb`
        # (trailing glTF joint indices `_01`..`_029`, lowercase `bip ` prefix, 2-spine rig).
        sketchfab_bones = [
            "_rootJoint",
            "bip_01",
            "bip Pelvis_02",
            "bip Spine_03",
            "bip Spine1_04",
            "bip Neck_05",
            "bip Head_06",
            "bip L Clavicle_07",
            "bip L UpperArm_08",
            "bip L Forearm_09",
            "bip L Hand_010",
            "bip R Clavicle_015",
            "bip R UpperArm_016",
            "bip R Forearm_017",
            "bip R Hand_018",
            "bip L Thigh_023",
            "bip L Calf_024",
            "bip L Foot_025",
            "bip R Thigh_027",
            "bip R Calf_028",
            "bip R Foot_029",
        ]

        expected_map = {
            "_rootJoint": "SKEL_ROOT",
            "bip_01": "SKEL_ROOT",
            "bip Pelvis_02": "SKEL_Pelvis",
            "bip Spine_03": "SKEL_Spine0",
            "bip Spine1_04": "SKEL_Spine3",
            "bip Neck_05": "SKEL_Neck_1",
            "bip Head_06": "SKEL_Head",
            "bip L Clavicle_07": "SKEL_L_Clavicle",
            "bip L UpperArm_08": "SKEL_L_UpperArm",
            "bip L Forearm_09": "SKEL_L_Forearm",
            "bip L Hand_010": "SKEL_L_Hand",
            "bip R Clavicle_015": "SKEL_R_Clavicle",
            "bip R UpperArm_016": "SKEL_R_UpperArm",
            "bip R Forearm_017": "SKEL_R_Forearm",
            "bip R Hand_018": "SKEL_R_Hand",
            "bip L Thigh_023": "SKEL_L_Thigh",
            "bip L Calf_024": "SKEL_L_Calf",
            "bip L Foot_025": "SKEL_L_Foot",
            "bip R Thigh_027": "SKEL_R_Thigh",
            "bip R Calf_028": "SKEL_R_Calf",
            "bip R Foot_029": "SKEL_R_Foot",
        }
        for raw_name, expected_canon in expected_map.items():
            self.assertEqual(
                be._remap_bone_name(raw_name, sketchfab_bones),
                expected_canon,
                f"Sketchfab bone '{raw_name}' should map to '{expected_canon}'",
            )

        self.assertEqual(be._missing_required_biped_bones(sketchfab_bones), [])
        # Preserve single-digit canonical suffixes like `SKEL_Neck_1`.
        self.assertEqual(be._strip_bone_namespace("SKEL_Neck_1"), "SKEL_Neck_1")
        # 3-spine `bip` rig keeps `Spine1` -> `SKEL_Spine1` and promotes `Spine2` -> `SKEL_Spine3`.
        sketchfab_3_spine = sketchfab_bones + ["bip Spine2_30"]
        self.assertEqual(be._remap_bone_name("bip Spine1_04", sketchfab_3_spine), "SKEL_Spine1")
        self.assertEqual(be._remap_bone_name("bip Spine2_30", sketchfab_3_spine), "SKEL_Spine3")

        scene_data = be.SceneExportData(
            pack_id="test.sketchfab",
            pack_name="Sketchfab Floss Test",
            pack_version="0.1.0",
            scene_id="sketchfab_floss",
            display_name="Sketchfab Floss",
            fps=60,
            unit_scale=1.0,
            roles=[
                be.RoleData(
                    slot="initiator",
                    anim_dict="test@sketchfab",
                    bones=sketchfab_bones,
                )
            ],
            nodes=[be.NodeData(id="floss", start_frame=1, end_frame=96, duration_sec=1.6)],
        )
        self.assertEqual(be.validate_scene_export(scene_data), [])

    def test_compute_rest_to_upright_quat_sketchfab_yup_and_canonical_zup(self) -> None:
        # 1) Y-up lying Sketchfab glTF rest pose (+Y = Up, +X = Left, +Z = Forward) -> exact +90° X.
        q_yup = be.compute_rest_to_upright_quat(
            pelvis_pos=(0.0, 0.95, 0.0),
            head_pos=(0.0, 1.65, 0.0),
            l_shoulder_pos=(0.20, 1.46, 0.0),
            r_shoulder_pos=(-0.20, 1.46, 0.0),
        )
        expected_rx90 = be._axis_angle_quat("X", 90.0)
        self.assertLess(_quat_angle_between_deg(q_yup, expected_rx90), 1e-6)
        for i in range(4):
            self.assertAlmostEqual(q_yup[i], expected_rx90[i], places=6)

        # Applying q_yup rotates Y-up landmarks directly into canonical Z-up (+X = Left, -Y = Forward, +Z = Up).
        up_rot = be._quat_rotate_vec(q_yup, (0.0, 1.0, 0.0))
        fwd_rot = be._quat_rotate_vec(q_yup, (0.0, 0.0, 1.0))
        left_rot = be._quat_rotate_vec(q_yup, (1.0, 0.0, 0.0))
        self.assertAlmostEqual(up_rot[2], 1.0, places=6)
        self.assertAlmostEqual(fwd_rot[1], -1.0, places=6)
        self.assertAlmostEqual(left_rot[0], 1.0, places=6)

        # 2) Already upright canonical Z-up -Y-forward rest pose -> exact identity (0, 0, 0, 1).
        q_zup = be.compute_rest_to_upright_quat(
            pelvis_pos=(0.0, 0.0, 0.95),
            head_pos=(0.0, 0.0, 1.65),
            l_shoulder_pos=(0.20, 0.0, 1.46),
            r_shoulder_pos=(-0.20, 0.0, 1.46),
        )
        self.assertEqual(q_zup, (0.0, 0.0, 0.0, 1.0))

        # Slight natural slouch (head 2 cm forward along -Y) still returns exact identity.
        q_slouch = be.compute_rest_to_upright_quat(
            pelvis_pos=(0.0, 0.0, 0.95),
            head_pos=(0.0, -0.02, 1.65),
            l_shoulder_pos=(0.20, 0.0, 1.46),
            r_shoulder_pos=(-0.20, 0.0, 1.46),
        )
        self.assertEqual(q_slouch, (0.0, 0.0, 0.0, 1.0))

        # 3) -Y-up lying rest pose -> exact -90° X.
        q_neg_y = be.compute_rest_to_upright_quat(
            pelvis_pos=(0.0, -0.95, 0.0),
            head_pos=(0.0, -1.65, 0.0),
            l_shoulder_pos=(0.20, -1.46, 0.0),
            r_shoulder_pos=(-0.20, -1.46, 0.0),
        )
        self.assertLess(_quat_angle_between_deg(q_neg_y, be._axis_angle_quat("X", -90.0)), 1e-6)

        # 4) Reversed Z-up (+Y forward, -X left) -> exact 180° Z.
        q_rev = be.compute_rest_to_upright_quat(
            pelvis_pos=(0.0, 0.0, 0.95),
            head_pos=(0.0, 0.0, 1.65),
            l_shoulder_pos=(-0.20, 0.0, 1.46),
            r_shoulder_pos=(0.20, 0.0, 1.46),
        )
        self.assertLess(_quat_angle_between_deg(q_rev, be._axis_angle_quat("Z", 180.0)), 1e-6)

        # 5) Degenerate landmarks return safe identity.
        self.assertEqual(
            be.compute_rest_to_upright_quat(
                (0.0, 0.0, 0.0), (0.0, 0.0, 0.0), (0.2, 0.0, 0.0), (-0.2, 0.0, 0.0)
            ),
            (0.0, 0.0, 0.0, 1.0),
        )


class TestBvhConversion(unittest.TestCase):
    MIXAMO_CM_YUP_BVH = """HIERARCHY
ROOT Hips
{
    OFFSET 0.0 95.0 0.0
    CHANNELS 6 Xposition Yposition Zposition Zrotation Xrotation Yrotation
    JOINT Spine
    {
        OFFSET 0.0 12.0 0.0
        CHANNELS 3 Zrotation Xrotation Yrotation
        JOINT Spine1
        {
            OFFSET 0.0 11.0 0.0
            CHANNELS 3 Zrotation Xrotation Yrotation
            JOINT Spine2
            {
                OFFSET 0.0 11.0 0.0
                CHANNELS 3 Zrotation Xrotation Yrotation
                JOINT Neck
                {
                    OFFSET 0.0 12.0 0.0
                    CHANNELS 3 Zrotation Xrotation Yrotation
                    JOINT Head
                    {
                        OFFSET 0.0 20.0 0.0
                        CHANNELS 3 Zrotation Xrotation Yrotation
                        End Site
                        {
                            OFFSET 0.0 17.0 0.0
                        }
                    }
                }
                JOINT LeftArm
                {
                    OFFSET 18.0 0.0 0.0
                    CHANNELS 3 Zrotation Xrotation Yrotation
                    End Site
                    {
                        OFFSET 26.0 0.0 0.0
                    }
                }
                JOINT RightArm
                {
                    OFFSET -18.0 0.0 0.0
                    CHANNELS 3 Zrotation Xrotation Yrotation
                    End Site
                    {
                        OFFSET -26.0 0.0 0.0
                    }
                }
            }
        }
    }
}
MOTION
Frames: 3
Frame Time: 0.0333333
0.0 95.0 0.0 0.0 0.0 0.0  0.0 0.0 0.0  0.0 0.0 0.0  0.0 0.0 0.0  0.0 0.0 0.0  0.0 0.0 0.0  0.0 0.0 0.0  0.0 0.0 0.0
0.0 97.0 20.0 0.0 0.0 30.0  0.0 0.0 0.0  0.0 0.0 0.0  0.0 0.0 0.0  0.0 0.0 0.0  0.0 0.0 45.0  0.0 -30.0 0.0  0.0 0.0 0.0
0.0 95.0 40.0 0.0 0.0 60.0  0.0 0.0 0.0  0.0 0.0 0.0  0.0 0.0 0.0  0.0 0.0 0.0  0.0 0.0 90.0  0.0 -60.0 0.0  0.0 0.0 0.0
"""

    def test_bvh_yup_cm_autodetect_deltas_and_root_motion(self) -> None:
        clip = be._bvh_to_bclip_data(self.MIXAMO_CM_YUP_BVH, "mixamo_walk")
        self.assertEqual(clip.fps, 30)
        self.assertEqual(clip.frame_count, 3)

        tracks = {t.bone_id: t for t in clip.tracks}
        # 3-spine BVH maps Spine2 -> SKEL_Spine3 (24818).
        self.assertIn(11816, tracks)  # SKEL_Pelvis
        self.assertIn(24818, tracks)  # SKEL_Spine3
        self.assertIn(31086, tracks)  # SKEL_Head
        self.assertIn(45509, tracks)  # SKEL_L_UpperArm

        # Pelvis translations: rest-relative, cm -> meters (0.01), Y-up -> Z-up (RotX(+90°)).
        p0, p1, p2 = tracks[11816].translations
        self.assertAlmostEqual(p0[0], 0.0, places=5)
        self.assertAlmostEqual(p0[1], 0.0, places=5)
        self.assertAlmostEqual(p0[2], 0.0, places=5)
        # +20 cm along +Z_bvh -> -0.20 m along Y_canon; +2 cm along +Y_bvh -> +0.02 m along Z_canon.
        self.assertAlmostEqual(p1[0], 0.0, places=5)
        self.assertAlmostEqual(p1[1], -0.20, places=5)
        self.assertAlmostEqual(p1[2], 0.02, places=5)
        self.assertAlmostEqual(p2[1], -0.40, places=5)
        self.assertAlmostEqual(p2[2], 0.0, places=5)

        # Head rotation at frame 1: Yrotation=45° in Y-up -> RotZ(+45°) in canonical Z-up!
        head_r1 = tracks[31086].rotations[1]
        self.assertLess(_quat_angle_between_deg(head_r1, be._axis_angle_quat("Z", 45.0)), 1e-3)

        # LeftArm rotation at frame 1: Xrotation=-30° in Y-up -> RotX(-30°) in canonical Z-up!
        arm_r1 = tracks[45509].rotations[1]
        self.assertLess(_quat_angle_between_deg(arm_r1, be._axis_angle_quat("X", -30.0)), 1e-3)

        # Root motion must be extracted (NOT None!) with per-frame Z-up meter & yaw deltas!
        self.assertIsNotNone(clip.root_motion)
        self.assertEqual(len(clip.root_motion), 3)
        self.assertEqual(clip.root_motion[0], (0.0, 0.0, 0.0, 0.0))
        dx1, dy1, dz1, dyaw1 = clip.root_motion[1]
        self.assertAlmostEqual(dx1, 0.0, places=5)
        self.assertAlmostEqual(dy1, -0.20, places=5)
        self.assertAlmostEqual(dz1, 0.02, places=5)
        self.assertAlmostEqual(dyaw1, 30.0, places=3)
        dx2, dy2, dz2, dyaw2 = clip.root_motion[2]
        self.assertAlmostEqual(dx2, 0.0, places=5)
        self.assertAlmostEqual(dy2, -0.20, places=5)
        self.assertAlmostEqual(dz2, -0.02, places=5)
        self.assertAlmostEqual(dyaw2, 30.0, places=3)

        # Full binary round-trip verification.
        raw = be.serialize_bclip(clip)
        info = be.verify_bclip_bytes(raw)
        self.assertTrue(info["has_root_motion"])

    def test_bvh_inch_scale_and_explicit_overrides(self) -> None:
        # Inch Y-up BVH (pelvis_to_head = 26 inches -> auto scale = 0.0254).
        inch_bvh = """HIERARCHY
ROOT Hips
{
    OFFSET 0.0 37.0 0.0
    CHANNELS 6 Xposition Yposition Zposition Zrotation Xrotation Yrotation
    JOINT Head
    {
        OFFSET 0.0 26.0 0.0
        CHANNELS 3 Zrotation Xrotation Yrotation
    }
}
MOTION
Frames: 2
Frame Time: 0.0333333
0.0 37.0 0.0 0.0 0.0 0.0  0.0 0.0 0.0
0.0 37.0 10.0 0.0 0.0 0.0  0.0 0.0 0.0
"""
        clip_inch = be._bvh_to_bclip_data(inch_bvh, "inch_step")
        # 10 inches forward (+Z_bvh) -> -0.254 m along canonical Y.
        self.assertAlmostEqual(clip_inch.root_motion[1][1], -0.254, places=5)

        # Explicit overrides (`up_axis="z"`, `unit_scale=1.0`) preserve raw Z-up meters verbatim.
        clip_override = be._bvh_to_bclip_data(inch_bvh, "override_test", up_axis="z", unit_scale=1.0)
        self.assertAlmostEqual(clip_override.root_motion[1][2], 10.0, places=5)

        # CLI pack conversion round-trip.
        with tempfile.TemporaryDirectory() as tmp:
            bvh_file = Path(tmp) / "walk.bvh"
            bvh_file.write_text(self.MIXAMO_CM_YUP_BVH, encoding="utf-8")
            bclip_path, manifest_path, info = be.convert_bvh_file_to_pack(bvh_file, Path(tmp) / "out")
            self.assertTrue(bclip_path.is_file())
            self.assertTrue(manifest_path.is_file())
            self.assertTrue(info["has_root_motion"])


class TestSocketAuthoring(unittest.TestCase):
    def test_socket_transform_relative_to_posed_parent_bone(self) -> None:
        # Head bone tilted 45° forward (Rx(-45°)) on frame 1.
        # Socket Empty is rigidly parented to SKEL_Head at local offset (0, -0.10, 0) with 0° relative rotation.
        head_pose_q = be._axis_angle_quat("X", -45.0)
        bone_pos = (0.0, 0.0, 1.61)
        expected_offset = (0.0, -0.10, 0.02)
        world_delta = be._quat_rotate_vec(head_pose_q, expected_offset)
        sock_world_pos = (
            bone_pos[0] + world_delta[0],
            bone_pos[1] + world_delta[1],
            bone_pos[2] + world_delta[2],
        )

        # Pure math check: relative to posed parent bone, offset & rotation are unskewed!
        off, rot_deg = be.compute_socket_local_transform_pure(
            sock_world_pos, head_pose_q, bone_pos, head_pose_q
        )
        self.assertAlmostEqual(off[0], expected_offset[0], places=6)
        self.assertAlmostEqual(off[1], expected_offset[1], places=6)
        self.assertAlmostEqual(off[2], expected_offset[2], places=6)
        self.assertAlmostEqual(rot_deg[0], 0.0, places=4)
        self.assertAlmostEqual(rot_deg[1], 0.0, places=4)
        self.assertAlmostEqual(rot_deg[2], 0.0, places=4)

        # Full `_compute_socket_transform_local` check with mock posed armature (root unrotated, head tilted 45°).
        root_rest = MockMat4((0.0, 0.0, 0.0), (0.0, 0.0, 0.0, 1.0))
        head_rest = MockMat4(bone_pos, be._axis_angle_quat("X", 90.0))  # vertical +Z bone
        head_posed = MockMat4(bone_pos, be._quat_mul(head_pose_q, be._axis_angle_quat("X", 90.0)))

        db_root = MockDataBone("SKEL_ROOT", root_rest)
        db_head = MockDataBone("SKEL_Head", head_rest)
        pb_root = MockPoseBone("SKEL_ROOT", db_root, lambda _f: root_rest)
        pb_head = MockPoseBone("SKEL_Head", db_head, lambda _f: head_posed, parent=pb_root)
        arm = MockArmature("Rig", MockMat4(), [db_root, db_head], [pb_root, pb_head])
        scene = MockScene([arm])

        class MockSock:
            matrix_world = MockMat4(sock_world_pos, head_pose_q)

            def evaluated_get(self, _dg):
                return self

        off2, rot_deg2 = be._compute_socket_transform_local(scene, MockSock(), arm, "SKEL_Head", 1)
        self.assertAlmostEqual(off2[0], expected_offset[0], places=6)
        self.assertAlmostEqual(off2[1], expected_offset[1], places=6)
        self.assertAlmostEqual(off2[2], expected_offset[2], places=6)
        self.assertAlmostEqual(rot_deg2[0], 0.0, places=4)
        self.assertAlmostEqual(rot_deg2[1], 0.0, places=4)
        self.assertAlmostEqual(rot_deg2[2], 0.0, places=4)

    def test_create_starter_rig_socket_identity_rotation_and_spec(self) -> None:
        self.assertFalse(csr.HAS_BPY)
        self.assertEqual(len(csr.RAGE9_BIPED_V1_SPEC), 22)

        # Verify `_create_socket_empty` sets `matrix_parent_inverse = Identity(4)` and
        # `matrix_world = Matrix.Translation(Vector(world_pos))` (canonical identity rotation).
        created_objects: List[Any] = []

        class FakeEmpty(dict):
            def __init__(self, name: str) -> None:
                super().__init__()
                self.name = name
                self.empty_display_type = ""
                self.empty_display_size = 0.0
                self.parent = None
                self.parent_type = ""
                self.parent_bone = ""
                self.matrix_parent_inverse = None
                self.matrix_world = None

        class FakeMat:
            def __init__(self, kind: str, arg: Any) -> None:
                self.kind = kind
                self.arg = arg

            @staticmethod
            def Identity(n: int) -> FakeMat:
                return FakeMat("IDENTITY", n)

            @staticmethod
            def Translation(vec: Any) -> FakeMat:
                return FakeMat("TRANSLATION", vec)

        class FakeBpy:
            class data:
                class objects:
                    @staticmethod
                    def new(name: str, _data: Any) -> FakeEmpty:
                        e = FakeEmpty(name)
                        created_objects.append(e)
                        return e

            class context:
                class view_layer:
                    @staticmethod
                    def update() -> None:
                        pass

        class FakeScene:
            class collection:
                class objects:
                    @staticmethod
                    def link(_obj: Any) -> None:
                        pass

        orig_bpy, orig_mat, orig_vec = csr.bpy, csr.Matrix, csr.Vector
        try:
            csr.bpy = FakeBpy
            csr.Matrix = FakeMat
            csr.Vector = lambda xyz: tuple(xyz)
            arm_sentinel = object()
            sock = csr._create_socket_empty(
                scene=FakeScene(),
                arm_obj=arm_sentinel,
                name="SOCKET_oral_cavity",
                parent_bone="SKEL_Head",
                world_pos=(0.0, -0.10, 1.65),
                kind="corridor",
                proxy_part="head",
            )
            self.assertEqual(sock.parent_type, "BONE")
            self.assertEqual(sock.parent_bone, "SKEL_Head")
            self.assertEqual(sock.matrix_parent_inverse.kind, "IDENTITY")
            self.assertEqual(sock.matrix_parent_inverse.arg, 4)
            self.assertEqual(sock.matrix_world.kind, "TRANSLATION")
            self.assertEqual(sock.matrix_world.arg, (0.0, -0.10, 1.65))
        finally:
            csr.bpy, csr.Matrix, csr.Vector = orig_bpy, orig_mat, orig_vec


class TestPhaseFCreatorUx(unittest.TestCase):
    def _build_asymmetric_character_mesh(self) -> Tuple[List[Tuple[float, float, float]], Dict[str, Tuple[float, float, float]]]:
        """Generate a clean Z-up 1.76m asymmetric mesh (-Y front, +Y back, +X left)."""
        verts: List[Tuple[float, float, float]] = []

        def add_ellipsoid_ring(z_center: float, rx: float, y_ant: float, y_post: float, z_span: float) -> None:
            for dz in (-z_span, 0.0, z_span):
                for i in range(24):
                    ang = (2.0 * math.pi * i) / 24.0
                    c, s = math.cos(ang), math.sin(ang)
                    x = rx * c
                    y = (-y_ant * abs(s)) if s < 0.0 else (y_post * abs(s))
                    verts.append((x, y, z_center + dz))

        # Feet floor (z = 0.0) & crown (z = 1.76)
        for x in (-0.11, -0.09, 0.09, 0.11):
            for y in (-0.12, 0.0, 0.06):
                verts.append((x, y, 0.0))
        for i in range(12):
            ang = (2.0 * math.pi * i) / 12.0
            verts.append((0.08 * math.cos(ang), 0.09 * math.sin(ang), 1.76))

        # Asymmetric chest: 205mm anterior, 95mm posterior, 360mm width
        add_ellipsoid_ring(1.30, 0.18, 0.205, 0.095, 0.04)
        # Belly: 135mm anterior, 90mm posterior, 300mm width
        add_ellipsoid_ring(1.09, 0.15, 0.135, 0.090, 0.04)
        # Asymmetric pelvis: 110mm anterior, 175mm posterior, 380mm width
        add_ellipsoid_ring(0.92, 0.19, 0.110, 0.175, 0.04)

        # Outstretched arms (radius ~50mm)
        for side in (-1.0, 1.0):
            for x_off in (0.28, 0.42, 0.56):
                for i in range(12):
                    ang = (2.0 * math.pi * i) / 12.0
                    verts.append((side * x_off, 0.050 * math.cos(ang), 1.44 + 0.050 * math.sin(ang)))

        # Thighs around z=0.64 (radius ~90mm)
        for side in (-1.0, 1.0):
            for dz in (-0.03, 0.0, 0.03):
                for i in range(16):
                    ang = (2.0 * math.pi * i) / 16.0
                    verts.append((side * 0.11 + 0.090 * math.cos(ang), 0.090 * math.sin(ang), 0.64 + dz))

        bones = {
            "SKEL_ROOT": (0.0, 0.0, 0.0),
            "SKEL_Pelvis": (0.0, 0.0, 0.92),
            "SKEL_Spine1": (0.0, 0.0, 1.09),
            "SKEL_Spine3": (0.0, 0.0, 1.30),
            "SKEL_L_UpperArm": (0.20, 0.0, 1.44),
            "SKEL_R_UpperArm": (-0.20, 0.0, 1.44),
            "SKEL_L_Hand": (0.88, 0.0, 1.44),
            "SKEL_R_Hand": (-0.88, 0.0, 1.44),
            "SKEL_L_Thigh": (0.11, 0.0, 0.87),
            "SKEL_L_Calf": (0.11, 0.0, 0.43),
            "SKEL_L_Foot": (0.11, 0.0, 0.03),
        }
        return verts, bones

    def test_measure_mesh_body_profile_and_format_toml(self) -> None:
        verts, bones = self._build_asymmetric_character_mesh()
        extra_bones = list(bones.keys()) + [
            "JIG_Breast_L",
            "JIG_Breast_R",
            "Glute_L",
            "Glute_R",
            "Tail_01",
            "Tail_02",
            "Hair_Ponytail_01",
            "FACIAL_jaw",
        ]
        profile = be.measure_mesh_body_profile_pure(
            vertices=verts,
            bone_positions=bones,
            bone_names=extra_bones,
            body_id="acme.blender-athletic",
            name="Blender Athletic",
            default_refit_mode="compressed",
        )
        m = profile["metrics_mm"]
        self.assertGreater(m["chest_anterior_mm"], m["chest_posterior_mm"] + 60)
        self.assertGreater(m["pelvis_posterior_mm"], m["pelvis_anterior_mm"] + 30)
        self.assertGreater(m["shoulder_height_mm"], m["pelvis_height_mm"])
        self.assertEqual(profile["aux_bones"]["@role:aux.chest_l"], "JIG_Breast_L")
        self.assertEqual(profile["aux_bones"]["@role:aux.chest_r"], "JIG_Breast_R")
        self.assertEqual(profile["aux_bones"]["@role:aux.glute_l"], "Glute_L")
        self.assertEqual(profile["aux_bones"]["@role:aux.glute_r"], "Glute_R")
        self.assertEqual(profile["aux_bones"]["@role:aux.tail_chain"], ["Tail_01", "Tail_02"])
        self.assertEqual(profile["aux_bones"]["@role:aux.cloth_hair"], "Hair_Ponytail_01")
        # Canonical bones & FACIAL_* must never be misclassified as aux bones.
        all_aux_values = []
        for v in profile["aux_bones"].values():
            all_aux_values.extend(v if isinstance(v, list) else [v])
        self.assertNotIn("SKEL_Pelvis", all_aux_values)
        self.assertNotIn("FACIAL_jaw", all_aux_values)

        toml_text = be.format_body_profile_toml(profile)
        self.assertIn("schema_version = 1", toml_text)
        self.assertIn('default_mode = "compressed"', toml_text)

        # Verify strict TOML validity & Rust BodyProfileSpec top-level keys (`deny_unknown_fields`).
        import tomllib

        parsed = tomllib.loads(toml_text)
        allowed_top = {
            "schema_version",
            "body",
            "match",
            "metrics_mm",
            "weight_morph",
            "aux_bones",
            "sockets",
            "spring_bones",
            "sdf_overrides",
            "garment_refit",
        }
        self.assertTrue(set(parsed.keys()).issubset(allowed_top))
        self.assertEqual(parsed["schema_version"], 1)
        self.assertEqual(parsed["body"]["id"], "acme.blender-athletic")
        self.assertEqual(parsed["garment_refit"]["default_mode"], "compressed")

    def test_preflight_checks_pure_clean_and_error_hints(self) -> None:
        valid_bsdf = be._build_demo_bsdf_bytes()
        clean = be.run_preflight_checks_pure(
            {
                "unit_scale": 1.0,
                "fps": 30,
                "armatures": [
                    {
                        "name": "ActorA",
                        "role": "initiator",
                        "scale": (1.0, 1.0, 1.0),
                        "rotation_deg": (0.0, 0.0, 180.0),
                        "bones": list(be.RAGE9_BIPED_V1_BONE_IDS.keys()),
                        "foot_min_z": 0.02,
                    }
                ],
                "sockets": [
                    {
                        "name": "sleeve_entry",
                        "parent_bone": "SKEL_Pelvis",
                        "kind": "corridor",
                        "rotation_deg": (0.0, 0.0, 0.0),
                        "entry_radius_m": 0.035,
                        "min_depth_m": 0.0,
                        "max_depth_m": 0.18,
                        "sdf_path": "sdfs/demo.bsdf",
                    }
                ],
                "bsdf_files": {"sdfs/demo.bsdf": valid_bsdf},
            }
        )
        self.assertTrue(clean["ok"], f"expected clean preflight, got: {clean}")
        self.assertEqual(clean["error_count"], 0)
        self.assertEqual(clean["warning_count"], 0)

        broken = be.run_preflight_checks_pure(
            {
                "unit_scale": 0.01,
                "fps": 29,
                "armatures": [
                    {
                        "name": "BadRig",
                        "role": "initiator",
                        "scale": (-1.0, 1.0, 1.0),
                        "rotation_deg": (90.0, 0.0, 0.0),
                        "bones": ["SKEL_Pelvis"],
                        "foot_min_z": -0.12,
                    }
                ],
                "sockets": [
                    {
                        "name": "bad_corridor",
                        "parent_bone": "SKEL_DoesNotExist",
                        "kind": "corridor",
                        "rotation_deg": (0.0, 0.0, 0.0),
                        "entry_radius_m": -0.01,
                        "min_depth_m": 0.20,
                        "max_depth_m": 0.10,
                        "sdf_path": "sdfs/corrupt.bsdf",
                    }
                ],
                "bsdf_files": {"sdfs/corrupt.bsdf": b"NOT_A_BSDF"},
            }
        )
        self.assertFalse(broken["ok"])
        codes = {i["code"] for i in broken["issues"]}
        for expected_code in ("PF001", "PF002", "PF010", "PF012", "PF013", "PF016", "PF021", "PF023", "PF024", "PF031"):
            self.assertIn(expected_code, codes, f"missing {expected_code} in {codes}")
        for issue in broken["issues"]:
            self.assertTrue(issue["hint"], f"issue {issue['code']} must include an actionable hint")

    def test_quick_pack_from_bvh_loop_and_foot_contacts(self) -> None:
        # 6-frame in-place looping BVH where LeftLeg stays planted while RightLeg swings.
        loop_bvh = """HIERARCHY
ROOT Hips
{
    OFFSET 0.0 95.0 0.0
    CHANNELS 6 Xposition Yposition Zposition Zrotation Xrotation Yrotation
    JOINT Spine
    {
        OFFSET 0.0 12.0 0.0
        CHANNELS 3 Zrotation Xrotation Yrotation
        JOINT Spine1
        {
            OFFSET 0.0 11.0 0.0
            CHANNELS 3 Zrotation Xrotation Yrotation
            JOINT Spine2
            {
                OFFSET 0.0 11.0 0.0
                CHANNELS 3 Zrotation Xrotation Yrotation
                JOINT Head
                {
                    OFFSET 0.0 32.0 0.0
                    CHANNELS 3 Zrotation Xrotation Yrotation
                }
            }
        }
    }
    JOINT LeftUpLeg
    {
        OFFSET 10.0 0.0 0.0
        CHANNELS 3 Zrotation Xrotation Yrotation
        JOINT LeftLeg
        {
            OFFSET 0.0 -45.0 0.0
            CHANNELS 3 Zrotation Xrotation Yrotation
            JOINT LeftFoot
            {
                OFFSET 0.0 -45.0 0.0
                CHANNELS 3 Zrotation Xrotation Yrotation
            }
        }
    }
    JOINT RightUpLeg
    {
        OFFSET -10.0 0.0 0.0
        CHANNELS 3 Zrotation Xrotation Yrotation
        JOINT RightLeg
        {
            OFFSET 0.0 -45.0 0.0
            CHANNELS 3 Zrotation Xrotation Yrotation
            JOINT RightFoot
            {
                OFFSET 0.0 -45.0 0.0
                CHANNELS 3 Zrotation Xrotation Yrotation
            }
        }
    }
}
MOTION
Frames: 6
Frame Time: 0.0333333
0.0 95.0 0.0 0.0 0.0 0.0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0
0.0 95.5 0.0 0.0 0.0 0.0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 15 0  0 20 0  0 0 0
0.0 96.0 0.0 0.0 0.0 0.0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 30 0  0 40 0  0 0 0
0.0 96.0 0.0 0.0 0.0 0.0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 30 0  0 40 0  0 0 0
0.0 95.5 0.0 0.0 0.0 0.0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 15 0  0 20 0  0 0 0
0.0 95.0 0.0 0.0 0.0 0.0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0
"""
        with tempfile.TemporaryDirectory() as tmp:
            bvh_file = Path(tmp) / "idle_shift.bvh"
            bvh_file.write_text(loop_bvh, encoding="utf-8")
            out_dir = Path(tmp) / "quick_out"
            res = be.quick_pack_from_bvh_file(bvh_file, out_dir)
            self.assertTrue(res["looping"], f"in-place loop should auto-detect looping=True: {res}")
            self.assertGreater(res["left_lock_ratio"], res["right_lock_ratio"])
            self.assertGreaterEqual(res["foot_markers_added"], 1)
            self.assertTrue(res["manifest_path"].is_file())
            self.assertTrue(res["bclip_path"].is_file())
            self.assertTrue(res["bclip_info"]["looping"])
            manifest_text = res["manifest_path"].read_text(encoding="utf-8")
            self.assertIn("looping = true", manifest_text)
            self.assertIn("bclip_path =", manifest_text)

    def test_extract_from_blender_scene_single_pass_frame_evaluation(self) -> None:
        # Build a mock Blender scene with 2 armatures, a socket Empty, an IKPIN Empty,
        # and auto contact-anchor detection over 8 frames, and count every `frame_set` call.
        class CountingScene(dict):
            def __init__(self, objs: List[Any], start_f: int, end_f: int) -> None:
                super().__init__()
                self.name = "SinglePassScene"
                self.objects = objs
                self.timeline_markers: List[Any] = []
                self.frame_start = start_f
                self.frame_end = end_f
                self.frame_current = start_f
                self.render = type("R", (), {"fps": 30})()
                self.unit_settings = type("U", (), {"scale_length": 1.0})()
                self.frame_set_log: List[int] = []
                self["backlot_auto_contact_anchor"] = True

            def frame_set(self, frame: int) -> None:
                self.frame_current = frame
                self.frame_set_log.append(frame)
                for obj in self.objects:
                    if hasattr(obj, "pose") and obj.pose is not None:
                        for pb in obj.pose.bones:
                            pb._frame = frame

        def make_arm(name: str, role: str, y_pos: float) -> Any:
            root_m = MockMat4((0.0, 0.0, 0.0), (0.0, 0.0, 0.0, 1.0))
            sp3_m = MockMat4((0.0, 0.0, 1.3), (0.0, 0.0, 0.0, 1.0))
            db_root = MockDataBone("SKEL_ROOT", root_m)
            db_sp3 = MockDataBone("SKEL_Spine3", sp3_m)
            pb_root = MockPoseBone("SKEL_ROOT", db_root, lambda f: MockMat4((0.0, 0.01 * f, 0.0), (0.0, 0.0, 0.0, 1.0)))
            pb_sp3 = MockPoseBone("SKEL_Spine3", db_sp3, lambda _f: sp3_m, parent=pb_root)
            arm = MockArmature(name, MockMat4((0.0, y_pos, 0.0)), [db_root, db_sp3], [pb_root, pb_sp3])
            arm["backlot_role"] = role
            return arm

        class MockEmpty(dict):
            type = "EMPTY"

            def __init__(self, name: str, loc: Tuple[float, float, float]) -> None:
                super().__init__()
                self.name = name
                self.location = MockVec3(*loc)
                self.matrix_world = MockMat4(loc)
                self.parent = None
                self.parent_type = "OBJECT"
                self.parent_bone = ""
                self.animation_data = None

            def evaluated_get(self, _dg: Any) -> Any:
                return self

        arm_a = make_arm("ArmA", "initiator", 0.0)
        arm_b = make_arm("ArmB", "target", 0.15)
        sock = MockEmpty("SOCKET_chest_touch", (0.0, 0.12, 1.3))
        sock.parent = arm_b
        sock.parent_type = "BONE"
        sock.parent_bone = "SKEL_Spine3"
        pin = MockEmpty("IKPIN_initiator_right_hand_to_target_SKEL_Spine3", (0.0, 0.12, 1.3))
        pin["backlot_weight"] = 1.0

        scene = CountingScene([arm_a, arm_b, sock, pin], start_f=1, end_f=8)
        data = be.extract_from_blender_scene(scene)

        # Frames 1..=8 should each be evaluated ONCE inside the single pass, plus 1 restore to frame 1!
        self.assertEqual(scene.frame_set_log, [1, 2, 3, 4, 5, 6, 7, 8, 1])
        self.assertEqual(len(data.nodes), 1)
        self.assertEqual(len(data.sockets), 1)
        self.assertEqual(len(data.nodes[0].ik_pins), 1)
        self.assertIsNotNone(data.nodes[0].contact_anchor)
        self.assertIn("initiator", data.nodes[0].bclips)
        self.assertIn("initiator", data.nodes[0].root_motion)


def _quat_euclidean_error(
    a: Tuple[float, float, float, float], b: Tuple[float, float, float, float]
) -> float:
    an = be._quat_normalize(a)
    bn = be._quat_normalize(b)
    d_pos = math.sqrt(sum((an[i] - bn[i]) ** 2 for i in range(4)))
    d_neg = math.sqrt(sum((an[i] + bn[i]) ** 2 for i in range(4)))
    return min(d_pos, d_neg)


class TestSourceTposeNormalization(unittest.TestCase):
    # Canonical 18-bone biped topology (root -> pelvis -> spine -> head + arms + legs).
    BIPED_TREE: List[Tuple[str, Optional[str], Tuple[float, float, float]]] = [
        ("SKEL_ROOT", None, (0.0, 0.0, 0.0)),
        ("SKEL_Pelvis", "SKEL_ROOT", (0.0, 0.0, 0.95)),
        ("SKEL_Spine0", "SKEL_Pelvis", (0.0, 0.0, 0.14)),
        ("SKEL_Spine3", "SKEL_Spine0", (0.0, 0.0, 0.28)),
        ("SKEL_Head", "SKEL_Spine3", (0.0, 0.0, 0.28)),
        ("SKEL_L_Clavicle", "SKEL_Spine3", (0.06, 0.0, 0.08)),
        ("SKEL_L_UpperArm", "SKEL_L_Clavicle", (0.14, 0.0, 0.0)),
        ("SKEL_L_Forearm", "SKEL_L_UpperArm", (0.28, 0.0, 0.0)),
        ("SKEL_L_Hand", "SKEL_L_Forearm", (0.25, 0.0, 0.0)),
        ("SKEL_R_Clavicle", "SKEL_Spine3", (-0.06, 0.0, 0.08)),
        ("SKEL_R_UpperArm", "SKEL_R_Clavicle", (-0.14, 0.0, 0.0)),
        ("SKEL_R_Forearm", "SKEL_R_UpperArm", (-0.28, 0.0, 0.0)),
        ("SKEL_R_Hand", "SKEL_R_Forearm", (-0.25, 0.0, 0.0)),
        ("SKEL_L_Thigh", "SKEL_Pelvis", (0.10, 0.0, -0.05)),
        ("SKEL_L_Calf", "SKEL_L_Thigh", (0.0, 0.0, -0.43)),
        ("SKEL_L_Foot", "SKEL_L_Calf", (0.0, 0.0, -0.42)),
        ("SKEL_R_Thigh", "SKEL_Pelvis", (-0.10, 0.0, -0.05)),
        ("SKEL_R_Calf", "SKEL_R_Thigh", (0.0, 0.0, -0.43)),
        ("SKEL_R_Foot", "SKEL_R_Calf", (0.0, 0.0, -0.42)),
    ]

    def _build_apose_rest_rotations(self) -> Dict[str, Tuple[float, float, float, float]]:
        """40°-down arms, 25°-bent elbows, 5°-splayed thighs, 12°-bent knees in canonical `z_up_rh`."""
        l_ua = be._axis_angle_quat("Y", 40.0)
        l_fa = be._quat_normalize(be._quat_mul(l_ua, be._axis_angle_quat("Z", -25.0)))
        r_ua = be._axis_angle_quat("Y", -40.0)
        r_fa = be._quat_normalize(be._quat_mul(r_ua, be._axis_angle_quat("Z", 25.0)))
        l_th = be._axis_angle_quat("Y", -5.0)
        l_cf = be._quat_normalize(be._quat_mul(l_th, be._axis_angle_quat("X", 12.0)))
        r_th = be._axis_angle_quat("Y", 5.0)
        r_cf = be._quat_normalize(be._quat_mul(r_th, be._axis_angle_quat("X", 12.0)))
        return {
            "SKEL_L_UpperArm": l_ua,
            "SKEL_L_Forearm": l_fa,
            "SKEL_L_Hand": l_fa,
            "SKEL_R_UpperArm": r_ua,
            "SKEL_R_Forearm": r_fa,
            "SKEL_R_Hand": r_fa,
            "SKEL_L_Thigh": l_th,
            "SKEL_L_Calf": l_cf,
            "SKEL_L_Foot": (0.0, 0.0, 0.0, 1.0),
            "SKEL_R_Thigh": r_th,
            "SKEL_R_Calf": r_cf,
            "SKEL_R_Foot": (0.0, 0.0, 0.0, 1.0),
        }

    def _build_mock_biped_armature(
        self,
        name: str,
        rest_from_tpose: Dict[str, Tuple[float, float, float, float]],
        world_pose_by_frame: Dict[int, Dict[str, Tuple[float, float, float, float]]],
        pelvis_trans_by_frame: Optional[Dict[int, Tuple[float, float, float]]] = None,
        arm_rot_q: Tuple[float, float, float, float] = (0.0, 0.0, 0.0, 1.0),
        arm_scale: Tuple[float, float, float] = (1.0, 1.0, 1.0),
        rest_upright_offset_q: Tuple[float, float, float, float] = (0.0, 0.0, 0.0, 1.0),
        bone_rolls: Optional[Dict[str, Tuple[float, float, float, float]]] = None,
        name_map: Optional[Dict[str, str]] = None,
        rig_scale: float = 1.0,
    ) -> MockArmature:
        """Build a full mock Blender armature with exact rest/pose FK in armature-local space."""
        ident = (0.0, 0.0, 0.0, 1.0)
        rolls = bone_rolls or {}
        aliases = name_map or {}
        pelvis_trans = pelvis_trans_by_frame or {}

        _qt, q_basis, (sx, sy, sz) = be.extract_armature_basis_transform(arm_rot_q, arm_scale)
        q_eff = be._quat_normalize(be._quat_mul(rest_upright_offset_q, q_basis))
        q_eff_inv = be._quat_conj(q_eff)

        # Compute rest head positions & rest orientations in canonical upright space.
        rest_pos_canon: Dict[str, Tuple[float, float, float]] = {}
        rest_rot_canon: Dict[str, Tuple[float, float, float, float]] = {}
        for cname, par_cname, raw_seg in self.BIPED_TREE:
            seg_tpose = (raw_seg[0] * rig_scale, raw_seg[1] * rig_scale, raw_seg[2] * rig_scale)
            r_rest = rest_from_tpose.get(cname, ident)
            roll = rolls.get(cname, ident)
            rest_rot_canon[cname] = be._quat_normalize(be._quat_mul(r_rest, roll))
            if par_cname is None:
                rest_pos_canon[cname] = seg_tpose
            else:
                par_r = rest_from_tpose.get(par_cname, ident)
                seg_rot = be._quat_rotate_vec(par_r, seg_tpose)
                pp = rest_pos_canon[par_cname]
                rest_pos_canon[cname] = (pp[0] + seg_rot[0], pp[1] + seg_rot[1], pp[2] + seg_rot[2])

        def to_arm_pos(p_c: Tuple[float, float, float]) -> Tuple[float, float, float]:
            v = be._quat_rotate_vec(q_eff_inv, p_c)
            return (v[0] / sx, v[1] / sy, v[2] / sz)

        def to_arm_rot(q_c: Tuple[float, float, float, float]) -> Tuple[float, float, float, float]:
            return be._quat_normalize(be._quat_mul(q_eff_inv, q_c))

        data_bones: List[MockDataBone] = []
        db_by_canon: Dict[str, MockDataBone] = {}
        for cname, _par_cname, _seg in self.BIPED_TREE:
            raw_name = aliases.get(cname, cname)
            db = MockDataBone(
                raw_name,
                MockMat4(to_arm_pos(rest_pos_canon[cname]), to_arm_rot(rest_rot_canon[cname])),
            )
            data_bones.append(db)
            db_by_canon[cname] = db

        # Precompute exact animated pose matrices per frame via FK from canonical world rotations.
        pose_mats_by_frame: Dict[int, Dict[str, MockMat4]] = {}
        for frame, frame_world_rots in world_pose_by_frame.items():
            pos_c: Dict[str, Tuple[float, float, float]] = {}
            mats_f: Dict[str, MockMat4] = {}
            pt_delta = pelvis_trans.get(frame, (0.0, 0.0, 0.0))
            for cname, par_cname, raw_seg in self.BIPED_TREE:
                seg_tpose = (raw_seg[0] * rig_scale, raw_seg[1] * rig_scale, raw_seg[2] * rig_scale)
                w_rot = frame_world_rots.get(cname, ident)
                roll = rolls.get(cname, ident)
                q_pose_c = be._quat_normalize(be._quat_mul(w_rot, roll))
                if par_cname is None:
                    p_cur = seg_tpose
                else:
                    par_w = frame_world_rots.get(par_cname, ident)
                    seg_posed = be._quat_rotate_vec(par_w, seg_tpose)
                    pp = pos_c[par_cname]
                    p_cur = (pp[0] + seg_posed[0], pp[1] + seg_posed[1], pp[2] + seg_posed[2])
                    if cname == "SKEL_Pelvis":
                        p_cur = (p_cur[0] + pt_delta[0], p_cur[1] + pt_delta[1], p_cur[2] + pt_delta[2])
                pos_c[cname] = p_cur
                mats_f[cname] = MockMat4(to_arm_pos(p_cur), to_arm_rot(q_pose_c))
            pose_mats_by_frame[frame] = mats_f

        pose_bones: List[MockPoseBone] = []
        pb_by_canon: Dict[str, MockPoseBone] = {}
        for cname, par_cname, _seg in self.BIPED_TREE:
            raw_name = aliases.get(cname, cname)
            parent_pb = pb_by_canon[par_cname] if par_cname is not None else None
            pb = MockPoseBone(
                raw_name,
                db_by_canon[cname],
                lambda f, c=cname: pose_mats_by_frame[f][c],
                parent=parent_pb,
            )
            pose_bones.append(pb)
            pb_by_canon[cname] = pb

        return MockArmature(
            name=name,
            matrix_world=MockMat4((0.0, 0.0, 0.0), arm_rot_q, arm_scale),
            data_bones=data_bones,
            pose_bones=pose_bones,
        )

    def test_zero_deg_tpose_rig_returns_exact_identity_corrections(self) -> None:
        positions: Dict[str, Tuple[float, float, float]] = {}
        parent_map: Dict[str, Optional[str]] = {}
        for cname, par_cname, seg in self.BIPED_TREE:
            parent_map[cname] = par_cname
            if par_cname is None:
                positions[cname] = seg
            else:
                pp = positions[par_cname]
                positions[cname] = (pp[0] + seg[0], pp[1] + seg[1], pp[2] + seg[2])

        # Explicit parent_map
        corr = be.compute_source_tpose_rest_corrections(positions, parent_map=parent_map)
        self.assertEqual(set(corr.keys()), set(positions.keys()))
        for bname, q in corr.items():
            self.assertEqual(q, (0.0, 0.0, 0.0, 1.0), f"T-pose bone '{bname}' must have exact identity R_tpose")

        # Inferred canonical parent_map=None
        corr_auto = be.compute_source_tpose_rest_corrections(positions)
        for bname, q in corr_auto.items():
            self.assertEqual(q, (0.0, 0.0, 0.0, 1.0), f"T-pose auto-parent '{bname}' must have exact identity")

        # Mixamo aliased T-pose bone names also return exact identity.
        mixamo_positions = {
            "mixamorig:Hips": positions["SKEL_Pelvis"],
            "mixamorig:LeftArm": positions["SKEL_L_UpperArm"],
            "mixamorig:LeftForeArm": positions["SKEL_L_Forearm"],
            "mixamorig:LeftHand": positions["SKEL_L_Hand"],
            "mixamorig:RightArm": positions["SKEL_R_UpperArm"],
            "mixamorig:RightForeArm": positions["SKEL_R_Forearm"],
            "mixamorig:RightHand": positions["SKEL_R_Hand"],
            "mixamorig:LeftUpLeg": positions["SKEL_L_Thigh"],
            "mixamorig:LeftLeg": positions["SKEL_L_Calf"],
            "mixamorig:LeftFoot": positions["SKEL_L_Foot"],
            "mixamorig:RightUpLeg": positions["SKEL_R_Thigh"],
            "mixamorig:RightLeg": positions["SKEL_R_Calf"],
            "mixamorig:RightFoot": positions["SKEL_R_Foot"],
        }
        corr_mix = be.compute_source_tpose_rest_corrections(mixamo_positions)
        for bname, q in corr_mix.items():
            self.assertEqual(q, (0.0, 0.0, 0.0, 1.0), f"Mixamo T-pose '{bname}' must have exact identity")

    def test_apose_40deg_and_bent_elbow_25deg_rest_and_tpose_deltas(self) -> None:
        ident = (0.0, 0.0, 0.0, 1.0)
        apose_rest = self._build_apose_rest_rotations()

        # Frame 1: standing in its OWN A-pose rest pose (world pose == rest pose).
        # Frame 2: posed into exact Canonical Horizontal T-Pose (world pose == IDENTITY everywhere).
        world_frames = {
            1: dict(apose_rest),
            2: {cname: ident for cname, _, _ in self.BIPED_TREE},
        }
        # Give limbs arbitrary Edit Mode rolls to prove complete roll invariance.
        rolls = {
            "SKEL_L_UpperArm": be._axis_angle_quat("X", 33.0),
            "SKEL_L_Forearm": be._axis_angle_quat("X", -19.0),
            "SKEL_R_UpperArm": be._axis_angle_quat("X", -47.0),
            "SKEL_R_Forearm": be._axis_angle_quat("X", 28.0),
            "SKEL_L_Thigh": be._axis_angle_quat("Z", 15.0),
            "SKEL_R_Thigh": be._axis_angle_quat("Z", -22.0),
        }

        arm = self._build_mock_biped_armature(
            name="APoseRig",
            rest_from_tpose=apose_rest,
            world_pose_by_frame=world_frames,
            bone_rolls=rolls,
        )
        scene = MockScene([arm])
        node = be.NodeData(id="apose_check", start_frame=1, end_frame=2, duration_sec=1.0 / 30.0)

        # Verify BOTH `.bclip` samplers produce exact canonical T-pose-normalized deltas.
        clip_direct = be._extract_bclips_for_node(scene, {"initiator": arm}, node, fps=30)["initiator"]
        _rm, clips_single, _cs, _pr, _sr = be._extract_node_frame_data_single_pass(
            scene, {"initiator": arm}, node, fps=30
        )
        clip_single = clips_single["initiator"]

        expected_rest_local = {
            "SKEL_Pelvis": ident,
            "SKEL_Spine3": ident,
            "SKEL_L_Clavicle": ident,
            "SKEL_L_UpperArm": be._axis_angle_quat("Y", 40.0),   # 40° down from +X toward -Z
            "SKEL_L_Forearm": be._axis_angle_quat("Z", -25.0),   # 25° forward elbow bend
            "SKEL_L_Hand": ident,                                # rides rigidly with forearm
            "SKEL_R_Clavicle": ident,
            "SKEL_R_UpperArm": be._axis_angle_quat("Y", -40.0),  # 40° down from -X toward -Z
            "SKEL_R_Forearm": be._axis_angle_quat("Z", 25.0),    # 25° forward elbow bend
            "SKEL_R_Hand": ident,
            "SKEL_L_Thigh": be._axis_angle_quat("Y", -5.0),      # 5° outward splay
            "SKEL_L_Calf": be._axis_angle_quat("X", 12.0),       # 12° backward knee bend
            "SKEL_L_Foot": be._quat_conj(apose_rest["SKEL_L_Calf"]),  # flat on floor despite calf slant
            "SKEL_R_Thigh": be._axis_angle_quat("Y", 5.0),       # 5° outward splay
            "SKEL_R_Calf": be._axis_angle_quat("X", 12.0),       # 12° backward knee bend
            "SKEL_R_Foot": be._quat_conj(apose_rest["SKEL_R_Calf"]),  # flat on floor despite calf slant
        }

        for label, clip in (("direct", clip_direct), ("single_pass", clip_single)):
            tracks = {t.bone_id: t for t in clip.tracks}
            for cname, exp_f1 in expected_rest_local.items():
                bid = be.RAGE9_BIPED_V1_BONE_IDS[cname]
                q_f1 = tracks[bid].rotations[0]
                q_f2 = tracks[bid].rotations[1]
                self.assertLess(
                    _quat_angle_between_deg(q_f1, exp_f1),
                    1e-4,
                    f"[{label}] Frame 1 (A-pose rest) {cname}: got {q_f1}, expected {exp_f1}",
                )
                self.assertLess(
                    _quat_angle_between_deg(q_f2, ident),
                    1e-4,
                    f"[{label}] Frame 2 (Horizontal T-pose) {cname} must be IDENTITY, got {q_f2}",
                )
                self.assertLess(_quat_euclidean_error(q_f2, ident), 1e-6)

            # Telescoping FK check on Frame 1: replaying on a canonical T-pose skeleton reproduces
            # the exact 40°-down upper arm & 40°-down + 25°-bent forearm directions!
            q_lua = tracks[be.RAGE9_BIPED_V1_BONE_IDS["SKEL_L_UpperArm"]].rotations[0]
            q_lfa = tracks[be.RAGE9_BIPED_V1_BONE_IDS["SKEL_L_Forearm"]].rotations[0]
            ua_dir = be._quat_rotate_vec(q_lua, (1.0, 0.0, 0.0))
            self.assertAlmostEqual(ua_dir[0], math.cos(math.radians(40.0)), places=5)
            self.assertAlmostEqual(ua_dir[1], 0.0, places=5)
            self.assertAlmostEqual(ua_dir[2], -math.sin(math.radians(40.0)), places=5)

            fa_world_q = be._quat_mul(q_lua, q_lfa)
            fa_dir = be._quat_rotate_vec(fa_world_q, (1.0, 0.0, 0.0))
            exp_fa_dir = be._quat_rotate_vec(apose_rest["SKEL_L_Forearm"], (1.0, 0.0, 0.0))
            for axis in range(3):
                self.assertAlmostEqual(fa_dir[axis], exp_fa_dir[axis], places=5)

    def test_apose_and_tpose_rigs_performing_identical_floss_pose_export_identical_bclip_deltas(self) -> None:
        ident = (0.0, 0.0, 0.0, 1.0)

        # Build a 4-frame canonical world-space Floss arm & leg animation.
        floss_frames: Dict[int, Dict[str, Tuple[float, float, float, float]]] = {}
        pelvis_trans: Dict[int, Tuple[float, float, float]] = {}
        for idx, (whip, fb_l, fb_r, bounce) in enumerate(
            [
                (1.0, 1.0, 0.0, 0.0),
                (0.0, 0.0, 1.0, 1.0),
                (-1.0, -1.0, 0.0, 0.0),
                (0.0, 0.0, -1.0, 1.0),
            ],
            start=1,
        ):
            pelvis_trans[idx] = (-0.14 * whip, 0.0, -0.04 - 0.02 * bounce)
            pelv_q = be._quat_normalize(
                be._quat_mul(be._axis_angle_quat("Z", 11.0 * whip), be._axis_angle_quat("Y", -9.0 * whip))
            )
            spine0_q = be._quat_normalize(
                be._quat_mul(pelv_q, be._axis_angle_quat("Y", 5.0 * whip))
            )
            spine3_q = be._quat_normalize(
                be._quat_mul(be._axis_angle_quat("X", 2.0 * bounce), be._axis_angle_quat("Z", -2.0 * whip))
            )
            head_q = be._axis_angle_quat("X", 3.5 * bounce)
            l_clav_q = be._quat_normalize(
                be._quat_mul(spine3_q, be._axis_angle_quat("Y", -3.5 * whip))
            )
            l_ua_q = be._quat_normalize(
                be._quat_mul(be._axis_angle_quat("X", 36.0 * fb_l), be._axis_angle_quat("Y", 72.0 + 34.0 * whip))
            )
            l_fa_q = be._quat_normalize(be._quat_mul(l_ua_q, be._axis_angle_quat("Z", -12.0)))
            l_hand_q = be._quat_normalize(be._quat_mul(l_fa_q, be._axis_angle_quat("X", 8.0 * fb_l)))

            r_clav_q = be._quat_normalize(
                be._quat_mul(spine3_q, be._axis_angle_quat("Y", -3.5 * whip))
            )
            r_ua_q = be._quat_normalize(
                be._quat_mul(be._axis_angle_quat("X", 36.0 * fb_r), be._axis_angle_quat("Y", -72.0 + 34.0 * whip))
            )
            r_fa_q = be._quat_normalize(be._quat_mul(r_ua_q, be._axis_angle_quat("Z", 12.0)))
            r_hand_q = be._quat_normalize(be._quat_mul(r_fa_q, be._axis_angle_quat("X", -8.0 * fb_r)))

            knee = 18.0 + 7.0 * bounce
            l_th_q = be._quat_normalize(
                be._quat_mul(
                    be._axis_angle_quat("Y", 9.5 - 9.2 * whip),
                    be._quat_mul(be._axis_angle_quat("Z", 7.0), be._axis_angle_quat("X", -0.55 * knee)),
                )
            )
            l_cf_q = be._quat_normalize(be._quat_mul(l_th_q, be._axis_angle_quat("X", knee)))
            l_ft_q = be._axis_angle_quat("Z", 7.0)

            r_th_q = be._quat_normalize(
                be._quat_mul(
                    be._axis_angle_quat("Y", -9.5 - 9.2 * whip),
                    be._quat_mul(be._axis_angle_quat("Z", -7.0), be._axis_angle_quat("X", -0.55 * knee)),
                )
            )
            r_cf_q = be._quat_normalize(be._quat_mul(r_th_q, be._axis_angle_quat("X", knee)))
            r_ft_q = be._axis_angle_quat("Z", -7.0)

            floss_frames[idx] = {
                "SKEL_ROOT": ident,
                "SKEL_Pelvis": pelv_q,
                "SKEL_Spine0": spine0_q,
                "SKEL_Spine3": spine3_q,
                "SKEL_Head": head_q,
                "SKEL_L_Clavicle": l_clav_q,
                "SKEL_L_UpperArm": l_ua_q,
                "SKEL_L_Forearm": l_fa_q,
                "SKEL_L_Hand": l_hand_q,
                "SKEL_R_Clavicle": r_clav_q,
                "SKEL_R_UpperArm": r_ua_q,
                "SKEL_R_Forearm": r_fa_q,
                "SKEL_R_Hand": r_hand_q,
                "SKEL_L_Thigh": l_th_q,
                "SKEL_L_Calf": l_cf_q,
                "SKEL_L_Foot": l_ft_q,
                "SKEL_R_Thigh": r_th_q,
                "SKEL_R_Calf": r_cf_q,
                "SKEL_R_Foot": r_ft_q,
            }

        # Rig 1: Mixamo-style 0° T-pose rig (Y-up cm armature with rot_x=+90°, scale=0.01).
        rig_tpose = self._build_mock_biped_armature(
            name="MixamoTPose",
            rest_from_tpose={},
            world_pose_by_frame=floss_frames,
            pelvis_trans_by_frame=pelvis_trans,
            arm_rot_q=be._axis_angle_quat("X", 90.0),
            arm_scale=(0.01, 0.01, 0.01),
            bone_rolls={
                "SKEL_L_UpperArm": be._axis_angle_quat("Z", 18.0),
                "SKEL_R_Thigh": be._axis_angle_quat("Y", -27.0),
            },
        )

        # Rig 2: Unreal/RDR2-style 40°-down A-pose + 25°-bent elbow + 5°-splayed leg rig
        #        with Unreal bone aliases and reversed +Y-forward rest facing (`RotZ(180°)`).
        unreal_aliases = {
            "SKEL_ROOT": "root",
            "SKEL_Pelvis": "pelvis",
            "SKEL_Spine0": "spine",
            "SKEL_Spine3": "spine3",
            "SKEL_Head": "head",
            "SKEL_L_Clavicle": "clavicle_l",
            "SKEL_L_UpperArm": "upperarm_l",
            "SKEL_L_Forearm": "lowerarm_l",
            "SKEL_L_Hand": "hand_l",
            "SKEL_R_Clavicle": "clavicle_r",
            "SKEL_R_UpperArm": "upperarm_r",
            "SKEL_R_Forearm": "lowerarm_r",
            "SKEL_R_Hand": "hand_r",
            "SKEL_L_Thigh": "thigh_l",
            "SKEL_L_Calf": "calf_l",
            "SKEL_L_Foot": "foot_l",
            "SKEL_R_Thigh": "thigh_r",
            "SKEL_R_Calf": "calf_r",
            "SKEL_R_Foot": "foot_r",
        }
        rig_apose = self._build_mock_biped_armature(
            name="UnrealAPose",
            rest_from_tpose=self._build_apose_rest_rotations(),
            world_pose_by_frame=floss_frames,
            pelvis_trans_by_frame=pelvis_trans,
            rest_upright_offset_q=be._axis_angle_quat("Z", 180.0),
            bone_rolls={
                "SKEL_L_UpperArm": be._axis_angle_quat("X", -41.0),
                "SKEL_L_Forearm": be._axis_angle_quat("X", 29.0),
                "SKEL_R_UpperArm": be._axis_angle_quat("X", 53.0),
                "SKEL_L_Thigh": be._axis_angle_quat("Z", -31.0),
                "SKEL_R_Calf": be._axis_angle_quat("Z", 17.0),
            },
            name_map=unreal_aliases,
        )

        # Rig 3: Sketchfab 3ds Max Biped lying Y-up rest rig (`RotX(+90°)` to upright)
        #        with 5°-splayed legs, 6°-bent elbows, and Sketchfab `_0x` bone suffixes.
        sketchfab_aliases = {
            "SKEL_ROOT": "_rootJoint",
            "SKEL_Pelvis": "bip Pelvis_02",
            "SKEL_Spine0": "bip Spine_03",
            "SKEL_Spine3": "bip Spine1_04",
            "SKEL_Head": "bip Head_06",
            "SKEL_L_Clavicle": "bip L Clavicle_07",
            "SKEL_L_UpperArm": "bip L UpperArm_08",
            "SKEL_L_Forearm": "bip L Forearm_09",
            "SKEL_L_Hand": "bip L Hand_010",
            "SKEL_R_Clavicle": "bip R Clavicle_015",
            "SKEL_R_UpperArm": "bip R UpperArm_016",
            "SKEL_R_Forearm": "bip R Forearm_017",
            "SKEL_R_Hand": "bip R Hand_018",
            "SKEL_L_Thigh": "bip L Thigh_023",
            "SKEL_L_Calf": "bip L Calf_024",
            "SKEL_L_Foot": "bip L Foot_025",
            "SKEL_R_Thigh": "bip R Thigh_027",
            "SKEL_R_Calf": "bip R Calf_028",
            "SKEL_R_Foot": "bip R Foot_029",
        }
        sketchfab_rest = {
            "SKEL_L_Forearm": be._axis_angle_quat("Z", -6.0),
            "SKEL_L_Hand": be._axis_angle_quat("Z", -6.0),
            "SKEL_R_Forearm": be._axis_angle_quat("Z", 6.0),
            "SKEL_R_Hand": be._axis_angle_quat("Z", 6.0),
            "SKEL_L_Thigh": be._axis_angle_quat("Y", -5.0),
            "SKEL_L_Calf": be._quat_normalize(
                be._quat_mul(be._axis_angle_quat("Y", -5.0), be._axis_angle_quat("X", 8.0))
            ),
            "SKEL_L_Foot": ident,
            "SKEL_R_Thigh": be._axis_angle_quat("Y", 5.0),
            "SKEL_R_Calf": be._quat_normalize(
                be._quat_mul(be._axis_angle_quat("Y", 5.0), be._axis_angle_quat("X", 8.0))
            ),
            "SKEL_R_Foot": ident,
        }
        rig_sketchfab = self._build_mock_biped_armature(
            name="SketchfabBiped",
            rest_from_tpose=sketchfab_rest,
            world_pose_by_frame=floss_frames,
            pelvis_trans_by_frame=pelvis_trans,
            rest_upright_offset_q=be._axis_angle_quat("X", 90.0),
            name_map=sketchfab_aliases,
        )

        scene = MockScene([rig_tpose, rig_apose, rig_sketchfab])
        node = be.NodeData(id="floss_parity", start_frame=1, end_frame=4, duration_sec=4.0 / 60.0)
        arm_roles = {"tpose": rig_tpose, "apose": rig_apose, "sketchfab": rig_sketchfab}
        clips_direct = be._extract_bclips_for_node(scene, arm_roles, node, fps=60)
        _rm, clips_single, _cs, _pr, _sr = be._extract_node_frame_data_single_pass(
            scene, arm_roles, node, fps=60
        )

        for sampler_name, clips in (("direct", clips_direct), ("single_pass", clips_single)):
            t_tracks = {t.bone_id: t for t in clips["tpose"].tracks}
            for compare_role in ("apose", "sketchfab"):
                a_tracks = {t.bone_id: t for t in clips[compare_role].tracks}
                self.assertEqual(set(t_tracks.keys()), set(a_tracks.keys()))

                for bid in t_tracks:
                    t_rots = t_tracks[bid].rotations
                    a_rots = a_tracks[bid].rotations
                    self.assertEqual(len(t_rots), 4)
                    self.assertEqual(len(a_rots), 4)
                    for f_idx in range(4):
                        q_err = _quat_euclidean_error(t_rots[f_idx], a_rots[f_idx])
                        ang_err = _quat_angle_between_deg(t_rots[f_idx], a_rots[f_idx])
                        self.assertLess(
                            q_err,
                            1e-4,
                            f"[{sampler_name}:{compare_role}] bone_id={bid} frame={f_idx}: quat error {q_err:.2e} >= 1e-4 "
                            f"(tpose={t_rots[f_idx]}, {compare_role}={a_rots[f_idx]})",
                        )
                        self.assertLess(ang_err, 1e-2)

                # Verify pelvis translation tracks also match cleanly across rigs.
                pelv_id = be.RAGE9_BIPED_V1_BONE_IDS["SKEL_Pelvis"]
                for f_idx in range(4):
                    for axis in range(3):
                        self.assertAlmostEqual(
                            t_tracks[pelv_id].translations[f_idx][axis],
                            a_tracks[pelv_id].translations[f_idx][axis],
                            places=5,
                        )

                # Binary `.bclip` round-trip check.
                info_a = be.verify_bclip_bytes(be.serialize_bclip(clips[compare_role]))
                self.assertEqual(info_a["frame_count"], 4)
                self.assertEqual(info_a["bone_count"], len(self.BIPED_TREE))

    def test_graceful_fallbacks_missing_limbs_non_biped_degenerate_and_extreme_angles(self) -> None:
        ident = (0.0, 0.0, 0.0, 1.0)

        # 1) Empty skeleton returns empty dict.
        self.assertEqual(be.compute_source_tpose_rest_corrections({}), {})

        # 2) Non-biped / custom rig returns exact identity for every bone.
        custom_pos = {
            "QuadRoot": (0.0, 0.0, 0.8),
            "Spine_Quad_01": (0.0, -0.3, 0.85),
            "Tail_01": (0.0, 0.3, 0.75),
            "Tail_02": (0.0, 0.6, 0.50),
            "Jaw": (0.0, -0.7, 0.90),
        }
        custom_par = {
            "QuadRoot": None,
            "Spine_Quad_01": "QuadRoot",
            "Tail_01": "QuadRoot",
            "Tail_02": "Tail_01",
            "Jaw": "Spine_Quad_01",
        }
        custom_corr = be.compute_source_tpose_rest_corrections(custom_pos, parent_map=custom_par)
        for bname, q in custom_corr.items():
            self.assertEqual(q, ident, f"Non-biped bone '{bname}' must return identity")

        # 3) Missing limb child (SKEL_L_UpperArm present, SKEL_L_Forearm missing) -> identity.
        missing_corr = be.compute_source_tpose_rest_corrections(
            {
                "SKEL_Pelvis": (0.0, 0.0, 0.95),
                "SKEL_L_UpperArm": (0.20, 0.0, 1.44),
                "SKEL_L_Hand": (0.60, 0.0, 1.10),
            }
        )
        for q in missing_corr.values():
            self.assertEqual(q, ident)

        # 4) Degenerate zero-length and <= 2% Z-span limb segments -> identity.
        degen_corr = be.compute_source_tpose_rest_corrections(
            {
                "SKEL_ROOT": (0.0, 0.0, 0.0),
                "SKEL_Head": (0.0, 0.0, 1.70),        # z_span = 1.70m -> eff_min_len = 0.034m
                "SKEL_L_UpperArm": (0.20, 0.0, 1.44),
                "SKEL_L_Forearm": (0.20, 0.0, 1.44),  # zero length
                "SKEL_L_Hand": (0.22, 0.0, 1.42),     # ~0.028m <= 0.034m
                "SKEL_R_UpperArm": (-0.20, 0.0, 1.44),
                "SKEL_R_Forearm": (float("nan"), 0.0, 1.20),  # non-finite
            }
        )
        for bname, q in degen_corr.items():
            self.assertEqual(q, ident, f"Degenerate bone '{bname}' must fall back to identity")

        # 5) Extreme > 85° rest limb angle (90° straight down along -Z) is guarded & skipped.
        extreme_corr = be.compute_source_tpose_rest_corrections(
            {
                "SKEL_L_UpperArm": (0.20, 0.0, 1.44),
                "SKEL_L_Forearm": (0.20, 0.0, 1.16),  # 90° down from (+1,0,0) > 85° guard
                "SKEL_L_Hand": (0.20, 0.0, 0.91),
            }
        )
        for bname, q in extreme_corr.items():
            self.assertEqual(q, ident, f"Extreme >85° limb '{bname}' must be guarded to identity")

        # 6) Intermediate non-canonical twist bone inherits upperarm R_tpose cleanly.
        l_ua_dir = be._quat_rotate_vec(be._axis_angle_quat("Y", 40.0), (0.28, 0.0, 0.0))
        l_fa_dir = be._quat_rotate_vec(
            be._quat_mul(be._axis_angle_quat("Y", 40.0), be._axis_angle_quat("Z", -25.0)),
            (0.25, 0.0, 0.0),
        )
        p_ua = (0.20, 0.0, 1.44)
        p_tw = (p_ua[0] + 0.5 * l_ua_dir[0], p_ua[1] + 0.5 * l_ua_dir[1], p_ua[2] + 0.5 * l_ua_dir[2])
        p_fa = (p_ua[0] + l_ua_dir[0], p_ua[1] + l_ua_dir[1], p_ua[2] + l_ua_dir[2])
        p_hd = (p_fa[0] + l_fa_dir[0], p_fa[1] + l_fa_dir[1], p_fa[2] + l_fa_dir[2])
        twist_corr = be.compute_source_tpose_rest_corrections(
            rest_positions_upright={
                "clavicle_l": (0.06, 0.0, 1.44),
                "upperarm_l": p_ua,
                "upperarm_twist_01_l": p_tw,
                "lowerarm_l": p_fa,
                "hand_l": p_hd,
            },
            parent_map={
                "clavicle_l": None,
                "upperarm_l": "clavicle_l",
                "upperarm_twist_01_l": "upperarm_l",
                "lowerarm_l": "upperarm_twist_01_l",
                "hand_l": "lowerarm_l",
            },
        )
        self.assertEqual(twist_corr["clavicle_l"], ident)
        self.assertLess(_quat_angle_between_deg(twist_corr["upperarm_l"], be._axis_angle_quat("Y", -40.0)), 1e-4)
        self.assertEqual(twist_corr["upperarm_twist_01_l"], twist_corr["upperarm_l"])
        exp_fa_r = be._quat_normalize(
            be._quat_mul(be._axis_angle_quat("Z", 25.0), be._axis_angle_quat("Y", -40.0))
        )
        self.assertLess(_quat_angle_between_deg(twist_corr["lowerarm_l"], exp_fa_r), 1e-4)
        self.assertEqual(twist_corr["hand_l"], twist_corr["lowerarm_l"])

    def test_tiny_025m_biped_rig_normalizes_40deg_apose_height_proportionally(self) -> None:
        ident = (0.0, 0.0, 0.0, 1.0)
        apose_rest = self._build_apose_rest_rotations()

        # Scale the 1.65 m canonical biped tree down to 0.25 m tall (~0.038 m forearms & ~0.042 m upper arms),
        # which the old hardcoded 0.05 m degeneracy floor silently skipped!
        tiny_scale = 0.25 / 1.65
        positions: Dict[str, Tuple[float, float, float]] = {}
        parent_map: Dict[str, Optional[str]] = {}
        for cname, par_cname, seg_tpose in self.BIPED_TREE:
            parent_map[cname] = par_cname
            scaled_seg = (seg_tpose[0] * tiny_scale, seg_tpose[1] * tiny_scale, seg_tpose[2] * tiny_scale)
            if par_cname is None:
                positions[cname] = scaled_seg
            else:
                par_r = apose_rest.get(par_cname, ident)
                seg_rot = be._quat_rotate_vec(par_r, scaled_seg)
                pp = positions[par_cname]
                positions[cname] = (pp[0] + seg_rot[0], pp[1] + seg_rot[1], pp[2] + seg_rot[2])

        # Verify total height is ~0.25 m and forearm length is ~0.038 m (< 0.05 m).
        zs = [p[2] for p in positions.values()]
        self.assertAlmostEqual(max(zs) - min(zs), 0.25, places=3)
        forearm_len = be._vec3_len(be._vec3_sub(positions["SKEL_L_Hand"], positions["SKEL_L_Forearm"]))
        self.assertLess(forearm_len, 0.05)
        self.assertGreater(forearm_len, 0.03)

        # Default height-proportional guard (`min_bone_length=None` -> 2% of 0.25 m = 5 mm) cleanly detects & fixes 40° A-pose!
        corr = be.compute_source_tpose_rest_corrections(positions, parent_map=parent_map)
        self.assertLess(_quat_angle_between_deg(corr["SKEL_L_UpperArm"], be._axis_angle_quat("Y", -40.0)), 1e-4)
        self.assertLess(_quat_angle_between_deg(corr["SKEL_R_UpperArm"], be._axis_angle_quat("Y", 40.0)), 1e-4)
        exp_l_fa = be._quat_normalize(
            be._quat_mul(be._axis_angle_quat("Z", 25.0), be._axis_angle_quat("Y", -40.0))
        )
        exp_r_fa = be._quat_normalize(
            be._quat_mul(be._axis_angle_quat("Z", -25.0), be._axis_angle_quat("Y", 40.0))
        )
        self.assertLess(_quat_angle_between_deg(corr["SKEL_L_Forearm"], exp_l_fa), 1e-4)
        self.assertLess(_quat_angle_between_deg(corr["SKEL_R_Forearm"], exp_r_fa), 1e-4)
        self.assertEqual(corr["SKEL_L_Hand"], corr["SKEL_L_Forearm"])
        self.assertEqual(corr["SKEL_R_Hand"], corr["SKEL_R_Forearm"])
        self.assertEqual(corr["SKEL_L_Foot"], ident)
        self.assertEqual(corr["SKEL_R_Foot"], ident)

        # Explicit legacy `min_bone_length=0.05` skips the < 0.05 m arms, proving the height-proportional default fixed it.
        legacy_corr = be.compute_source_tpose_rest_corrections(
            positions, parent_map=parent_map, min_bone_length=0.05
        )
        self.assertEqual(legacy_corr["SKEL_L_UpperArm"], ident)
        self.assertEqual(legacy_corr["SKEL_L_Forearm"], ident)

        # Full armature export pipeline on a true 0.25 m tall A-pose rig also normalizes Frame 2 (T-pose) to exact IDENTITY.
        world_frames = {
            1: dict(apose_rest),
            2: {cname: ident for cname, _, _ in self.BIPED_TREE},
        }
        tiny_arm = self._build_mock_biped_armature(
            name="TinyAPoseRig",
            rest_from_tpose=apose_rest,
            world_pose_by_frame=world_frames,
            rig_scale=tiny_scale,
        )
        arm_zs = [db.matrix_local.to_translation().z for db in tiny_arm.data.bones]
        self.assertAlmostEqual(max(arm_zs) - min(arm_zs), 0.25, places=3)
        scene = MockScene([tiny_arm])
        node = be.NodeData(id="tiny_apose", start_frame=1, end_frame=2, duration_sec=1.0 / 30.0)
        clip = be._extract_bclips_for_node(scene, {"initiator": tiny_arm}, node, fps=30)["initiator"]
        tracks = {t.bone_id: t for t in clip.tracks}
        for cname, exp_f1 in (
            ("SKEL_L_UpperArm", be._axis_angle_quat("Y", 40.0)),
            ("SKEL_L_Forearm", be._axis_angle_quat("Z", -25.0)),
            ("SKEL_R_UpperArm", be._axis_angle_quat("Y", -40.0)),
            ("SKEL_R_Forearm", be._axis_angle_quat("Z", 25.0)),
        ):
            bid = be.RAGE9_BIPED_V1_BONE_IDS[cname]
            self.assertLess(_quat_angle_between_deg(tracks[bid].rotations[0], exp_f1), 1e-4)
            self.assertLess(_quat_angle_between_deg(tracks[bid].rotations[1], ident), 1e-4)

    def test_quadruped_v1_profile_aligns_all_four_limbs_vertical_and_keeps_paws_and_hooves_world_level(self) -> None:
        ident = (0.0, 0.0, 0.0, 1.0)

        # Build a quadruped rest skeleton with slanted upper/lower front & rear limbs.
        quad_rest_rots = {
            "SKEL_L_UpperArm": be._quat_normalize(
                be._quat_mul(be._axis_angle_quat("X", -22.0), be._axis_angle_quat("Y", -6.0))
            ),
            "SKEL_R_UpperArm": be._quat_normalize(
                be._quat_mul(be._axis_angle_quat("X", -22.0), be._axis_angle_quat("Y", 6.0))
            ),
            "SKEL_L_Thigh": be._quat_normalize(
                be._quat_mul(be._axis_angle_quat("X", 20.0), be._axis_angle_quat("Y", -5.0))
            ),
            "SKEL_R_Thigh": be._quat_normalize(
                be._quat_mul(be._axis_angle_quat("X", 20.0), be._axis_angle_quat("Y", 5.0))
            ),
        }
        quad_rest_rots["SKEL_L_Forearm"] = be._quat_normalize(
            be._quat_mul(quad_rest_rots["SKEL_L_UpperArm"], be._axis_angle_quat("X", 18.0))
        )
        quad_rest_rots["SKEL_R_Forearm"] = be._quat_normalize(
            be._quat_mul(quad_rest_rots["SKEL_R_UpperArm"], be._axis_angle_quat("X", 18.0))
        )
        quad_rest_rots["SKEL_L_Calf"] = be._quat_normalize(
            be._quat_mul(quad_rest_rots["SKEL_L_Thigh"], be._axis_angle_quat("X", -28.0))
        )
        quad_rest_rots["SKEL_R_Calf"] = be._quat_normalize(
            be._quat_mul(quad_rest_rots["SKEL_R_Thigh"], be._axis_angle_quat("X", -28.0))
        )

        quad_tree: List[Tuple[str, Optional[str], Tuple[float, float, float]]] = [
            ("SKEL_ROOT", None, (0.0, 0.0, 0.0)),
            ("SKEL_Pelvis", "SKEL_ROOT", (0.0, 0.40, 0.85)),
            ("SKEL_Spine3", "SKEL_Pelvis", (0.0, -0.75, 0.03)),
            ("SKEL_Head", "SKEL_Spine3", (0.0, -0.30, 0.17)),
            ("SKEL_L_UpperArm", "SKEL_Spine3", (0.16, 0.0, -0.08)),
            ("SKEL_L_Forearm", "SKEL_L_UpperArm", (0.0, 0.0, -0.38)),
            ("SKEL_L_Hand", "SKEL_L_Forearm", (0.0, 0.0, -0.36)),
            ("SKEL_R_UpperArm", "SKEL_Spine3", (-0.16, 0.0, -0.08)),
            ("SKEL_R_Forearm", "SKEL_R_UpperArm", (0.0, 0.0, -0.38)),
            ("SKEL_R_Hand", "SKEL_R_Forearm", (0.0, 0.0, -0.36)),
            ("SKEL_L_Thigh", "SKEL_Pelvis", (0.15, 0.0, -0.05)),
            ("SKEL_L_Calf", "SKEL_L_Thigh", (0.0, 0.0, -0.40)),
            ("SKEL_L_Foot", "SKEL_L_Calf", (0.0, 0.0, -0.38)),
            ("SKEL_R_Thigh", "SKEL_Pelvis", (-0.15, 0.0, -0.05)),
            ("SKEL_R_Calf", "SKEL_R_Thigh", (0.0, 0.0, -0.40)),
            ("SKEL_R_Foot", "SKEL_R_Calf", (0.0, 0.0, -0.38)),
        ]
        positions: Dict[str, Tuple[float, float, float]] = {}
        parent_map: Dict[str, Optional[str]] = {}
        for cname, par_cname, seg_canon in quad_tree:
            parent_map[cname] = par_cname
            if par_cname is None:
                positions[cname] = seg_canon
            else:
                par_r = quad_rest_rots.get(par_cname, ident)
                seg_rot = be._quat_rotate_vec(par_r, seg_canon)
                pp = positions[par_cname]
                positions[cname] = (pp[0] + seg_rot[0], pp[1] + seg_rot[1], pp[2] + seg_rot[2])

        for pmap_label, pmap in (("explicit_parent_map", parent_map), ("inferred_parent_map", None)):
            corr = be.compute_source_tpose_rest_corrections(
                positions, parent_map=pmap, rig_profile="quadruped_v1"
            )

            # All 4 limbs (front upper/forearm + rear thigh/calf) align cleanly to vertical -Z.
            limb_pairs = [
                ("SKEL_L_UpperArm", "SKEL_L_Forearm"),
                ("SKEL_L_Forearm", "SKEL_L_Hand"),
                ("SKEL_R_UpperArm", "SKEL_R_Forearm"),
                ("SKEL_R_Forearm", "SKEL_R_Hand"),
                ("SKEL_L_Thigh", "SKEL_L_Calf"),
                ("SKEL_L_Calf", "SKEL_L_Foot"),
                ("SKEL_R_Thigh", "SKEL_R_Calf"),
                ("SKEL_R_Calf", "SKEL_R_Foot"),
            ]
            for bone_name, child_name in limb_pairs:
                self.assertGreater(
                    _quat_angle_between_deg(corr[bone_name], ident),
                    3.0,
                    f"[{pmap_label}] '{bone_name}' should receive non-trivial vertical alignment correction",
                )
                v_rest = be._vec3_sub(positions[child_name], positions[bone_name])
                v_aligned = be._vec3_normalize(be._quat_rotate_vec(corr[bone_name], v_rest))
                self.assertIsNotNone(v_aligned)
                self.assertAlmostEqual(v_aligned[0], 0.0, places=5, msg=f"[{pmap_label}] {bone_name} X")
                self.assertAlmostEqual(v_aligned[1], 0.0, places=5, msg=f"[{pmap_label}] {bone_name} Y")
                self.assertAlmostEqual(v_aligned[2], -1.0, places=5, msg=f"[{pmap_label}] {bone_name} Z")

            # Both front paws/hooves (SKEL_L/R_Hand) AND rear hooves (SKEL_L/R_Foot) stay world-level (identity)!
            for ground_bone in ("SKEL_L_Hand", "SKEL_R_Hand", "SKEL_L_Foot", "SKEL_R_Foot"):
                self.assertEqual(
                    corr[ground_bone],
                    ident,
                    f"[{pmap_label}] quadruped ground-contact '{ground_bone}' must remain world-level identity",
                )

            # Telescoping FK check at rest frame: front paws & rear hooves stay world-flat (IDENTITY).
            for upper, lower, terminal in (
                ("SKEL_L_UpperArm", "SKEL_L_Forearm", "SKEL_L_Hand"),
                ("SKEL_R_UpperArm", "SKEL_R_Forearm", "SKEL_R_Hand"),
                ("SKEL_L_Thigh", "SKEL_L_Calf", "SKEL_L_Foot"),
                ("SKEL_R_Thigh", "SKEL_R_Calf", "SKEL_R_Foot"),
            ):
                q_u = be.apply_tpose_rest_correction_to_local_delta(ident, corr[upper], ident)
                q_l = be.apply_tpose_rest_correction_to_local_delta(ident, corr[lower], corr[upper])
                q_t = be.apply_tpose_rest_correction_to_local_delta(ident, corr[terminal], corr[lower])
                q_world_terminal = be._quat_normalize(be._quat_mul(be._quat_mul(q_u, q_l), q_t))
                self.assertLess(_quat_angle_between_deg(q_world_terminal, ident), 1e-4)

        # Verify `_compute_armature_upright_and_tpose_corrections` respects `rig_profile="quadruped_v1"`
        # (and `backlot_rig_profile` custom prop) without standing the horizontal quadruped upright.
        data_bones: List[MockDataBone] = []
        pose_bones: List[MockPoseBone] = []
        pb_by_name: Dict[str, MockPoseBone] = {}
        for cname, par_cname, _seg in quad_tree:
            mat = MockMat4(positions[cname], quad_rest_rots.get(cname, ident))
            db = MockDataBone(cname, mat)
            data_bones.append(db)
            pb = MockPoseBone(cname, db, lambda _f, m=mat: m, parent=pb_by_name.get(par_cname) if par_cname else None)
            pose_bones.append(pb)
            pb_by_name[cname] = pb
        quad_arm = MockArmature("QuadArm", MockMat4(), data_bones, pose_bones)

        upright_q, r_tpose_explicit = be._compute_armature_upright_and_tpose_corrections(
            quad_arm, ident, (1.0, 1.0, 1.0), rig_profile="quadruped_v1"
        )
        self.assertEqual(upright_q, ident)
        for ground_bone in ("SKEL_L_Hand", "SKEL_R_Hand", "SKEL_L_Foot", "SKEL_R_Foot"):
            self.assertEqual(r_tpose_explicit[ground_bone], ident)

        quad_arm["backlot_rig_profile"] = "quadruped_v1"
        upright_q_prop, r_tpose_prop = be._compute_armature_upright_and_tpose_corrections(
            quad_arm, ident, (1.0, 1.0, 1.0)
        )
        self.assertEqual(upright_q_prop, ident)
        self.assertEqual(r_tpose_prop, r_tpose_explicit)

    def test_custom_inline_rig_profile_arbitrary_non_biped_chains(self) -> None:
        ident = (0.0, 0.0, 0.0, 1.0)

        # Verify backward-compatible CANONICAL_TPOSE_LIMB_DIRECTIONS alias matches default rage9_biped_v1 profile.
        biped_limbs = be.DEFAULT_RETARGET_RIG_PROFILES["rage9_biped_v1"]["limbs"]
        self.assertEqual(set(be.CANONICAL_TPOSE_LIMB_DIRECTIONS.keys()), set(biped_limbs.keys()))
        for bname, (child, dvec, _wl) in biped_limbs.items():
            self.assertEqual(be.CANONICAL_TPOSE_LIMB_DIRECTIONS[bname], (child, dvec))

        # Unknown preset string raises ValueError.
        with self.assertRaises(ValueError):
            be.compute_source_tpose_rest_corrections({"Root": (0.0, 0.0, 0.0)}, rig_profile="unknown_rig_v99")

        # Arbitrary non-biped creature/mech chains:
        # - Wing chain (`Wing_L_Root -> Wing_L_Mid -> Wing_L_Tip`), terminal NOT world-level (rides rigidly with mid-wing)
        # - Mech leg chain (`MechLeg_FL_Upper -> MechLeg_FL_Lower -> MechLeg_FL_Pad -> MechLeg_FL_Claw`),
        #   pad IS world-level (stays flat on ground), and claw inherits world-level identity.
        custom_profile = {
            "limbs": {
                "Wing_L_Root": ("Wing_L_Mid", (1.0, 0.0, 0.0), False),
                "Wing_L_Mid": ("Wing_L_Tip", (1.0, 0.0, 0.0), False),
                "MechLeg_FL_Upper": ("MechLeg_FL_Lower", (0.0, 0.0, -1.0), False),
                "MechLeg_FL_Lower": ("MechLeg_FL_Pad", (0.0, 0.0, -2.0), True),  # non-unit dir normalized cleanly
            },
        }
        q_w1 = be._axis_angle_quat("Y", -30.0)
        q_w2 = be._quat_normalize(be._quat_mul(q_w1, be._axis_angle_quat("Z", 20.0)))
        q_m1 = be._axis_angle_quat("Y", -25.0)
        q_m2 = be._quat_normalize(be._quat_mul(q_m1, be._axis_angle_quat("X", 15.0)))

        p_chassis = (0.0, 0.0, 1.0)
        p_w1 = (0.15, 0.0, 1.15)
        w1_seg = be._quat_rotate_vec(q_w1, (0.45, 0.0, 0.0))
        p_w2 = (p_w1[0] + w1_seg[0], p_w1[1] + w1_seg[1], p_w1[2] + w1_seg[2])
        w2_seg = be._quat_rotate_vec(q_w2, (0.40, 0.0, 0.0))
        p_wtip = (p_w2[0] + w2_seg[0], p_w2[1] + w2_seg[1], p_w2[2] + w2_seg[2])

        p_m1 = (0.25, -0.30, 0.90)
        m1_seg = be._quat_rotate_vec(q_m1, (0.0, 0.0, -0.45))
        p_m2 = (p_m1[0] + m1_seg[0], p_m1[1] + m1_seg[1], p_m1[2] + m1_seg[2])
        m2_seg = be._quat_rotate_vec(q_m2, (0.0, 0.0, -0.45))
        p_mpad = (p_m2[0] + m2_seg[0], p_m2[1] + m2_seg[1], p_m2[2] + m2_seg[2])
        p_mclaw = (p_mpad[0], p_mpad[1] - 0.08, p_mpad[2])

        positions = {
            "MechChassis": p_chassis,
            "Wing_L_Root": p_w1,
            "Wing_L_Mid": p_w2,
            "Wing_L_Tip": p_wtip,
            "MechLeg_FL_Upper": p_m1,
            "MechLeg_FL_Lower": p_m2,
            "MechLeg_FL_Pad": p_mpad,
            "MechLeg_FL_Claw": p_mclaw,
        }
        parent_map = {
            "MechChassis": None,
            "Wing_L_Root": "MechChassis",
            "Wing_L_Mid": "Wing_L_Root",
            "Wing_L_Tip": "Wing_L_Mid",
            "MechLeg_FL_Upper": "MechChassis",
            "MechLeg_FL_Lower": "MechLeg_FL_Upper",
            "MechLeg_FL_Pad": "MechLeg_FL_Lower",
            "MechLeg_FL_Claw": "MechLeg_FL_Pad",
        }

        for pmap_label, pmap in (("explicit_parent_map", parent_map), ("inferred_parent_map", None)):
            corr = be.compute_source_tpose_rest_corrections(
                positions, parent_map=pmap, rig_profile=custom_profile
            )
            self.assertEqual(corr["MechChassis"], ident)

            # Wing segments align to (+1, 0, 0); Wing_L_Tip inherits Wing_L_Mid (child_is_world_level=False).
            for b, c, exp_dir in (
                ("Wing_L_Root", "Wing_L_Mid", (1.0, 0.0, 0.0)),
                ("Wing_L_Mid", "Wing_L_Tip", (1.0, 0.0, 0.0)),
                ("MechLeg_FL_Upper", "MechLeg_FL_Lower", (0.0, 0.0, -1.0)),
                ("MechLeg_FL_Lower", "MechLeg_FL_Pad", (0.0, 0.0, -1.0)),
            ):
                v_rest = be._vec3_sub(positions[c], positions[b])
                v_aligned = be._vec3_normalize(be._quat_rotate_vec(corr[b], v_rest))
                self.assertIsNotNone(v_aligned)
                for axis in range(3):
                    self.assertAlmostEqual(
                        v_aligned[axis],
                        exp_dir[axis],
                        places=5,
                        msg=f"[{pmap_label}] {b} -> {c} axis {axis}",
                    )

            self.assertGreater(_quat_angle_between_deg(corr["Wing_L_Mid"], ident), 10.0)
            self.assertEqual(corr["Wing_L_Tip"], corr["Wing_L_Mid"])
            self.assertEqual(corr["MechLeg_FL_Pad"], ident)
            self.assertEqual(corr["MechLeg_FL_Claw"], ident)


class TestLiveRigCalibrationParity(unittest.TestCase):
    """End-to-end pure-Python round-trip parity tests against `schemas/fixtures/rdr2_human_calibration.json`."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.repo_root = TOOLS_BLENDER_DIR.parent.parent
        cls.fixture_path = cls.repo_root / "schemas" / "fixtures" / "rdr2_human_calibration.json"
        cls.bones_rs_path = cls.repo_root / "crates" / "backlot-bridge" / "src" / "bones.rs"
        cls.calib = be.load_rig_calibration(cls.fixture_path)

    def test_extended_62_bone_ids_match_rust_bones_rs_and_calibration_fixture(self) -> None:
        import re

        self.assertEqual(len(be.RAGE9_BIPED_V1_BONE_IDS), 22)
        self.assertEqual(
            be.RAGE9_BIPED_V1_PROP_SOCKET_IDS,
            {"PH_L_Hand": 60309, "PH_R_Hand": 28422},
        )
        self.assertEqual(len(be.RAGE9_BIPED_V1_FINGER_BONE_IDS), 38)
        self.assertEqual(len(be.RAGE9_BIPED_V1_EXTENDED_BONE_IDS), 62)

        # Parse canonical Rust constants directly from crates/backlot-bridge/src/bones.rs
        bones_src = self.bones_rs_path.read_text(encoding="utf-8")
        rust_consts = {
            k: int(v)
            for k, v in re.findall(r"pub const ([A-Z0-9_]+): u16 = (\d+);", bones_src)
        }
        ext_block = bones_src.split("pub const RAGE9_BIPED_V1_EXTENDED_BONES")[1].split("];")[0]
        rust_extended = {
            name: rust_consts[const_name]
            for name, const_name in re.findall(r'\("([^"]+)",\s*([A-Z0-9_]+)\)', ext_block)
        }
        self.assertEqual(len(rust_extended), 62)
        self.assertEqual(be.RAGE9_BIPED_V1_EXTENDED_BONE_IDS, rust_extended)

        # Every one of the 62 extended bones resolves to its exact Rust canonical u16 ID (never FNV-1a).
        used: set[int] = set()
        for name, expected_id in rust_extended.items():
            resolved = be.resolve_bclip_bone_id(name, used)
            self.assertEqual(resolved, expected_id, f"canonical bone_id mismatch for {name}")
        self.assertEqual(len(used), 62)
        self.assertEqual(be.resolve_bclip_bone_id("SKEL_L_Finger11"), 4169)
        self.assertEqual(be.resolve_bclip_bone_id("PH_L_Hand"), 60309)
        self.assertEqual(be.resolve_bclip_bone_id("PH_R_Hand"), 28422)

        # Verify fixture canonical_bone_id entries match resolve_bclip_bone_id 1-to-1.
        fixture_canon = {
            b["name"]: int(b["canonical_bone_id"])
            for b in self.calib["bones"]
            if b.get("canonical_bone_id") is not None
        }
        self.assertEqual(fixture_canon, rust_extended)

        # PH_L_Hand / PH_R_Hand are canonical prop sockets, not excluded secondary physics bones.
        self.assertFalse(be._is_secondary_physics_bone("PH_L_Hand"))
        self.assertFalse(be._is_secondary_physics_bone("PH_R_Hand"))
        self.assertTrue(be._is_secondary_physics_bone("PH_Hair_01"))

        # Custom unmapped bones never collide with any of the 62 canonical IDs.
        custom_id = be.resolve_bclip_bone_id("CUSTOM_Extra_Prop_Bone")
        self.assertNotIn(custom_id, be._CANONICAL_BONE_IDS)

    def test_calibration_helpers_world_pose_sockets_and_landmarks(self) -> None:
        head_pos, head_rot = be.calibration_bone_world_pose(self.calib, "SKEL_Head")
        raw_head = next(b for b in self.calib["bones"] if b["name"] == "SKEL_Head")
        self.assertLess(be._vec_dist(head_pos, tuple(raw_head["rest_obj_pos"])), 1e-6)
        self.assertLess(_quat_angle_between_deg(head_rot, tuple(raw_head["rest_obj_rot"])), 1e-4)

        for side, bone_name in (("l", "PH_L_Hand"), ("r", "PH_R_Hand")):
            ps = be.calibration_prop_socket_transform(self.calib, side)
            self.assertEqual(ps["bone_name"], bone_name)
            raw_sock = next(b for b in self.calib["bones"] if b["name"] == bone_name)
            self.assertLess(be._vec_dist(ps["position"], tuple(raw_sock["rest_obj_pos"])), 1e-6)
            self.assertLess(_quat_angle_between_deg(ps["rotation_xyzw"], tuple(raw_sock["rest_obj_rot"])), 1e-4)

        mouth_pos = be.calibration_landmark_world_pos(self.calib, "face.mouth_center")
        mouth_alias = be.calibration_landmark_world_pos(self.calib, "LANDMARK_face_mouth_center")
        self.assertLess(be._vec_dist(mouth_pos, mouth_alias), 1e-9)
        raw_mouth = next(lm for lm in self.calib["landmarks"] if lm["id"] == "face.mouth_center")
        expected_mouth = (
            head_pos[0] + raw_mouth["local_from_anchor_m"][0],
            head_pos[1] + raw_mouth["local_from_anchor_m"][1],
            head_pos[2] + raw_mouth["local_from_anchor_m"][2],
        )
        self.assertLess(be._vec_dist(mouth_pos, expected_mouth), 1e-4)

    def test_spec_from_rig_calibration_places_bones_sockets_fingers_and_landmarks_within_0_1mm(self) -> None:
        # Legacy starter spec remains intact (22 core bones).
        self.assertEqual(len(csr.RAGE9_BIPED_V1_SPEC), 22)

        spec = csr.spec_from_rig_calibration(self.calib)
        self.assertEqual(spec.engine_profile, self.calib["engine_profile"])
        self.assertEqual(len(spec.bones), 62)

        raw_by_name = {b["name"]: b for b in self.calib["bones"]}
        # Every core bone, PH_*_Hand socket, and all 38 fingers sit within < 0.1 mm of calibration rest_obj_pos.
        checked_fingers = 0
        for bname, _parent, head, _tail, _conn in spec.bones:
            expected_pos = tuple(float(v) for v in raw_by_name[bname]["rest_obj_pos"])
            err_m = be._vec_dist(head, expected_pos)
            self.assertLess(err_m, 1e-4, f"{bname} head error {err_m * 1000:.4f} mm >= 0.1 mm")
            if bname in be.RAGE9_BIPED_V1_FINGER_BONE_IDS:
                checked_fingers += 1
        self.assertEqual(checked_fingers, 38)

        # Spot-check SKEL_Head, PH_R_Hand, PH_L_Hand explicitly.
        self.assertLess(be._vec_dist(spec.head("SKEL_Head"), tuple(raw_by_name["SKEL_Head"]["rest_obj_pos"])), 1e-4)
        self.assertLess(be._vec_dist(spec.head("PH_R_Hand"), tuple(raw_by_name["PH_R_Hand"]["rest_obj_pos"])), 1e-4)
        self.assertLess(be._vec_dist(spec.head("PH_L_Hand"), tuple(raw_by_name["PH_L_Hand"]["rest_obj_pos"])), 1e-4)

        # Landmarks match within < 0.1 mm and map to expected LANDMARK_* empty names.
        for lm_id, expected_empty in (
            ("face.mouth_center", "LANDMARK_face_mouth_center"),
            ("face.nose_tip", "LANDMARK_face_nose_tip"),
            ("face.jaw_hinge", "LANDMARK_face_jaw_hinge"),
            ("pelvis.corridor_entry", "LANDMARK_pelvis_corridor_entry"),
        ):
            self.assertEqual(csr.landmark_empty_name(lm_id), expected_empty)
            self.assertIn(lm_id, spec.landmarks)
            err_m = be._vec_dist(
                spec.landmarks[lm_id],
                be.calibration_landmark_world_pos(self.calib, lm_id),
            )
            self.assertLess(err_m, 1e-4, f"landmark {lm_id} error {err_m * 1000:.4f} mm >= 0.1 mm")

        # Prop preview helper sits in the exact PH_R_Hand socket frame.
        self.assertIsNotNone(spec.prop_preview)
        assert spec.prop_preview is not None
        self.assertEqual(spec.prop_preview["parent_bone"], "PH_R_Hand")
        ph_r = be.calibration_prop_socket_transform(self.calib, "r")
        self.assertLess(be._vec_dist(spec.prop_preview["world_pos"], ph_r["position"]), 1e-4)

    def test_bclip_pose_deltas_finger_curls_and_prop_socket_roundtrip_within_1mm_0_5deg(self) -> None:
        # Realistic arm raise + forearm flex + wrist twist + multi-finger curl + PH_R_Hand orientation.
        authored_deltas: Dict[str, Tuple[float, float, float, float]] = {
            "SKEL_Spine3": be._axis_angle_quat("X", 8.0),
            "SKEL_R_UpperArm": be._quat_normalize(
                be._quat_mul(be._axis_angle_quat("X", -35.0), be._axis_angle_quat("Y", 22.0))
            ),
            "SKEL_R_Forearm": be._axis_angle_quat("Z", 48.0),
            "SKEL_R_Hand": be._axis_angle_quat("Y", -15.0),
            "PH_R_Hand": be._axis_angle_quat("X", 12.0),
            "SKEL_R_Finger00": be._axis_angle_quat("Z", -18.0),
            "SKEL_R_Finger01": be._axis_angle_quat("Y", 25.0),
            "SKEL_R_Finger02": be._axis_angle_quat("Y", 30.0),
            "SKEL_R_Finger10": be._axis_angle_quat("Y", 15.0),
            "SKEL_R_Finger11": be._axis_angle_quat("Y", 45.0),
            "SKEL_R_Finger12": be._axis_angle_quat("Y", 55.0),
            "SKEL_R_Finger13": be._axis_angle_quat("Y", 40.0),
            "SKEL_R_Finger21": be._axis_angle_quat("Y", 50.0),
            "SKEL_R_Finger22": be._axis_angle_quat("Y", 60.0),
            "SKEL_L_Finger11": be._axis_angle_quat("Y", -35.0),
        }

        # Serialize through real .bclip binary wire format and decode back i16-quantized quaternions.
        tracks = [
            be.BclipBoneTrack(
                bone_id=be.resolve_bclip_bone_id(bname),
                rotations=[q, q],
            )
            for bname, q in authored_deltas.items()
        ]
        clip = be.BclipData(
            clip_name="calib_roundtrip_test",
            fps=30,
            frame_count=2,
            duration_ms=33,
            tracks=tracks,
        )
        raw = be.serialize_bclip(clip)
        info = be.verify_bclip_bytes(raw)
        self.assertEqual(info["bone_count"], len(tracks))

        # Decode quantized frame-0 quaternions from the serialized .bclip buffer.
        id_to_name = {be.resolve_bclip_bone_id(b): b for b in authored_deltas}
        decoded_deltas: Dict[str, Tuple[float, float, float, float]] = {}
        header_sz = be._BCLIP_HEADER_STRUCT.size
        desc_sz = be._BCLIP_TRACK_DESC_STRUCT.size
        q_sz = be._BCLIP_VEC4_I16_STRUCT.size
        data_offset = header_sz + len(tracks) * desc_sz
        for i in range(len(tracks)):
            bid, flags = be._BCLIP_TRACK_DESC_STRUCT.unpack_from(raw, header_sz + i * desc_sz)
            self.assertEqual(flags & 0x01, 0)
            self.assertNotEqual(flags & 0x02, 0)
            qx_i, qy_i, qz_i, qw_i = be._BCLIP_VEC4_I16_STRUCT.unpack_from(raw, data_offset)
            data_offset += clip.frame_count * q_sz
            q_dec = be._quat_normalize((qx_i / 32767.0, qy_i / 32767.0, qz_i / 32767.0, qw_i / 32767.0))
            decoded_deltas[id_to_name[bid]] = q_dec

        # Evaluate posed world transforms from decoded .bclip tracks and check < 1 mm / < 0.5 deg parity.
        decoded_world = be.calibration_fk_world_poses(self.calib, rotation_deltas=decoded_deltas)
        ph_r = be.calibration_prop_socket_transform(self.calib, "r")
        mouth_pos = be.calibration_landmark_world_pos(self.calib, "face.mouth_center")
        head_pos, head_rot = be.calibration_bone_world_pose(self.calib, "SKEL_Head")
        oral_off, oral_rot = be.compute_socket_local_transform_pure(
            mouth_pos, (0.0, 0.0, 0.0, 1.0), head_pos, head_rot
        )
        prop_off, prop_rot = be.compute_socket_local_transform_pure(
            ph_r["position"], ph_r["rotation_xyzw"], *be.calibration_bone_world_pose(self.calib, "PH_R_Hand")
        )

        export_payload = {
            "pose_deltas": authored_deltas,
            "bones": {
                bname: {"position": pos, "rotation_xyzw": rot}
                for bname, (pos, rot) in decoded_world.items()
            },
            "landmarks": {
                lm["id"]: be.calibration_landmark_world_pos(self.calib, lm["id"])
                for lm in self.calib["landmarks"]
            },
            "sockets": [
                be.SocketData(
                    name="oral_cavity",
                    parent_bone="SKEL_Head",
                    offset_local=oral_off,
                    rotation_deg=oral_rot,
                    kind="corridor",
                    anchor_landmark="face.mouth_center",
                ),
                be.SocketData(
                    name="prop_hand_r",
                    parent_bone="PH_R_Hand",
                    offset_local=prop_off,
                    rotation_deg=prop_rot,
                    kind="point",
                    anchor_landmark="hand.prop_socket_r",
                    grasp_archetype="cylinder_wrap",
                ),
            ],
            "tracks": tracks,
        }
        report = be.validate_export_against_calibration(export_payload, self.calib)
        self.assertTrue(report["ok"], f"round-trip parity failed: {report['errors']}")
        self.assertLess(report["max_pos_err_mm"], 1.0)
        self.assertLess(report["max_rot_err_deg"], 0.5)
        self.assertGreaterEqual(report["checked"]["bones"], 62)
        self.assertEqual(report["checked"]["landmarks"], 4)
        self.assertEqual(report["checked"]["sockets"], 2)

        # Negative test: drifting SKEL_Head by 3 mm or rotating PH_R_Hand by 2 deg must fail validation.
        bad_payload = dict(export_payload)
        bad_bones = dict(export_payload["bones"])
        hx, hy, hz = bad_bones["SKEL_Head"]["position"]
        bad_bones["SKEL_Head"] = {
            "position": (hx, hy, hz + 0.003),
            "rotation_xyzw": bad_bones["SKEL_Head"]["rotation_xyzw"],
        }
        bad_bones["PH_R_Hand"] = {
            "position": bad_bones["PH_R_Hand"]["position"],
            "rotation_xyzw": be._quat_mul(
                be._axis_angle_quat("Z", 2.0), bad_bones["PH_R_Hand"]["rotation_xyzw"]
            ),
        }
        bad_payload["bones"] = bad_bones
        bad_report = be.validate_export_against_calibration(bad_payload, self.calib)
        self.assertFalse(bad_report["ok"])
        self.assertGreaterEqual(bad_report["max_pos_err_mm"], 2.9)
        self.assertGreaterEqual(bad_report["max_rot_err_deg"], 1.9)

    def test_socket_anchor_landmark_and_grasp_archetype_manifest_export(self) -> None:
        scene = be.SceneExportData(
            pack_id="test.calib-pack",
            pack_name="Calibrated Test Pack",
            pack_version="0.1.0",
            scene_id="calib_scene",
            display_name="Calibrated Scene",
            fps=30,
            unit_scale=1.0,
            roles=[
                be.RoleData(
                    slot="initiator",
                    anim_dict="test@calib",
                    bones=list(be.RAGE9_BIPED_V1_BONE_IDS.keys()),
                )
            ],
            nodes=[
                be.NodeData(
                    id="idle",
                    start_frame=1,
                    end_frame=31,
                    duration_sec=1.0,
                    posture_in="standing",
                    posture_out="standing",
                )
            ],
            sockets=[
                be.SocketData(
                    name="oral_cavity",
                    parent_bone="SKEL_Head",
                    offset_local=(0.007, -0.088, -0.045),
                    kind="corridor",
                    entry_radius_m=0.025,
                    min_depth_m=0.02,
                    max_depth_m=0.14,
                    anchor_landmark="face.mouth_center",
                ),
                be.SocketData(
                    name="prop_hand_r",
                    parent_bone="PH_R_Hand",
                    offset_local=(0.0, 0.0, 0.0),
                    kind="point",
                    anchor_landmark="hand.prop_socket_r",
                    grasp_archetype="cylinder_wrap",
                ),
            ],
        )
        self.assertEqual(be.validate_scene_export(scene), [])
        toml_text = be.render_manifest_toml(scene)
        self.assertIn('anchor_landmark = "face.mouth_center"', toml_text)
        self.assertIn('anchor_landmark = "hand.prop_socket_r"', toml_text)
        self.assertIn('grasp_archetype = "cylinder_wrap"', toml_text)

        # Invalid grasp archetype & malformed landmark id must be caught by validator.
        scene.sockets[1].grasp_archetype = "bad_grasp"
        scene.sockets[0].anchor_landmark = "Bad Landmark!"
        errs = be.validate_scene_export(scene)
        self.assertTrue(any("grasp_archetype" in e for e in errs))
        self.assertTrue(any("anchor_landmark" in e for e in errs))

    def test_body_kit_calibration_aligns_rig_corridors_and_metrics(self) -> None:
        import backlot_body_kit as bbk

        specs = bbk.get_tier1_bone_specs(include_probe_chain=True, calibration=self.calib)
        by_name = {s[0]: s for s in specs}
        raw_head = next(b for b in self.calib["bones"] if b["name"] == "SKEL_Head")
        self.assertLess(be._vec_dist(by_name["SKEL_Head"][2], tuple(raw_head["rest_obj_pos"])), 1e-4)

        with tempfile.TemporaryDirectory() as tmp:
            report = bbk.export_body_pack_pure(Path(tmp), calibration=self.calib)
            self.assertEqual(report["calibration_profile"], self.calib["engine_profile"])
            self.assertTrue(report["weight_audit"]["passed"], f"weight audit failed: {report['weight_audit']}")

            raw_mouth = next(lm for lm in self.calib["landmarks"] if lm["id"] == "face.mouth_center")
            raw_pel = next(lm for lm in self.calib["landmarks"] if lm["id"] == "pelvis.corridor_entry")
            self.assertLess(
                be._vec_dist(tuple(report["bsdfs"]["head_oral"]["entry_local"]), tuple(raw_mouth["local_from_anchor_m"])),
                1e-4,
            )
            self.assertLess(
                be._vec_dist(tuple(report["bsdfs"]["pelvis_corridor"]["entry_local"]), tuple(raw_pel["local_from_anchor_m"])),
                1e-4,
            )
            self.assertGreater(report["metrics_mm"]["pelvis_height_mm"], 400)
            self.assertGreater(report["metrics_mm"]["shoulder_height_mm"], report["metrics_mm"]["pelvis_height_mm"])

            # Verify --calibration CLI flag parses cleanly.
            parsed = bbk._parse_cli_args(
                ["backlot_body_kit.py", "--build-test-pack", tmp, "--calibration", str(self.fixture_path)]
            )
            self.assertEqual(parsed.calibration, self.fixture_path)


class TestEpic18BlenderWysiwyg(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.repo_root = Path(__file__).resolve().parents[2]
        cls.fixture_path = cls.repo_root / "schemas" / "fixtures" / "rdr2_human_calibration.json"
        cls.calib = be.load_rig_calibration(cls.fixture_path)

    def test_exact_swing_and_roll_calibration_bijection_under_0_5_deg(self) -> None:
        import copy

        # Construct a calibration with strong SWING + ROLL discrepancies (pronated forearm roll 38 deg,
        # angled wrist roll -24 deg, rolled finger 28 deg) AND a 180-deg canon_to_rest_obj_rot!
        calib = copy.deepcopy(self.calib)
        q_align = be._axis_angle_quat("Z", 180.0)
        calib["canon_to_rest_obj_rot"] = list(q_align)
        by_name = {b["name"]: b for b in calib["bones"]}

        # Inject realistic rest vs retarget swing+roll differences
        injected_r_obj = {
            "SKEL_L_UpperArm": be._quat_normalize(
                be._quat_mul(be._axis_angle_quat("Y", -32.0), be._axis_angle_quat("X", 18.0))
            ),
            "SKEL_L_Forearm": be._quat_normalize(
                be._quat_mul(be._axis_angle_quat("Z", 22.0), be._axis_angle_quat("X", 38.0))
            ),
            "SKEL_L_Hand": be._quat_normalize(
                be._quat_mul(be._axis_angle_quat("Z", 14.0), be._axis_angle_quat("X", -24.0))
            ),
            "SKEL_L_Finger11": be._quat_normalize(
                be._quat_mul(be._axis_angle_quat("Y", 12.0), be._axis_angle_quat("X", 28.0))
            ),
        }
        for bname, r_diff in injected_r_obj.items():
            rest_q = tuple(float(v) for v in by_name[bname]["rest_obj_rot"])
            by_name[bname]["retarget_obj_rot"] = list(be._quat_normalize(be._quat_mul(r_diff, rest_q)))

        # Compute exact calibrated swing+roll rest corrections
        rest_pos = {b["name"]: tuple(b["rest_obj_pos"]) for b in calib["bones"]}
        r_tpose = be.compute_source_tpose_rest_corrections(rest_pos, calibration=calib)
        self.assertGreater(len(r_tpose), 60)

        # Compare against uncalibrated swing-only fallback: pronated forearm must differ significantly (> 20 deg)
        uncalib_r = be.compute_source_tpose_rest_corrections(rest_pos, calibration=None)
        roll_diff_deg = _quat_angle_between_deg(
            r_tpose["SKEL_L_Forearm"], uncalib_r.get("SKEL_L_Forearm", (0.0, 0.0, 0.0, 1.0))
        )
        self.assertGreater(roll_diff_deg, 20.0, "calibrated bijection must capture forearm roll missed by swing-only")

        # Simulate posing the chain in canonical space: Q_pose_canon[b] = delta_obj[b] * Q_rest_canon[b]
        chain = ["SKEL_ROOT", "SKEL_Pelvis", "SKEL_Spine0", "SKEL_Spine1", "SKEL_Spine2", "SKEL_Spine3",
                 "SKEL_L_Clavicle", "SKEL_L_UpperArm", "SKEL_L_Forearm", "SKEL_L_Hand", "SKEL_L_Finger10", "SKEL_L_Finger11"]
        authored_obj_deltas_canon = {
            "SKEL_L_UpperArm": be._axis_angle_quat("X", -40.0),
            "SKEL_L_Forearm": be._quat_normalize(
                be._quat_mul(be._axis_angle_quat("Z", 55.0), be._axis_angle_quat("X", 25.0))
            ),
            "SKEL_L_Hand": be._axis_angle_quat("Y", -18.0),
            "SKEL_L_Finger11": be._axis_angle_quat("Y", 42.0),
        }

        # Build posed world orientations in engine rest object space (what Blender viewport shows)
        q_align_inv = be._quat_conj(q_align)
        posed_obj_raw_canon: Dict[str, Tuple[float, float, float, float]] = {}
        expected_engine_world_rot: Dict[str, Tuple[float, float, float, float]] = {}
        parent_map: Dict[str, Optional[str]] = {}
        by_idx = {int(b["index"]): b for b in calib["bones"]}
        for b in calib["bones"]:
            p_idx = int(b.get("composite_parent_index", b.get("parent_index", -1)))
            parent_map[b["name"]] = by_idx[p_idx]["name"] if p_idx in by_idx else None

        for bname in chain:
            d_c = authored_obj_deltas_canon.get(bname, (0.0, 0.0, 0.0, 1.0))
            p_name = parent_map[bname]
            p_raw = posed_obj_raw_canon.get(p_name, (0.0, 0.0, 0.0, 1.0)) if p_name else (0.0, 0.0, 0.0, 1.0)
            posed_obj_raw_canon[bname] = be._quat_normalize(be._quat_mul(p_raw, d_c))
            # Convert cumulative raw delta to engine rest object space and apply to rest_obj_rot
            raw_eng = be._quat_normalize(be._quat_mul(be._quat_mul(q_align, posed_obj_raw_canon[bname]), q_align_inv))
            rest_eng = be._quat_normalize(tuple(float(v) for v in by_name[bname]["rest_obj_rot"]))
            expected_engine_world_rot[bname] = be._quat_normalize(be._quat_mul(raw_eng, rest_eng))

        # Exporter computes local raw delta then applies exact calibrated R_tpose bijection
        exported_deltas: Dict[str, Tuple[float, float, float, float]] = {}
        tracks: list[be.BclipBoneTrack] = []
        for bname in chain:
            p_name = parent_map[bname]
            p_raw = posed_obj_raw_canon.get(p_name, (0.0, 0.0, 0.0, 1.0)) if p_name else (0.0, 0.0, 0.0, 1.0)
            local_raw = be._quat_normalize(be._quat_mul(be._quat_conj(p_raw), posed_obj_raw_canon[bname]))
            b_r = r_tpose[bname]
            p_r = r_tpose[p_name] if p_name else (0.0, 0.0, 0.0, 1.0)
            q_bclip = be.apply_tpose_rest_correction_to_local_delta(local_raw, b_r, p_r)
            exported_deltas[bname] = q_bclip
            tracks.append(be.BclipBoneTrack(bone_id=be.resolve_bclip_bone_id(bname), rotations=[q_bclip, q_bclip]))

        # Round-trip through binary .bclip i16 quantization
        clip = be.BclipData(
            clip_name="bijection_swing_roll",
            fps=30,
            frame_count=2,
            duration_ms=33,
            tpose_reference=True,
            tracks=tracks,
        )
        raw_bytes = be.serialize_bclip(clip)
        be.verify_bclip_bytes(raw_bytes)

        # Decode i16-quantized frame-0 deltas back
        id_to_name = {be.resolve_bclip_bone_id(b): b for b in chain}
        decoded_deltas: Dict[str, Tuple[float, float, float, float]] = {}
        header_sz = be._BCLIP_HEADER_STRUCT.size
        desc_sz = be._BCLIP_TRACK_DESC_STRUCT.size
        q_sz = be._BCLIP_VEC4_I16_STRUCT.size
        off = header_sz + len(tracks) * desc_sz
        for i in range(len(tracks)):
            bid, _tflags = be._BCLIP_TRACK_DESC_STRUCT.unpack_from(raw_bytes, header_sz + i * desc_sz)
            qxi, qyi, qzi, qwi = be._BCLIP_VEC4_I16_STRUCT.unpack_from(raw_bytes, off)
            off += clip.frame_count * q_sz
            decoded_deltas[id_to_name[bid]] = be._quat_normalize((qxi / 32767.0, qyi / 32767.0, qzi / 32767.0, qwi / 32767.0))

        # Evaluate exact cr_skeleton.rs retarget_obj_rot FK and assert < 0.5 deg on every bone!
        fk_world = be.calibration_fk_world_poses(calib, rotation_deltas=decoded_deltas, use_retarget_frames=True)
        for bname in chain:
            _pos, got_rot = fk_world[bname]
            err_deg = _quat_angle_between_deg(got_rot, expected_engine_world_rot[bname])
            self.assertLess(err_deg, 0.5, f"{bname} swing+roll bijection error {err_deg:.4f} deg >= 0.5 deg")

    def test_facial_and_aux_translation_eligibility_vs_core_limb_exclusion(self) -> None:
        # Root & Pelvis always enabled
        self.assertTrue(be.is_translation_enabled_bone("SKEL_ROOT"))
        self.assertTrue(be.is_translation_enabled_bone("SKEL_Pelvis"))

        # Facial prefixes enabled
        for fb in ("FB_Jaw", "FACIAL_lipUpper", "FACIAL_cheekL", "FACE_eyelid_R"):
            self.assertTrue(be.is_translation_enabled_bone(fb), f"{fb} must export translations")

        # Aux & orifice bones enabled (by prefix and by @role:aux.* classification)
        for ab in (
            "AUX_PELVIS_RING_TOP",
            "AUX_PELVIS_RING_BOT",
            "AUX_PELVIS_RING_L",
            "AUX_PELVIS_RING_R",
            "AUX_LABIA_L",
            "AUX_LABIA_R",
            "AUX_SPHINCTER_RING",
            "AUX_PERINEUM",
            "AUX_chest_L",
            "Custom_Labia_Left",
            "Custom_Sphincter",
        ):
            self.assertTrue(be.is_translation_enabled_bone(ab), f"{ab} must export translations")

        # Role tag & body_profile.toml allowlist
        self.assertTrue(be.is_translation_enabled_bone("CustomTissue01", bone_role="@role:aux.perineum"))
        bp_toml = """
schema_version = 1
[aux_bones]
"@role:aux.labia_l" = "MyMod_LipFold_L"
"@role:aux.pelvis_ring_top" = ["MyMod_RingTop_01", "MyMod_RingTop_02"]
"""
        extra = be.extract_translation_enabled_bones_from_body_profile(bp_toml)
        self.assertEqual(extra, {"MyMod_LipFold_L", "MyMod_RingTop_01", "MyMod_RingTop_02"})
        self.assertTrue(be.is_translation_enabled_bone("MyMod_LipFold_L", extra_translation_bones=extra))

        # Core humanoid limbs, spine, head, fingers, and prop sockets MUST remain rotations-only!
        for core_bone in (
            "SKEL_Spine0",
            "SKEL_Spine1",
            "SKEL_Spine2",
            "SKEL_Spine3",
            "SKEL_Neck_1",
            "SKEL_Head",
            "SKEL_L_Clavicle",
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
            "SKEL_R_Finger11",
            "PH_R_Hand",
            "PH_L_Hand",
        ):
            self.assertFalse(be.is_translation_enabled_bone(core_bone), f"{core_bone} must stay rotations-only")

        # Control rig bones are excluded from .bclip export
        self.assertTrue(be._is_control_rig_bone("CTRL_IK_Hand_R"))
        self.assertTrue(be._is_control_rig_bone("CTRL_ROOT"))
        self.assertTrue(be._is_control_rig_bone("MCH_pelvis"))
        self.assertFalse(be._is_control_rig_bone("SKEL_Pelvis"))
        self.assertFalse(be._is_control_rig_bone("AUX_LABIA_L"))

    def test_bclip_source_pelvis_height_mm_header_offset_18_roundtrip(self) -> None:
        import struct

        self.assertEqual(be.encode_source_pelvis_height_mm(0.95), 950)
        self.assertEqual(be.encode_source_pelvis_height_mm(0.10), 300)
        self.assertEqual(be.encode_source_pelvis_height_mm(3.50), 2000)
        self.assertEqual(be.encode_source_pelvis_height_mm(None), 0)
        self.assertEqual(be.encode_source_pelvis_height_mm(0.0), 0)
        self.assertIsNone(be.decode_source_pelvis_height_mm(0))
        self.assertEqual(be.decode_source_pelvis_height_mm(950), 950)

        clip = be.BclipData(
            clip_name="pelvis_height_test",
            fps=30,
            frame_count=2,
            duration_ms=33,
            source_pelvis_height_mm=965,
            tracks=[
                be.BclipBoneTrack(
                    bone_id=be.resolve_bclip_bone_id("SKEL_Pelvis"),
                    translations=[(0.0, 0.0, 0.0), (0.0, 0.0, 0.05)],
                    rotations=[(0.0, 0.0, 0.0, 1.0), (0.0, 0.0, 0.0, 1.0)],
                )
            ],
        )
        raw = be.serialize_bclip(clip)
        # Verify exact Rust BclipHeader::reserved byte offset 18 (little-endian u16)
        self.assertEqual(struct.unpack_from("<H", raw, 18)[0], 965)
        info = be.verify_bclip_bytes(raw)
        self.assertEqual(info["reserved"], 965)
        self.assertEqual(info["source_pelvis_height_mm"], 965)

        # Legacy 0 encodes cleanly and decodes as None
        clip_legacy = be.BclipData(
            clip_name="legacy_test",
            fps=30,
            frame_count=2,
            duration_ms=33,
            source_pelvis_height_mm=0,
            tracks=clip.tracks,
        )
        raw_legacy = be.serialize_bclip(clip_legacy)
        self.assertEqual(struct.unpack_from("<H", raw_legacy, 18)[0], 0)
        self.assertIsNone(be.verify_bclip_bytes(raw_legacy)["source_pelvis_height_mm"])

    def test_loop_seam_detection_and_preflight_calibration_parity(self) -> None:
        ident = (0.0, 0.0, 0.0, 1.0)
        rot_45 = be._axis_angle_quat("Z", 45.0)
        pel_id = be.resolve_bclip_bone_id("SKEL_Pelvis")

        clean_loop = be.BclipData(
            clip_name="clean_idle",
            fps=30,
            frame_count=5,
            duration_ms=133,
            looping=True,
            tracks=[be.BclipBoneTrack(bone_id=pel_id, rotations=[ident, rot_45, rot_45, ident, ident])],
        )
        seam_ok = be.check_bclip_loop_seam(clean_loop)
        self.assertTrue(seam_ok["checked"])
        self.assertTrue(seam_ok["ok"])
        self.assertLess(seam_ok["max_rot_delta_deg"], 0.1)

        broken_loop = be.BclipData(
            clip_name="popped_loop",
            fps=30,
            frame_count=5,
            duration_ms=133,
            looping=True,
            tracks=[be.BclipBoneTrack(bone_id=pel_id, rotations=[ident, ident, rot_45, rot_45, rot_45])],
        )
        seam_bad = be.check_bclip_loop_seam(broken_loop)
        self.assertTrue(seam_bad["checked"])
        self.assertFalse(seam_bad["ok"])
        self.assertGreater(seam_bad["max_rot_delta_deg"], 40.0)
        self.assertEqual(seam_bad["worst_rot_bone_id"], pel_id)

        # Preflight catches both PF040 (loop seam) and PF041 (calibration parity failure)
        spec = csr.spec_from_rig_calibration(self.calib)
        good_bones = {name: {"position": head} for name, _p, head, _t, _c in spec.bones}
        pf_ok = be.run_preflight_checks_pure(
            {
                "unit_scale": 1.0,
                "fps": 30,
                "armatures": [
                    {
                        "name": "rage9_biped_v1",
                        "role": "initiator",
                        "scale": (1.0, 1.0, 1.0),
                        "rotation_deg": (0.0, 0.0, 0.0),
                        "bones": list(good_bones.keys()),
                        "foot_min_z": 0.02,
                    }
                ],
                "clips": [clean_loop],
                "calibration": self.calib,
                "calibration_export_data": {"bones": good_bones},
            }
        )
        self.assertTrue(pf_ok["ok"], f"expected clean preflight, got {pf_ok['issues']}")
        self.assertTrue(pf_ok["calibration_parity"]["ok"])

        drifted_bones = dict(good_bones)
        hx, hy, hz = drifted_bones["SKEL_Head"]["position"]
        drifted_bones["SKEL_Head"] = {"position": (hx, hy, hz + 0.005)}  # 5 mm drift > 1 mm tol
        pf_fail = be.run_preflight_checks_pure(
            {
                "unit_scale": 1.0,
                "fps": 30,
                "armatures": [
                    {
                        "name": "rage9_biped_v1",
                        "role": "initiator",
                        "scale": (1.0, 1.0, 1.0),
                        "rotation_deg": (0.0, 0.0, 0.0),
                        "bones": list(good_bones.keys()),
                        "foot_min_z": 0.02,
                    }
                ],
                "clips": [broken_loop],
                "calibration": self.calib,
                "calibration_export_data": {"bones": drifted_bones},
            }
        )
        self.assertFalse(pf_fail["ok"])
        codes = {i["code"] for i in pf_fail["issues"]}
        self.assertIn("PF040", codes)
        self.assertIn("PF041", codes)

    def test_control_rig_spec_external_remapping_and_pelvis_scaling(self) -> None:
        spec = csr.spec_from_rig_calibration(self.calib)
        heads = {name: head for name, _p, head, _t, _c in spec.bones}
        tails = {name: tail for name, _p, _h, tail, _c in spec.bones}
        ctrl_specs = csr.control_rig_spec_from_bones(heads, tails, calibration_dict=self.calib)
        ctrl_names = {c.name for c in ctrl_specs}
        for required_ctrl in (
            "CTRL_ROOT",
            "CTRL_Pelvis",
            "CTRL_IK_Hand_L",
            "CTRL_IK_Hand_R",
            "CTRL_Pole_Elbow_L",
            "CTRL_Pole_Elbow_R",
            "CTRL_IK_Foot_L",
            "CTRL_IK_Foot_R",
            "CTRL_FootRoll_Heel_L",
            "CTRL_FootRoll_Ball_L",
            "CTRL_FootRoll_Ankle_L",
            "CTRL_FootRoll_Heel_R",
            "CTRL_FootRoll_Ball_R",
            "CTRL_FootRoll_Ankle_R",
            "CTRL_Pole_Knee_L",
            "CTRL_Pole_Knee_R",
            "CTRL_Aim_Chest",
            "CTRL_Aim_Head",
            "CTRL_FingerCurl_L",
            "CTRL_FingerCurl_R",
            "CTRL_Prop_L",
            "CTRL_Prop_R",
        ):
            self.assertIn(required_ctrl, ctrl_names, f"missing control bone {required_ctrl}")
        self.assertTrue(all(c.name.startswith("CTRL_") for c in ctrl_specs))

        # Rigify / DAZ Genesis / Cascadeur remapping
        self.assertEqual(be._remap_bone_name("DEF-upper_arm.L"), "SKEL_L_UpperArm")
        self.assertEqual(be._remap_bone_name("DEF-shin.R"), "SKEL_R_Calf")
        self.assertEqual(be._remap_bone_name("DEF-f_index.01.L"), "SKEL_L_Finger11")
        self.assertEqual(be._remap_bone_name("hip"), "SKEL_Pelvis")
        self.assertEqual(be._remap_bone_name("lShldrBend"), "SKEL_L_UpperArm")
        self.assertEqual(be._remap_bone_name("rForearmBend"), "SKEL_R_Forearm")
        self.assertEqual(be._remap_bone_name("lShin"), "SKEL_L_Calf")
        self.assertEqual(be._remap_bone_name("rIndex2"), "SKEL_R_Finger12")
        self.assertEqual(be._remap_bone_name("stomach"), "SKEL_Spine1")
        self.assertEqual(be._remap_bone_name("upperarm_l"), "SKEL_L_UpperArm")

        # Pelvis height scaling clamps cleanly to [0.65, 1.45]
        self.assertAlmostEqual(be.compute_pelvis_height_scale(0.95, 0.95), 1.0, places=5)
        self.assertAlmostEqual(be.compute_pelvis_height_scale(0.80, 1.00), 1.25, places=5)
        self.assertAlmostEqual(be.compute_pelvis_height_scale(0.50, 1.50), 1.45, places=5)
        self.assertAlmostEqual(be.compute_pelvis_height_scale(1.80, 0.60), 0.65, places=5)
        self.assertAlmostEqual(be.compute_pelvis_height_scale(None, 0.95), 1.0, places=5)

    def test_live_ipc_client_and_corridor_gizmo_batches(self) -> None:
        import json
        from unittest import mock

        received_ops: list[str] = []
        calib_payload = self.calib

        class _FakeIpcSocket:
            def __init__(self) -> None:
                self._buf = b""
                self._resp = b""

            def settimeout(self, _t: float) -> None:
                pass

            def sendall(self, data: bytes) -> None:
                self._buf += data
                req = json.loads(self._buf.decode("utf-8").strip())
                received_ops.append(req["op"])
                if req["op"] == "export_rig_calibration":
                    resp = {"kind": "rig_calibration", **calib_payload}
                elif req["op"] == "hot_reload_packs":
                    resp = {"kind": "action_ack", "ok": True, "message": "hot reloaded 2 packs"}
                else:
                    resp = {"kind": "error", "message": "unknown op"}
                self._resp = (json.dumps(resp) + "\n").encode("utf-8")

            def recv(self, n: int) -> bytes:
                # Deliver response in two chunks to exercise multi-chunk newline framing
                if not self._resp:
                    return b""
                step = max(1, min(n, max(16, len(self._resp) // 2)))
                chunk = self._resp[:step]
                self._resp = self._resp[step:]
                return chunk

            def __enter__(self) -> "_FakeIpcSocket":
                return self

            def __exit__(self, *_args: object) -> bool:
                return False

        with mock.patch("backlot_export.socket.create_connection", side_effect=lambda *_a, **_kw: _FakeIpcSocket()):
            with tempfile.TemporaryDirectory() as tmp:
                out_json = Path(tmp) / "rig_calibration.json"
                pulled = be.pull_live_rig_calibration(host="127.0.0.1", port=7879, out_path=out_json, timeout_sec=2.5)
                self.assertEqual(pulled["engine_profile"], self.calib["engine_profile"])
                self.assertNotIn("kind", pulled)
                self.assertTrue(out_json.is_file())
                reloaded = be.load_rig_calibration(out_json)
                self.assertEqual(len(reloaded["bones"]), len(self.calib["bones"]))

                ack = be.trigger_live_hot_reload(host="127.0.0.1", port=7879, timeout_sec=2.5)
                self.assertTrue(ack["ok"])
                self.assertIn("hot reloaded", ack["message"])
        self.assertEqual(received_ops, ["export_rig_calibration", "hot_reload_packs"])

        # Offline server raises clear ConnectionError
        with mock.patch(
            "backlot_export.socket.create_connection",
            side_effect=ConnectionRefusedError("connection refused"),
        ):
            with self.assertRaises(ConnectionError) as ctx:
                be.pull_live_rig_calibration(host="127.0.0.1", port=7879, timeout_sec=0.2)
            self.assertIn("offline", str(ctx.exception).lower())

        # Corridor gizmo batches render elliptical opening, funnel, Hermite spline, keep-out cone, landmarks, props
        batches = be.build_corridor_gizmo_batches(
            {
                "corridors": [
                    {
                        "world_pos": (0.0, -0.08, 0.92),
                        "world_rot_xyzw": (0.0, 0.0, 0.0, 1.0),
                        "entry_radius_x_m": 0.018,
                        "entry_radius_z_m": 0.028,
                        "funnel_depth_m": 0.035,
                        "funnel_flare_ratio": 1.6,
                        "depth_waypoints": [
                            {"world_pos": (0.0, -0.08, 0.92), "radius_m": 0.022},
                            {"world_pos": (0.0, -0.02, 0.95), "radius_m": 0.020},
                            {"world_pos": (0.0, 0.04, 0.97), "radius_m": 0.018},
                        ],
                        "keep_out_normal_local": (0.0, -0.3, 0.95),
                        "keep_out_clearance_m": 0.03,
                    }
                ],
                "landmarks": [{"name": "LANDMARK_face_mouth_center", "world_pos": (0.0, -0.10, 1.65), "outward_normal": (0.0, -1.0, 0.0)}],
                "prop_previews": [{"name": "PROP_PREVIEW_bottle", "world_pos": (-0.30, -0.10, 1.10), "world_rot_xyzw": (0.0, 0.0, 0.0, 1.0), "length_m": 0.12}],
            }
        )
        labels = {b["label"] for b in batches}
        self.assertTrue(
            {
                "corridor_ellipse",
                "corridor_funnel",
                "corridor_spline",
                "corridor_keepout",
                "landmarks",
                "prop_axis_x",
                "prop_axis_y",
                "prop_axis_z",
            }.issubset(labels)
        )
        for batch in batches:
            self.assertEqual(len(batch["vertices"]) % 2, 0, f"{batch['label']} LINES vertices must be pairs")
            self.assertGreater(len(batch["vertices"]), 0)


if __name__ == "__main__":
    unittest.main()
